-- What a call was about, in the capability's own words: the button pressed and the app it is in. Never what was typed.
ALTER TABLE tool_calls ADD COLUMN detail TEXT;
