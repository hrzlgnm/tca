-- Version 6: the language of the interface (#750): 'system', 'en' or 'de'. A
-- singleton local preference of this installation, never written to a server.
-- No row, or a value this tca does not know, means 'system'.
CREATE TABLE language (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    preference TEXT NOT NULL
) STRICT;
