-- Version 7: the Replies that could not be delivered whose mark the user dismissed
-- (#799): a JSON list of what `attendees::reply_failure` answers for each. A
-- local note of this installation, never written to a server; queueing a new
-- Reply clears it. No value means nothing was dismissed.
ALTER TABLE resources ADD COLUMN dismissed_reply_failures TEXT;
