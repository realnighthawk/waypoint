-- A connection switched off offers no tools and runs none, while its sign-in and each tool's own switch are kept for when it is on again.
ALTER TABLE connections ADD COLUMN enabled BOOLEAN NOT NULL DEFAULT TRUE;
