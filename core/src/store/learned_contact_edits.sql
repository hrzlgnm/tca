-- Version 4: the user's own correction of a learned contact (#685), laid over
-- the learned_contacts rows of learned_address, which stay as they are and
-- keep deciding when and where the contact is suggested. A contact with a row
-- here is pinned: nothing learned later under either address changes it, but
-- inviting one known only from Events still to come suggests it at once.
-- address and name are what is shown instead; a null name shows none.
CREATE TABLE learned_contact_edits (
    calendar_id INTEGER NOT NULL REFERENCES calendars (id) ON DELETE CASCADE,
    learned_address TEXT NOT NULL COLLATE NOCASE,
    address TEXT NOT NULL COLLATE NOCASE,
    name TEXT CHECK (name <> address COLLATE NOCASE),
    UNIQUE (calendar_id, learned_address),
    UNIQUE (calendar_id, address)
) STRICT;

-- The addresses of the contacts the user deleted: no Event teaches a Calendar
-- about one again. Inviting someone at the address takes it off the list.
CREATE TABLE forgotten_contacts (
    calendar_id INTEGER NOT NULL REFERENCES calendars (id) ON DELETE CASCADE,
    address TEXT NOT NULL COLLATE NOCASE,
    UNIQUE (calendar_id, address)
) STRICT;
