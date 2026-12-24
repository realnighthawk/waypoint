-- The tenant's event log: every notice a device handed over, once. Consumers read it by `seq` and keep their own cursors. Kept
-- TOWER_EVENT_RETENTION_DAYS.
CREATE TABLE events (
    seq         bigserial PRIMARY KEY,
    event_id    text NOT NULL UNIQUE,
    device      text NOT NULL,
    source      text NOT NULL,
    event_key   text NOT NULL,
    detail      text NOT NULL DEFAULT '',
    received_at timestamptz NOT NULL DEFAULT now()
);
