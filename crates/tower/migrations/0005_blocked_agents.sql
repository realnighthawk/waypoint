-- Agents refused at the door (ADR 0003, 1b), by OAuth client id, checked on every request: a token revoked at the identity provider alone can
-- stay valid until it expires.
CREATE TABLE blocked_agents (
    id         text PRIMARY KEY,
    blocked_at timestamptz NOT NULL DEFAULT now()
);
