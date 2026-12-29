# Waypoint Pilot on Linux

Any Linux machine can be one of your devices: a Raspberry Pi, a NUC, a NAS, a VPS. It runs Pilot, which links to your Tower, and you add it in
the Hub with the code it shows ([ADR 0010](../../docs/adr/0010-a-linux-device-is-the-pilot-binary.md), [ADR 0009](../../docs/adr/0009-a-device-joins-from-the-hub.md)).

It needs a Linux with glibc 2.36 or newer, systemd, and the system's CA certificates (`ca-certificates`, there on any standard
install; a minimal image may lack it): Debian 12, Raspberry Pi OS (bookworm, 64-bit or 32-bit), Ubuntu 24.04, or newer. A 32-bit build is for
ARMv7 and newer: a Pi 2, 3, 4 or 5 or a Zero 2, not the first Pi or the first Zero.

## Install

1. Download `waypoint-pilot-<version>-linux-<arch>.tar.gz` from the latest `pilot-*` release, for your machine (`uname -m`: `x86_64`;
   `aarch64`, which is `arm64`; or `armv7l`, which is `armv7`), with `SHA256SUMS`, and check it:

   ```sh
   sha256sum --check --ignore-missing SHA256SUMS
   tar -xzf waypoint-pilot-*-linux-*.tar.gz && cd waypoint-pilot-*/
   ```

2. Put Pilot in place, with a user of its own:

   ```sh
   sudo install -m 755 pilot /usr/local/bin/pilot
   sudo useradd --system --no-create-home --shell /usr/sbin/nologin pilot
   sudo install -d -m 755 /etc/waypoint
   sudo install -m 640 -g pilot pilot.env /etc/waypoint/pilot.env
   ```

3. Fill in `/etc/waypoint/pilot.env`: your Tower's address, and a key of its own:

   ```sh
   sudo sed -i "s|^PILOT_SECRET_KEY=$|PILOT_SECRET_KEY=$(openssl rand -base64 32)|" /etc/waypoint/pilot.env
   sudoedit /etc/waypoint/pilot.env   # PILOT_TOWER_URL=
   ```

4. Start it, now and at every boot:

   ```sh
   sudo install -m 644 waypoint-pilot.service /etc/systemd/system/
   sudo systemctl enable --now waypoint-pilot
   ```

## Add it in the Hub

Not signed in yet, Pilot waits with a code, good for ten minutes, then another:

```sh
journalctl -u waypoint-pilot -o cat | grep -o '"code":"[^"]*"' | tail -1
```

In the Hub, add a device **With a code**, enter it, and sign it in as yourself. It links, and shows up under its name. What it may offer your
agents is up to you, there.

## In a container

The same Pilot comes as an image, `ghcr.io/realnighthawk/waypoint-pilot`, for amd64 and arm64: for a machine that runs containers, a NAS
say. Give it a volume for its data, the same three settings, and a hostname, which is its name:

```sh
openssl rand -base64 32 > pilot.key   # once; keep it
docker run -d --name waypoint-pilot --restart unless-stopped --hostname nas -v waypoint-pilot:/data \
  -e PILOT_TOWER_URL=https://your-tower.example -e PILOT_SECRET_KEY="$(cat pilot.key)" -e PILOT_DATABASE_PATH=/data/pilot.db \
  ghcr.io/realnighthawk/waypoint-pilot
docker logs waypoint-pilot 2>&1 | grep -o '"code":"[^"]*"' | tail -1
```

Run it again with the same key, kept in `pilot.key`: with another, its connections' sign-ins can't be opened. Podman takes the same command.

## A Pilot of your own

For a service of your own, as real code: a Rust binary that calls `pilot_server::serve` with its adapters ([ADR 0016](../../docs/adr/0016-a-pilot-of-your-own.md)).
Each adapter opens a session that lists its tools and runs them ([`pilot::adapter`](../../crates/pilot/src/adapter.rs)); everything else, the
link, the code to join with, switches and the log, is Pilot's own. MCP servers can still be connected to it in the Hub.

```rust
#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let homelab = pilot_server::Offer {
        name: "homelab".into(),
        title: "Homelab".into(),
        description: "The services running at home.".into(),
        adapter: std::sync::Arc::new(Homelab),
    };
    pilot_server::serve(vec![homelab]).await
}
```

It takes the same settings as this one. Give it a `PILOT_DEVICE_ID` of its own, `nas-homelab` say: unset, it takes the hostname, which
another Pilot on the machine may already have. It joins as its own device, with its own code.

## Settings

Besides the three in `pilot.env`:

| Setting | What it is |
|---|---|
| `PILOT_DEVICE_ID` | Its name, instead of the hostname. |
| `PILOT_SIGN_IN` | `false` for a device your Tower knows by its network instead. Unset, it signs in when Tower is reached over https. |
| `PILOT_LISTEN` | Pilot's own API, `127.0.0.1:8000` by default. Nothing needs to reach it: Tower's requests come over the link Pilot dials. |
| `PILOT_TOWER_PROXY` | A SOCKS5 proxy for the link alone (`socks5h://127.0.0.1:1055`). |
| `PILOT_ICONS_DIR` | Where icons are kept, instead of beside the database. |

## Update, or remove

To update, put the new `pilot` in `/usr/local/bin` and `sudo systemctl restart waypoint-pilot`. To remove it, remove it in the Hub, then
`sudo systemctl disable --now waypoint-pilot` and delete `/usr/local/bin/pilot`, `/etc/waypoint` and `/var/lib/pilot`.

## Making a release

`deploy/linux/release.sh <version>` builds Pilot for both architectures from this checkout, with the repository's Dockerfile and docker or
podman (`CONTAINER=podman`), checks each binary is its architecture's, and packs each with these files, with `SHA256SUMS`, in
`target/linux-release`. A release `pilot-<version>` carries those.
