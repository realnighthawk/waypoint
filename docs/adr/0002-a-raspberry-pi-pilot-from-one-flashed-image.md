# ADR 0002 — A Raspberry Pi Pilot from one flashed image

- **Status:** superseded by [ADR 0010](0010-a-linux-device-is-the-pilot-binary.md), 2026-12-27 (accepted and built 2026-12-07)
- **Update, 2026-12-23:** the image is no longer built or released by CI; `deploy/pi/build.sh` still builds one by hand.
- **Builds on:** [ADR 0001](0001-tower-is-its-own-service-and-devices-sit-behind-it.md) (a device is a self-sufficient server that dials
  one link to Tower)

## Context

A person should be able to download an image, flash it to an SD card, boot a Raspberry Pi, and find a new device in their hub, ready
for services to be added to it. Nothing else: no shell, no config edits.

Facts this has to work with:

- **A device belongs to whoever's network key it holds** (`tower::link::accept`): the key must name one tenant and never be able to name
  another. The image joins a network by [Tailscale](../adapters/tailscale.md), where that is the tag `tag:tenant-<id>`.
- **What mints those keys stays on the platform's side** and never reaches a device.
- **A connection name belongs to one device per tenant** (`tower::devices`): a second device declaring `life` is ignored.
- **A fresh Pilot serves nothing.** Services are rows added through its API.
- Pilot needs a database and an icon store.

## Decision

1. **The Pi runs Pilot and nothing else.** Every service it connects to is remote: a hosted MCP server (Gmail, Notion, GitHub, …) or one
   running at its own endpoint elsewhere. No MCP server is installed on the Pi. The tenant's engines stay on
   `home`.

2. **One lean image, everything baked in.** Waypoint's CI builds `waypoint-pi-<version>.img.gz` from a pinned DietPi image (Raspberry
   Pi, arm64), kept as lean as DietPi allows: nothing from `dietpi-software`, no desktop, nothing in containers.

   | Runs | Installed as |
   |---|---|
   | Tailscale | its static release, kernel mode |
   | Postgres | Debian package, always on, Pilot's database |
   | Pilot | its arm64 binary (cross-compiled in CI), a systemd unit on 127.0.0.1 |
   | First boot | a systemd unit (8) |

   Everything is installed in an arm64 chroot at build time (`deploy/pi/build.sh`, on GitHub's hosted runners), DietPi and Tailscale
   pinned; nothing is fetched on the Pi. DietPi's own first run is unattended, with no SSH server; the network's
   admins can log in with Tailscale SSH, if its policy lets them, to read a Pi's logs. GitHub's 2 GiB per-asset limit bounds an image released
   there.

   Pilot's unit **wants** Postgres rather than requiring it. DietPi's unattended first run stops every service it manages, Postgres
   among them, and starts them again; with `Requires=`, Pilot stopped with Postgres and nothing started it again, so a new Pi went
   silent minutes after it first linked.

3. **A device starts raw.** Nothing is seeded: no services, no icons. Pilot has only its API to create them (`PUT /api/services/<name>`,
   `PUT /api/icons/<name>`), and the person adds what they want once the device has linked, through Tower, which forwards each to the
   device (`?device=`, as icon uploads already are). In the clients, that is *Add MCP server* on the device.

4. **Icons in a local folder.** Pilot's icon store takes a directory as well as S3 (`object_store`'s local file system), so a Pi needs no
   object store for the icons added to it.

5. **The device is named by the Hub.** Adding a Pi names it `pi-<6 random hex digits>`, written into `waypoint.txt` as
   `WAYPOINT_DEVICE`, so Tower's record and the device agree before it ever boots. It is the Pilot's device id and its hostname on the network.
   An image without the name (made by hand) falls back to `pi-<eth0's MAC, 12 hex digits>`.

6. **Devices are listed in the Hub, and the platform around Waypoint owns their lifecycle.** A device is a Pilot, not the hardware it runs
   on. The Hub shows the tenant's devices above its services: choosing one narrows the list to what runs there, its plus adds an MCP server on
   it, and any but `home` can be removed. *Add a device* adds one of two kinds:

   | Kind | What it is | Provisioned as |
   |---|---|---|
   | **Cloud device** | A Pilot on the cluster, in the tenant's namespace, beside `home` | A release of the `pilot` chart, named by the person |
   | **Raspberry Pi** | A Pilot on the person's own Pi | A personal image to flash |

   Making the key, filling in the image, installing a release and removing a device from the network are the platform's to do; Waypoint gives it
   the image, the charts and Tower's record of devices.

   **Tower keeps a record of every device** (`devices`: id, kind, added, waits until, last seen). The platform records a device when it
   is added, so the Hub lists it at once: *waiting* (a Pi for its first boot, a cloud device starting) until it links, then *online*;
   *offline* with when it was last seen once its link drops; *expired* if its key ran out before it ever linked. A link updates the
   record; Tower still routes only by what linked devices declare.

7. **A personal image, with a one-time key.** *Add a device → Raspberry Pi* asks for the board and the Wi-Fi (or Ethernet only). The
   platform mints an auth key (single-use, preauthorized, not ephemeral, valid 24 hours, tagged `tag:pilot` and `tag:tenant-<id>`) and fills
   in the image's two personal files:
   - `waypoint.txt`: the key (`WAYPOINT_AUTH_KEY`), the tenant id (`WAYPOINT_TENANT`), the device's name (`WAYPOINT_DEVICE`), and where
     sign-ins come back to (`WAYPOINT_BASE_URL`), if services are to be connected that sign in with OAuth;
   - `dietpi-wifi.txt`: the Wi-Fi network, which DietPi applies itself before it brings the network up.

   It then streams the released image with them written in.

   The image is built so this needs no decompression: each personal file is a fixed-size placeholder in the boot partition, at a byte
   offset recorded in the release, and the `.img.gz` is a series of gzip members split at the placeholders. The sender passes the other
   members as they are and gzips only the filled-in placeholders. Multi-member gzip is standard (RFC 1952); Raspberry Pi Imager writes
   it (verified on a Pi 5).

   Any flashing tool then writes a card that comes up as that person's device. A key that leaks can enrol one device into one tenant,
   within a day, once.

8. **First boot.** A unit reads `waypoint.txt`, joins the network (`tailscale up --auth-key … --hostname <device>
   --advertise-tags=tag:pilot,tag:tenant-<id>`), generates Pilot's secret key, starts Pilot, and blanks the key from the boot partition.
   Pilot links to `http://tower-<id>:8100` directly: Tailscale runs in kernel mode, so there is no proxy.

## Consequences

- `home` is the first device the Hub lists, and the only one that can't be removed.
- A Pi is upgraded by re-flashing it with a newer image.
- Each tenant's tag and grant are added to the network's policy when the tenant is created.
- A server that should run on the Pi later is added to the image the same way: natively, as a unit, on loopback.
