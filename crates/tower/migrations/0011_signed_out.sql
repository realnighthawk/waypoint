-- When a device said its person signed it out (Up::SignedOut, ADR 0009): until it next links, it is shown so, and nothing of it is woken
-- or listed, its wake address and what it offered being forgotten with it.
ALTER TABLE devices ADD COLUMN signed_out_at timestamptz;
