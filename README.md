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

An iPhone joins with an app too, which for now you [build and sideload yourself](#sideload-the-iphone-app).

Any Linux machine (a Raspberry Pi, a NUC, a NAS, a VPS) joins with Pilot itself: [`deploy/linux`](deploy/linux) has the steps, and each `pilot-*`
release the binary. Not signed in, a device shows a code, and you add it in the Hub with that.

## Sideload the iPhone app

It offers the phone's location, Apple Maps, calendar, reminders, alarms of its own, contacts and Apple Health, each only once you turn it on. An agent can also prepare directions, a message, an
email, a call, music, a link to
open in its app, an alarm or one of your shortcuts, which you start with a tap. It isn't in the App Store, so you build it and put it on your own phone. You need:

- an iPhone with iOS 26 or later, and a Mac with Xcode 26, signed in to your Apple account (Xcode, Settings, Accounts)
- a paid [Apple Developer Program](https://developer.apple.com/programs/) membership: the app uses notifications, which Apple doesn't give free accounts
- [Homebrew](https://brew.sh), and [Rust](https://rustup.rs) by `rustup`

1. Get the code and the tools:

   ```sh
   git clone https://github.com/realnighthawk/waypoint && cd waypoint
   brew install xcodegen
   rustup target add aarch64-apple-ios
   ```

2. Build it. The team is the ten characters under Membership details in [your Apple account](https://developer.apple.com/account), and the id is any
   of your own. The hub is your Tower's address as the phone sees it, or `https://api.nighthawklabs.org` if you have an account with us.

   The Tower from [Try it](#try-it) answers only its own machine. For a phone to reach it, turn on [an adapter](docs/adapters/README.md) that says who
   is calling, then change `127.0.0.1` in `compose.yaml` to that machine's address on your network.

   ```sh
   WAYPOINT_TEAM=ABCDE12345 WAYPOINT_ID=com.example.waypoint WAYPOINT_HUB=http://192.168.1.20:8100 apps/ios/build.sh
   ```

3. Connect the iPhone by cable and trust the Mac. On the phone, turn on Developer Mode (Settings, Privacy & Security), which restarts it. Then find the
   phone's name and install the app:

   ```sh
   xcrun devicectl list devices
   xcrun devicectl device install app --device "My iPhone" apps/ios/build/Build/Products/Release-iphoneos/Waypoint.app
   ```

4. Open Waypoint, turn it on, and choose what your agents may use.
5. For alarms in the Clock app, make a shortcut named `Waypoint Alarm` in the Shortcuts app, with one action: Clock's Create Alarm, with Shortcut Input as its time. Apple
   lets no other app put an alarm there. Waypoint's own alarms need no shortcut and no tap, and are listed in Waypoint.

**Agents reach a phone you built yourself only while the app is open.** To answer while it sleeps, it is woken by a notification, which only the holder
of your team's push key can send. That takes a service of your own in front of Tower ([ADR 0005](docs/adr/0005-a-phone-sleeps-and-is-woken-for-a-call.md)).
To update, pull, build and install again; the app keeps its settings.

## Docs

- [Adapters](docs/adapters/README.md): who is calling, and which device is linking
- [ADR 0001: Tower is its own service, and devices sit behind it](docs/adr/0001-tower-is-its-own-service-and-devices-sit-behind-it.md)
- [ADR 0002: A Raspberry Pi Pilot from one flashed image](docs/adr/0002-a-raspberry-pi-pilot-from-one-flashed-image.md) (superseded by 0010)
- [ADR 0003: Identity and capabilities come in through adapters](docs/adr/0003-identity-and-capabilities-come-in-through-adapters.md)
- [ADR 0004: A Mac is a device, through a menu bar app](docs/adr/0004-a-mac-is-a-device-through-a-menu-bar-app.md)
- [ADR 0005: A phone sleeps, and is woken for a call](docs/adr/0005-a-phone-sleeps-and-is-woken-for-a-call.md)
- [ADR 0006: A live session is one stream with modes](docs/adr/0006-a-live-session-is-one-stream-with-modes.md)
- [ADR 0007: The device decides; Tower carries what it accepted](docs/adr/0007-the-device-decides-tower-carries.md)
- [ADR 0008: A tool is named by its device](docs/adr/0008-a-tool-is-named-by-its-device.md)
- [ADR 0009: A device joins from the Hub](docs/adr/0009-a-device-joins-from-the-hub.md)
- [ADR 0010: A Linux device is the Pilot binary, in flavours](docs/adr/0010-a-linux-device-is-the-pilot-binary.md)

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
