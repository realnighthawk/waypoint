# ADR 0016 — A Pilot of your own: the core, served with your adapters, as a device of its own

- **Status:** accepted, 2026-12-28
- **Extends:** [ADR 0010](0010-a-linux-device-is-the-pilot-binary.md) (a Linux device is the Pilot binary, in flavours), by
  [ADR 0013](0013-the-core-holds-what-is-shared.md) and [ADR 0014](0014-adapters-implement-the-core-through-an-sdk.md)

## Context

What a device offers changes: an app installed, a service started on a Mac or a server at home. The shipped flavours offer what they were
built with: the Mac's and the iPhone's apps Apple's own apps and the device's hardware, `pilot-server` the MCP servers the person
connects. Something else, a service of the person's own, has two ways in today: an MCP server, connected by its address, or code in a
flavour's adapter, which ships with that flavour.

Other ways were weighed:

- **Recipes, or scripts an agent writes:** a tool is then only as good as whoever wrote it on the spot, and no two runs need be the same.
- **A program that registers with a running Pilot,** over a local socket: it would need its own protocol, and the link, sign-in, switches,
  call log, sessions and events again, which a Pilot already has with Tower.
- **WebAssembly components, loaded and unloaded:** a sandbox and a runtime to keep, for adapters from others, which no one is asking for.

## Decision

1. **A Pilot of your own is a binary.** It calls `pilot_server::serve` with its adapters, each offering one connection by name. Everything
   else is the core's, as for every flavour: the link to Tower, joining with a code, the credentials, switches, the call log, sessions and
   events.
2. **Beside them, the MCP servers the person connects.** An offered connection's address is `device:<name>` and opens with its adapter;
   any other address is an MCP server, opened by `adapter-mcp`, as on every Pilot. Each offered connection is connected the first time; after
   that, the person's switch decides.
3. **It is a device of its own.** One machine may run several Pilots, each linked as itself and named by `PILOT_DEVICE_ID`, which then
   must be set: unset, a Pilot takes the machine's hostname, which another may have. Each has its own Stop and log.
4. **Hardware is the shipped app's.** On a Mac or an iPhone, the shipped app is the one Pilot with an interface (ADR 0015); a Pilot of your
   own declares no hardware, so offers no interface.
5. **What every flavour shares is in the core** (ADR 0013): offering a flavour's own connections (`pilot::services::offer`) and asking a
   Pilot's own API (`pilot::api::send`), which `pilot-native` and `pilot-server` both use.

## Consequences

- A service of your own gets real code, compiled and tested once, and every call runs it; no new protocol between Pilot and Tower.
- `pilot-server`'s binary is `serve` with no adapters of its own, and behaves as before.
- The Hub shows one machine as several devices, and agents see its tools under each device's name.
- An iPhone runs one Pilot, its app's: what it offers comes with the app.
- A Pilot of your own is written in Rust for now. UniFFI makes bindings for other languages too, if ever one is wanted.
