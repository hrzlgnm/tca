-- Version 3: the email addresses the user added to an Account by hand, a JSON array of
-- bare addresses. Kept apart from user_addresses, which discovery overwrites.
ALTER TABLE accounts ADD COLUMN alias_addresses TEXT NOT NULL DEFAULT '[]';
