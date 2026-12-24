-- What a failed call said, cut to a line or two. Null for one that ran, and for those before this was kept.
ALTER TABLE tool_calls ADD COLUMN error TEXT;
