-- The live sessions Tower carries (ADR 0007 decision 6), kept so a Tower that restarts keeps them, and as the record ADR 0006 decision 3 asks
-- of Tower for the person's view. What passes through a session is not kept: no step and no word, only that it ran and how it ended.
CREATE TABLE sessions (
    id          text PRIMARY KEY,
    device      text NOT NULL,
    -- The principal who asked, as the auth layer named them: only they wait on it or send to it.
    owner       text NOT NULL,
    -- The agent client that asked, if the auth layer named one.
    agent       text,
    mode        text NOT NULL,         -- follow | progress
    -- For a follow, the tool followed (<connection>__<tool>).
    tool        text,
    -- How long it was asked for, at most.
    seconds     integer NOT NULL,
    -- The ask while the device has not answered it, to be offered again; null once it has.
    ask         jsonb,
    asked_at    timestamptz NOT NULL DEFAULT now(),
    accepted_at timestamptz,
    ended_at    timestamptz,
    -- How it ended, as the device or the agent said it: "stopped", "the person said no", "the agent is done"...
    ended       text
);

CREATE INDEX sessions_open ON sessions (device) WHERE ended_at IS NULL;
CREATE INDEX sessions_by_asked ON sessions (asked_at DESC);
