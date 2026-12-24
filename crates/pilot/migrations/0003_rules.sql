-- What agents may do here (ADR 0003, 3). `agent` is the id Tower verified, or `*` for any; `tool` is one tool or `*` for the whole
-- connection. Kept when its connection is removed, so connecting again does not lift a denial.
CREATE TABLE rules (
    agent      TEXT NOT NULL,
    connection TEXT NOT NULL,
    tool       TEXT NOT NULL,
    effect     TEXT NOT NULL CHECK (effect IN ('allow', 'deny')),
    PRIMARY KEY (agent, connection, tool)
);
-- A call a rule refused: it never reached the service.
ALTER TABLE tool_calls ADD COLUMN denied BOOLEAN NOT NULL DEFAULT FALSE;
