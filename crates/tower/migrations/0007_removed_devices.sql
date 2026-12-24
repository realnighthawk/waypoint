-- The installs of removed devices that link by the person's sign-in. The sign-in is still good, so without this one that is removed would be back
-- at its next try. It is told, and signs itself out; signing in again makes it a new install.
CREATE TABLE removed_devices (
    peer text PRIMARY KEY
);
