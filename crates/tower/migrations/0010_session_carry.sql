-- How to reach the person with a session's steps while its device sleeps, as the device said (ADR 0007 decision 2): the address its front
-- gave it, and the key Tower seals each step with. Kept while the session is open, so a Tower that restarts still delivers; gone once it ends.
ALTER TABLE sessions ADD COLUMN address text, ADD COLUMN key text;
