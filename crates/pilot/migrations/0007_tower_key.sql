-- The Tower this device first linked to at each address, by its certificate's SHA-256. Another that answers there is refused.
CREATE TABLE towers (
    url TEXT PRIMARY KEY,
    fingerprint BLOB NOT NULL
);
