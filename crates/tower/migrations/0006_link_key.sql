-- Tower's own key, made on its first start: what devices know this Tower by. Losing it makes every device refuse this Tower until the person
-- says to trust it again.
CREATE TABLE link_key (
    one BOOLEAN PRIMARY KEY DEFAULT TRUE CHECK (one),
    certificate BYTEA NOT NULL,
    key BYTEA NOT NULL
);
