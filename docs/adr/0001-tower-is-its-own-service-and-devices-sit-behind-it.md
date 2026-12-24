# ADR 0001 — Tower is its own service, and devices sit behind it

- **Status:** proposed, 2026-12-05

## Names

- **Tower:** the per-tenant front door to every capability (called "the hub" while this was being designed). Its routes stay `/hub/*`.
- **Pilot:** a device's tool interface.
- **Waypoint:** the project as a whole: Tower, the devices and their Pilots.

## Context

Pilot began as a single hub beside its engines (maps, finance and so on), all in one namespace of a cluster and sharing a Postgres. We want capabilities to run anywhere: a Raspberry Pi with
its own database and engines, the tenant namespace, later other machines. Each of these is a **device**. A device must attach to the
platform without being reachable from anywhere else, and without the agents or the apps knowing which device serves what.

Today nothing in Pilot or the engines checks a caller. They believe a header naming the user, because a NetworkPolicy lets only the
router and the tenant's own pods reach them. That holds inside one namespace. It does not hold on a home network.

## Decision

1. **A device is a self-sufficient web server.** It runs **Pilot, its tool interface**, in front of its engines and the
   outside services it connects to, with its own database. Pilot is the device's one HTTP origin:

   | Path | Served by |
   |---|---|
   | `/mcp` | Pilot: every tool on the device, `<connection>__<tool>` (today's `/catalog/mcp`) |
   | `/api/tools` | Pilot: the same catalog as REST |
   | `/api/connections`, `/oauth/<connection>/{start,callback}` | Pilot: adding a service and its sign-in |
   | `/apps/<engine>/*` | The engines' own APIs, for the apps, which Pilot proxies to the engine |
   | `/healthz` | Liveness |

   Pilot **dials one link** to Tower (`common::link`) and **everything between them travels over it**; nothing ever connects in to a
   device. The link is an HTTP upgrade on Tower's port, split into streams by yamux (`tokio-yamux`), whose keepalive also finds a dead
   link. On the first stream, which Pilot opens, it declares what it serves, **by name only** (its connections, the services it can
   connect, the apps it serves), says when something agents see has changed, and hands over its notices (see 5). Tower opens a stream for
   every request it sends the device (a tool call, a tool list, an app request, an OAuth callback) and speaks plain HTTP on it, so
   Pilot serves those with its ordinary router; Pilot stays self-sufficient. The open link is the device's liveliness. The idea is
   borrowed from Zenoh (declarations that live only as long as the session); the library itself is not used.

   **Waypoint does not handle reachability and knows no network product.** It assumes a Pilot can reach its Tower, and that nothing
   outside the tenant can. Bringing them together is the deployment's job (a VPN, say), and the core names none. (ADR 0003 later let Tower
   ask the network who a device is, through an adapter.) A Pilot is told only Tower's URL (`PILOT_TOWER_URL`) and its own
   device id (`PILOT_DEVICE_ID`); its own port listens on localhost, for local use.

2. **Tower is its own service, one per tenant, in the tenant namespace.** It is the front door to capabilities. Agents and apps see
   Tower and never a device:

   | Route | Behaviour |
   |---|---|
   | `/hub/mcp` | One MCP server: the union of every online device's catalog. A call is routed by its `<connection>` prefix. `tools/list_changed` when a device attaches, leaves or changes its catalog. |
   | `/hub/api/tools` | The same union as REST, for a client that ranks them itself |
   | `/hub/apps/<engine>/*` | Streaming reverse proxy to the device that serves `<engine>` |
   | `/hub/api/connections`, `/hub/api/services`, `/hub/api/tool-switches` | Management: lists asked of every linked device at that moment (each item says its device, and devices that did not answer are listed as `unreachable`); a change routed by connection or service name, or by `?device=` for a connection no device offers |
   | `/hub/oauth/<connection>/{start,callback,complete}`, `/hub/oauth/client-metadata.json` | Sign-in, routed by connection; one client metadata document listing every device's callbacks |
   | `/hub/events`, `/hub/events/stream` | The event log (5) |

   For `/hub/mcp` Tower asks a device for its tools (`GET /api/tools/offered`) and runs a call outside any MCP session
   (`POST /api/tools/call`, the caller in `x-waypoint-caller`), so Tower holds no session with a device. Agents on the 2026 protocol
   hear `tools/list_changed` through their subscription; older agents, which initialize, hear it on their session.

   **Tower keeps no copy of anything a device owns.** It routes by the names each linked device declared, held in memory only while
   that link is open, and asks the device itself for the rest (its tools for `/hub/mcp`, a connection's status), at the moment it is
   needed. It holds no credentials; its only stored data is the event log (5). Tool names stay `<connection>__<tool>`, so trust grants, approvals, skills and code-mode imports are unchanged, and
   moving an engine from one device to another changes nothing an agent or an app can see. The gateway stays what it is (chat, sessions,
   notifications) and knows nothing about devices.

3. **`home` is just another device.** It is a set of containers in the tenant namespace (Pilot, its engines) that reaches Tower
   like any other device. Tower has no special case for it.

4. **The router is only the edge.** It checks who is signed in, finds the tenant, and forwards `/hub/*` to that tenant's hub. It
   knows no device and merges no catalog; the apps reach an engine at `/hub/apps/<engine>/`.

5. **Tower keeps the event log; consumers read it.** An engine holds a notice until Pilot has it (`events_pending`/`events_ack`). Pilot
   holds it in an outbox and hands it to Tower over the link, a batch at a time, until Tower confirms the batch is committed. Tower appends it to a per-tenant log in its own Postgres,
   deduplicated by event id and kept for a retention window, and serves it two ways: `GET /hub/events?after=<cursor>` to pull and
   `GET /hub/events/stream` (SSE, resumes from `Last-Event-ID`) to subscribe. Each consumer keeps its own cursor. Waypoint's job ends
   there: who an event is for, and what wakes, is the consumer's (whatever runs the agents reads the log). Pilot knows nothing of a
   gateway, agents, a harness, Temporal or sessions.

6. **OAuth keeps its callback path.** A device's `PILOT_BASE_URL` is `<router>/hub/<tenant>`, so a provider still returns to
   `/hub/<tenant>/oauth/<connection>/callback`, the one route the router serves without a login. The router forwards it to that tenant's
   Tower, which routes it by connection name. Registrations with providers do not change.

7. **Trust.** Tower is the only caller of a device. It stamps who the caller is. Waypoint's trust boundary is the network the deployment provides: whatever can reach a tenant's Tower is that
   tenant's. A device names itself when it opens its link, so nobody configures a device list. A second link claiming an id that is already linked is refused. Tower admits the router, the tenant's agents (the worker, sandboxes) and its devices, and nothing else; remote agents
   reach it through the router.

8. **Offline is visible, never hidden.** A device whose link drops (closed, or silent for 30 s) leaves the catalog (`list_changed`). Its app routes answer
   503 and name the device ("maps is on pi, which is offline"). There is no fallback to another device.

9. **Both are Rust, in one workspace.** Tower and Pilot are built in Rust in the `waypoint` repository (one Cargo workspace), on
   tokio, axum and rmcp (the official Rust MCP SDK). What both need (the device contract's types, the upstream MCP client, the streaming
   proxy) lives once in a shared crate. Waypoint is built as an independent system: Pilot has its own schema, and nothing is migrated from a live
   deployment. rmcp is pinned to one exact version (3.12.1). No Python or Go.

10. **Connections are data.** The services a device can connect (name, URL, how it signs in) are rows in Pilot's database, managed
    through its API; a built-in engine adds its own when it is deployed.
    Registering connects nothing: a service stays disconnected until the person connects it. A provider without dynamic registration (Gmail) takes its OAuth
    client id and secret when the connection is made, so Pilot has no default clients. A provider that accepts only loopback redirects
    is finished by pasting the final URL (`/oauth/<connection>/complete`). Secrets are encrypted at rest.

## Known limits

- **One Tower replica.** Tower holds each device's link in process.
- **One connection per device.** All of a device's traffic shares one TCP connection; on a lossy network a lost packet stalls every
  stream until it is resent. Fine at home scale; a second link is the remedy, not a redesign. Mark this in the code. Lift it with stateless device
  calls or a shared session store.
- **Duplicate connections are not designed for.** If two devices declare the same connection or engine, the first to declare it keeps it,
  and Tower logs an error naming both devices.
- **No tool-definition pinning yet.** A device is trusted to describe its own tools. Pilot's definition hashes are available for the
  Tower to hold a changed definition for approval later.
- **A device is enrolled by being reachable.** Whatever the network lets reach Tower may link as any device id; the network is the
  enrollment and its removal the revocation. Tower refuses a second link claiming a linked id, loudly. Device credentials can be added
  later without changing the contract's shape.

## Consequences

- Moving capabilities to the Pi is a data and deployment task (arm64 images, the engines' databases and MinIO buckets, an edge chart),
  done one engine at a time, with no change to agents or apps.
- Tower is in the path of every tool call and every app request. Large bodies (retro photos, finance statements) must be streamed, never
  buffered.
- Agents and apps point at Tower, never at a Pilot: `/hub/mcp`, `/hub/api/tools` and `/hub/apps/<engine>/`.

## Open

- Where a new connection is created when more than one device could host it. The default is `home`.
