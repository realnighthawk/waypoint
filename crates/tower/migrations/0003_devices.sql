-- Every device the tenant has, linked or not: added from a client (and waiting until it first links), or found when it links. What a
-- device serves is never kept here; it lives on the device and comes with its link.
CREATE TABLE devices (
    id          text PRIMARY KEY,
    kind        text NOT NULL,
    added_at    timestamptz NOT NULL DEFAULT now(),
    -- A device added but not yet linked: when its key expires, and with it the wait.
    waits_until timestamptz,
    -- When it last linked or unlinked; never, for a device still waiting.
    last_seen   timestamptz
);
