-- Pilot's own data, in SQLite (ADR 0003, 6a). Times are UTC text, `2026-12-22T10:00:00.000Z`, which sorts and compares as time does.

-- What can be connected on this device. A built-in engine registers its own row when it is deployed; outside services are added
-- through the API. A row describes how to reach and sign in to a service, and holds no secret. Registering connects nothing: a
-- service stays disconnected until the person connects it.
CREATE TABLE services (
    name          TEXT PRIMARY KEY NOT NULL,
    display_name  TEXT NOT NULL,
    description   TEXT NOT NULL DEFAULT '',
    url           TEXT NOT NULL,
    auth          TEXT NOT NULL,
    -- Sent with every call, for services that need a fixed, non-secret header.
    headers       TEXT NOT NULL DEFAULT '{}',
    -- The header in which the service is told who is calling, when it needs to know.
    caller_header TEXT,
    tags          TEXT NOT NULL DEFAULT '[]',
    -- The service's own HTTP API, which the device serves to apps at /apps/<name>/. Only engines have one.
    app_url       TEXT,
    updated_at    TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

-- What is connected. Made from a service of the same name, or by hand with its own url and auth; it keeps its own copy of both, so
-- a service changed or removed later does not break it. Its secrets are sealed (AES-256-GCM, bound to the connection's name).
CREATE TABLE connections (
    name          TEXT PRIMARY KEY NOT NULL,
    url           TEXT NOT NULL,
    auth          TEXT NOT NULL,
    headers       TEXT NOT NULL DEFAULT '{}',
    caller_header TEXT,
    secrets       BLOB NOT NULL,
    -- The icon a client draws for it, by name from the clients' shared set; none means the connection's own name.
    icon          TEXT,
    -- Its link: whether its service is reachable now, and why not.
    status        TEXT NOT NULL DEFAULT 'connecting',
    last_error    TEXT,
    synced_at     TEXT,
    created_at    TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at    TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

-- The tools each connection offers, as its service last described them, and whether the person has turned one off. A re-read keeps the
-- switch: a tool turned off stays off when its definition changes.
CREATE TABLE tools (
    connection      TEXT NOT NULL REFERENCES connections (name) ON DELETE CASCADE,
    name            TEXT NOT NULL,
    definition      TEXT NOT NULL,
    definition_hash TEXT NOT NULL,
    enabled         BOOLEAN NOT NULL DEFAULT TRUE,
    PRIMARY KEY (connection, name)
);

-- A connection's OAuth tokens, as the MCP SDK stores them, sealed.
CREATE TABLE oauth_tokens (
    connection TEXT PRIMARY KEY NOT NULL REFERENCES connections (name) ON DELETE CASCADE,
    sealed     BLOB NOT NULL,
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

-- Sign-ins in progress: the PKCE verifier and what was asked for, by the state sent to the provider, sealed. Kept 15 minutes.
CREATE TABLE oauth_states (
    state      TEXT PRIMARY KEY NOT NULL,
    sealed     BLOB NOT NULL,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

-- Notices drained from engines, held until Tower has committed them. The engine is told it may forget a notice only once it is here.
CREATE TABLE events_outbox (
    seq        INTEGER PRIMARY KEY AUTOINCREMENT,
    event_id   TEXT NOT NULL UNIQUE,
    source     TEXT NOT NULL,
    event_key  TEXT NOT NULL,
    detail     TEXT NOT NULL DEFAULT '',
    -- What an engine gives the person to see with a notice, carried to Tower as given.
    notice     TEXT,
    drained_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

-- Every tool call: which tool, for whom (the caller Tower vouched for), and whether it worked. Kept PILOT_CALL_LOG_DAYS.
CREATE TABLE tool_calls (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    connection TEXT NOT NULL,
    tool       TEXT NOT NULL,
    caller     TEXT,
    ok         BOOLEAN NOT NULL,
    called_at  TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);
CREATE INDEX tool_calls_by_connection ON tool_calls (connection, called_at DESC);

-- The icons clients draw for connections. The image itself is in the object store under the icon's name; this row is what lists it.
CREATE TABLE icons (
    name         TEXT PRIMARY KEY NOT NULL,
    content_type TEXT NOT NULL,
    -- A single-colour glyph the client tints with its theme, rather than a brand mark drawn in its own colours.
    mono         BOOLEAN NOT NULL DEFAULT FALSE,
    updated_at   TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);
