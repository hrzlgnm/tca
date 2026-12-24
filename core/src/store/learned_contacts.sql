-- Version 2: a learned contact is one row per address and name (#664), where
-- version 1 kept one per time the person was seen.
--
-- Three of those times stay, in Unix seconds: the first, the last, and in
-- between the latest that had come when the row was written, so that an Event
-- still to come neither hides nor reorders someone already met. Until any has
-- come, reached_at is first_at. A time that gave no name counts for a name the
-- Calendar knows; named_at is the last that did give it, and decides which of
-- a person's names is the latest. name is null only while the Calendar knows no
-- name for the address, and never the address itself.
CREATE TABLE learned_contacts_new (
    calendar_id INTEGER NOT NULL REFERENCES calendars (id) ON DELETE CASCADE,
    address TEXT NOT NULL COLLATE NOCASE,
    name TEXT CHECK (name <> address COLLATE NOCASE),
    first_at INTEGER NOT NULL,
    reached_at INTEGER NOT NULL,
    last_at INTEGER NOT NULL,
    named_at INTEGER,
    UNIQUE (calendar_id, address, name),
    CHECK ((name IS NULL) = (named_at IS NULL))
) STRICT;

WITH seen AS (
    SELECT calendar_id, address, at,
           CASE WHEN trim(name) = '' OR trim(name) = address COLLATE NOCASE
                     OR instr(name, char(65533)) THEN NULL
                ELSE trim(name) END AS name
      FROM learned_contacts
),
-- A time without a name counts for the name the person went by then, or
-- failing that the first one learned.
named AS (
    SELECT calendar_id, address, at, name IS NOT NULL AS given,
           coalesce(
               name,
               (SELECT name FROM seen AS known
                 WHERE known.calendar_id = seen.calendar_id
                   AND known.address = seen.address
                   AND known.name IS NOT NULL AND known.at <= seen.at
                 ORDER BY known.at DESC LIMIT 1),
               (SELECT name FROM seen AS known
                 WHERE known.calendar_id = seen.calendar_id
                   AND known.address = seen.address
                   AND known.name IS NOT NULL
                 ORDER BY known.at LIMIT 1)) AS name
      FROM seen
)
INSERT INTO learned_contacts_new
       (calendar_id, address, name, first_at, reached_at, last_at, named_at)
SELECT calendar_id,
       (SELECT address FROM learned_contacts AS spelled
         WHERE spelled.calendar_id = named.calendar_id
           AND spelled.address = named.address
         ORDER BY spelled.at LIMIT 1),
       name,
       min(at),
       coalesce(max(at) FILTER (WHERE at <= unixepoch()), min(at)),
       max(at),
       max(at) FILTER (WHERE given)
  FROM named
 GROUP BY calendar_id, address, name;

DROP TABLE learned_contacts;
ALTER TABLE learned_contacts_new RENAME TO learned_contacts;
-- UNIQUE takes two nulls for different names.
CREATE UNIQUE INDEX learned_contacts_nameless
    ON learned_contacts (calendar_id, address) WHERE name IS NULL;
