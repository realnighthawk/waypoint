-- The node a device's id belongs to, by the peer-identity adapter's stable id (ADR 0003, 2a): set on its first link, and only that node may
-- link as the device until it is forgotten. A node holds one device. Null until a link was identified.
ALTER TABLE devices ADD COLUMN peer text UNIQUE;
