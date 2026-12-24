-- Version 2: a learned contact is one row per address and name (#664), where
-- version 1 kept one per time the person was seen.
--
-- Three of those times stay, in Unix seconds: the first, the last, and the
-- latest that had come when the row was written (the first, if none had), so
-- that an Event still to come neither hides nor reorders someone already met.
-- The named_ times are the same three of only the times that gave the name:
-- they decide which of a person's names is the latest, while a time without a
-- name counts for the latest name known. name is null only while the Calendar
-- knows no name for the address, and never the address itself.
CREATE TABLE learned_contacts_new (
    calendar_id INTEGER NOT NULL REFERENCES calendars (id) ON DELETE CASCADE,
    address TEXT NOT NULL COLLATE NOCASE,
    name TEXT CHECK (name <> address COLLATE NOCASE),
    first_at INTEGER NOT NULL,
    reached_at INTEGER NOT NULL,
    last_at INTEGER NOT NULL,
    named_first_at INTEGER,
    named_reached_at INTEGER,
    named_last_at INTEGER,
    UNIQUE (calendar_id, address, name),
    CHECK ((name IS NULL) = (named_first_at IS NULL)),
    CHECK ((name IS NULL) = (named_reached_at IS NULL)),
    CHECK ((name IS NULL) = (named_last_at IS NULL))
) STRICT;

WITH seen AS (
    SELECT calendar_id, address, at,
           CASE WHEN trim(name) = '' OR trim(name) = address COLLATE NOCASE
                     OR instr(name, char(65533)) THEN NULL
                ELSE trim(name) END AS name
      FROM learned_contacts
),
counted AS (
    SELECT calendar_id, address, at,
           CASE WHEN name IS NOT NULL THEN at END AS named_at,
           ifnull(name,
                  (SELECT name FROM seen AS known
                    WHERE known.calendar_id = seen.calendar_id
                      AND known.address = seen.address
                      AND known.name IS NOT NULL
                    ORDER BY known.at DESC LIMIT 1)) AS name
      FROM seen
)
INSERT INTO learned_contacts_new
       (calendar_id, address, name, first_at, reached_at, last_at,
        named_first_at, named_reached_at, named_last_at)
SELECT calendar_id,
       (SELECT address FROM learned_contacts AS spelled
         WHERE spelled.calendar_id = counted.calendar_id
           AND spelled.address = counted.address
         ORDER BY spelled.at LIMIT 1),
       name,
       min(at),
       ifnull(max(at) FILTER (WHERE at <= unixepoch()), min(at)),
       max(at),
       min(named_at),
       ifnull(max(named_at) FILTER (WHERE named_at <= unixepoch()), min(named_at)),
       max(named_at)
  FROM counted
 GROUP BY calendar_id, address, name;

DROP TABLE learned_contacts;
ALTER TABLE learned_contacts_new RENAME TO learned_contacts;
-- UNIQUE takes two nulls for different names.
CREATE UNIQUE INDEX learned_contacts_nameless
    ON learned_contacts (calendar_id, address) WHERE name IS NULL;
