-- How this device signs in to the Tower at each address, where Tower knows a device by its person's sign-in and not by its network (`login`).
CREATE TABLE tower_sign_ins (
    url     TEXT PRIMARY KEY NOT NULL,
    -- What tells this install from the person's others to Tower. Kept past signing out, so the device stays the same one.
    key     TEXT NOT NULL DEFAULT (lower(hex(randomblob(16)))),
    -- Whose sign-in it is, for the person to see.
    account TEXT,
    -- The OAuth tokens, as the MCP SDK stores them, sealed. None: signed out.
    sealed  BLOB
);
