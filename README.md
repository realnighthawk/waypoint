# Waypoint

One door to every capability, wherever it runs.

| Component | What it is |
|---|---|
| [`crates/tower`](crates/tower) | The per-tenant front door. Devices dial a link to it and declare what they serve by name; it sends each request over the link of the device that declared the name, asks devices live for any list, and keeps the event log. Serves `/hub/mcp`, `/hub/apps/*`, `/hub/api/*`, `/hub/oauth/*` and `/hub/events` (pull and SSE). |
| [`crates/pilot`](crates/pilot) | A device's tool interface. It turns the device's built-in and external engines into tools and holds their credentials. All in Rust; on a Mac it runs inside a Swift app ([`apps/macos`](apps/macos)). |
| [`crates/common`](crates/common) | What Tower and Pilot share: the device contract and the client for an MCP server further down. |

Waypoint is tied to no identity provider and no network product: both come in through [adapters](docs/adapters/README.md).

## Try it

With Docker, on one machine:

```sh
curl -fsSLO https://raw.githubusercontent.com/realnighthawk/waypoint/main/compose.yaml
echo "PILOT_SECRET_KEY=$(openssl rand -base64 32)" >> .env
docker compose up -d
```

That is Tower and a first device, `home`. Give `home` something to offer, here a public MCP server that answers questions about GitHub repositories:

```sh
curl 'http://localhost:8100/hub/api/connections?device=home' -H 'content-type: application/json' \
  -d '{"name": "deepwiki", "url": "https://mcp.deepwiki.com/mcp", "auth": {"kind": "none"}}'
```

Then point your agent at `http://localhost:8100/hub/mcp`. In Claude Code: `claude mcp add --transport http waypoint http://localhost:8100/hub/mcp`.

A Mac joins with its own app, which offers its Calendar, Reminders, Notes, Chrome and more: [download it](https://github.com/realnighthawk/waypoint/releases/latest/download/Waypoint.dmg) (macOS 26, Apple silicon) or
build it from [`apps/macos`](apps/macos). In its Settings, choose *My own Tower* and give this one's address, `http://localhost:8100` on the same Mac.

An iPhone app is in the making ([`apps/ios`](apps/ios)): a phone sleeps, and is woken when an agent asks something of it.

## Docs

- [Adapters](docs/adapters/README.md): who is calling, and which device is linking
- [ADR 0001: Tower is its own service, and devices sit behind it](docs/adr/0001-tower-is-its-own-service-and-devices-sit-behind-it.md)
- [ADR 0002: A Raspberry Pi Pilot from one flashed image](docs/adr/0002-a-raspberry-pi-pilot-from-one-flashed-image.md)
- [ADR 0003: Identity and capabilities come in through adapters](docs/adr/0003-identity-and-capabilities-come-in-through-adapters.md)
- [ADR 0004: A Mac is a device, through a menu bar app](docs/adr/0004-a-mac-is-a-device-through-a-menu-bar-app.md)
- [ADR 0005: A phone sleeps, and is woken for a call](docs/adr/0005-a-phone-sleeps-and-is-woken-for-a-call.md)

## Build

Rust stable, one Cargo workspace: `cargo test`. The tests that start a Tower need Docker, for its Postgres. The Mac app: `apps/macos/build.sh`, with Xcode 26
and `xcodegen`. It is signed for this Mac only unless `WAYPOINT_TEAM` names your Apple developer team (or the file `apps/macos/team` does). `WAYPOINT_HUB` (or the
file `apps/macos/hub`) is where its people sign in; without one, each names their own Tower.

## Run

Tower needs a Postgres (`TOWER_DATABASE_URL`) and listens on 8100. A Pilot keeps its own data in SQLite, and is told where Tower is
(`PILOT_TOWER_URL`) and what this device is called (`PILOT_DEVICE_ID`). It dials Tower, so a device needs no open port, only a way to reach it: the
same network, a VPN, or a tunnel. A Mac can also link from anywhere by its person's sign-in ([Clerk](docs/adapters/clerk.md#devices-that-sign-in)). Every setting is described in `crates/tower/src/config.rs` and `crates/pilot-server/src/config.rs`.

Before Tower can be reached by anyone else, turn on a caller-identity adapter: without one it serves whoever reaches it.

- `Dockerfile` builds both services (`--target pilot`, `--target tower`), cross-compiled for linux/amd64 and linux/arm64, on a
  distroless nonroot base.
- `deploy/charts`: `tower` and `pilot`, each installed as its own release (a Pilot is a device, deployed apart from Tower), and
  `waypoint-lib`, the templates they share.
  ```sh
  helm install tower oci://ghcr.io/realnighthawk/waypoint-charts/tower --set database.url=postgres://…
  helm install home oci://ghcr.io/realnighthawk/waypoint-charts/pilot --set deviceId=home --set towerUrl=http://tower:8100 \
    --set icons.endpoint=… --set icons.bucket=… --set icons.existingSecret.name=…
  ```
- CI (`.github/workflows/ci.yml`) tests, and checks the charts against the Kubernetes schemas.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md), and [SECURITY.md](SECURITY.md) for reporting a weakness.

## License

[Apache License 2.0](LICENSE).
