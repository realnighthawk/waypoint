-- A device that sleeps (a phone) says at its link how to wake it, and what it offers whom, so Tower can list its tools and call them while it is
-- asleep. An always-on device leaves these null.
ALTER TABLE devices
    ADD COLUMN wake     text,
    ADD COLUMN declared jsonb,
    ADD COLUMN offers   jsonb;
