# ADR 0003 — Identity and capabilities come in through adapters

- **Status:** accepted, 2026-12-22 (proposed 2026-12-21)
- **Builds on:** [ADR 0001](0001-tower-is-its-own-service-and-devices-sit-behind-it.md) (Tower is its own service, and devices sit behind it)

## Names

- **Adapter:** one source of capabilities or identity, plugged into an interface. It decides *what* is available: which tools exist,
  how a call runs, the OS permissions it needs, its events. Examples: an identity provider (in Tower); MCP upstream, Home Assistant, macOS
  Accessibility, Android intents (capabilities, in Pilot).
- **Flavour:** one shippable build of Pilot: the Pilot core plus a chosen set of capability adapters, packaged for a platform. It decides
  *how that Pilot runs*: process model (daemon or app), packaging and signing, store review, how the device stays reachable or wakes, and
  the bridge to native adapters. The platform is a property of a flavour, not the flavour itself: two flavours may share a platform
  (a lean Pi image and a full server build).
- **The relation:** one adapter ships in many flavours (MCP upstream is in all of them); one flavour bundles many adapters. Tower has
  identity adapters (for people and agents, and for peers) and no flavours.

## Context

Waypoint has two layers. The **auth layer** decides who is asking, what they may do, keeps the record of it and holds the credentials. The
**capability layer** brings in what a device can do and offers it to agents as tools.

Today neither layer has a boundary to plug into:

- Tower checks no identity. It trusts the router (which finds the tenant from who is signed in) and the cluster network, and passes the
  `x-waypoint-caller` header to Pilot as the request carried it. Pilot logs that caller and believes it.
- The only permission is a per-tool on/off switch, the same for every agent.
- Pilot's only source of tools is an upstream MCP server, built straight into Pilot. A Mac, a phone or a home hub has no way in.

We don't want to build an identity provider or rewrite each OS's integrations. We want to bring existing ones in.

## Decision

1. **Callers are identified in an auth layer beside Tower's routing.** Tower aggregates devices and routes to them. For each request it asks
   the caller-identity adapter one question, who is this, and gets a **principal** (the tenant, the person and the agent client asking) or a
   refusal. Tower knows nothing of owners, tenants' membership, block lists or providers. Every `/hub/*` route goes through the adapter
   except the OAuth callback and the client metadata document, which carry no token by design; `/healthz` stays open.
   An adapter for an identity provider verifies its session tokens (people) and OAuth access tokens (agents) against its public keys. A valid
   token proves an account, not that this Tower is the person's, so the adapter's own settings name the person or organization it accepts.
   The first is for [Clerk](../adapters/clerk.md).

1a. **The router forwards the caller's own token.** Today it accepts one OAuth client and passes on only the person's id, so every agent
   looks the same. The agent is the token's OAuth client, so Tower's adapter must see the token.

1b. **Revocation is a block list in the auth layer,** checked on every request. Access tokens are often JWTs that stay valid until
   they expire, so revoking at the provider alone is not immediate.

1c. **Callers without a token are refused.** Checking starts by only logging who would be refused; enforcement follows. Workloads beside Tower come
   in through an adapter of their own ([Kubernetes](../adapters/kubernetes.md)).

2. **Tower authenticates; Pilot authorizes and records.** Tower stamps the principal onto each request it sends over the link. Pilot
   trusts the stamp because it knows who is at the other end of the link (decision 2b), then checks its policy, then runs or refuses
   the call, and writes the record. The principal replaces the unverified `x-waypoint-caller` header, and Tower drops any a caller sent.

2a. **Peers are identified through a peer-identity interface.** The interface answers one question:
   who is at the other end of this connection. Tower uses it to bind a link to its device: it asks the network who the linking node is
   and accepts only that node's device id, so enrolment is no longer just reaching Tower. A device id is bound to the
   node's stable id on its first link, never to its hostname, which may change. The first adapter is
   for [Tailscale](../adapters/tailscale.md); mutual TLS or SPIFFE can be others.

2b. **A device knows its Tower by Tower's own key** (decided 2026-12-23, in place of asking the network, which a device cannot always do and
   which would tie it to one provider). Tower makes a key on its first start and keeps it in its database. The link is TLS 1.3 inside the upgrade,
   with that key; a device remembers the certificate it met on its first link to an address and refuses any other, before it sends anything. So
   the first link is taken on trust, as with SSH. If Tower is made anew the person says to trust it: in the Mac app's settings, or
   `DELETE /api/tower` on the device itself. Tower still accepts the older link without TLS; no current Pilot asks for it.

3. **Policy lives in Pilot and is Waypoint's own data.** A rule **allows or denies** an agent (or any agent) a connection or one of its tools.
   An identity provider says who is asking, not what they may do on a device. The most specific rule decides: one naming the agent before one
   for any agent, then one naming the tool before one for the whole connection. With no rule a call is allowed. The person themselves is not
   held to rules. An agent refused everywhere is blocked at Tower (1b), and only the person changes rules, blocks, switches and connections.
   An agent reaches `/hub/mcp` and `/hub/api/tools` alone, and both show it only what it may use and the device each tool is on: not the rules, other agents or other devices. A
   refused call says the tool is not available, and the reason is in the call log. Our own workloads beside Tower also read the notices.
   Pilot evaluates rules with **casbin-rs**, from rows in its own SQLite: casbin's sqlx adapter is on an older sqlx than Pilot. The check
   sits behind Pilot's own interface, so a richer engine (Regorus) can replace it if policy ever needs logic over arguments or time.

3a. **Waypoint does not ask for approval; the agent does.** Agents already ask the person before running a tool, with the conversation in front
   of them, so asking again here would be the same question twice. Waypoint's rules are the limit that holds whatever an agent is told, or
   if its own prompts are off. An agent that runs with nobody watching is held by denying it what it must not do; pausing it for an answer
   is for whatever runs that agent.

4. **Pilot writes the audit record, and keeps it.** Each call's record holds the principal, the tool, the decision (allowed or denied) and the
   outcome. It stays on the device that ran the call: Tower asks the linked devices for it when someone looks, and stores none of it. A
   device's record is out of reach while it is offline, and goes with it when it is removed.

5. **Capabilities come in through an interface in Pilot.** A capability adapter offers tools, runs a call, reports its availability and the
   OS permissions it holds or needs, and raises events. Pilot translates what adapters offer into MCP tools, applies policy and records the
   call. Today's upstream MCP connections and engine app APIs become the first two adapters.

6. **Adapters run in-process, and Pilot ships in flavours.** The Pilot core (the link, MCP, policy, audit, credentials) becomes a library.
   Each flavour is a build of that core with its chosen adapters baked in, for one platform. The first set: **server** (Linux: the
   cluster, cloud devices, the Pi), **macOS**, **Linux desktop**, **Android**, **iOS**, later **Windows**. An adapter is written once
   and listed in every flavour that ships it. Native adapters written in Swift or Kotlin implement the Rust interface through **UniFFI**. The
   hello on the link declares the flavour and its adapters along with the names.

6a. **Pilot keeps its data in SQLite,** compiled in through sqlx, on every flavour. A Mac or a phone cannot be asked to run Postgres, and one
   store for all flavours keeps one schema and one set of queries. Tower stays on Postgres. Considered: pgrust (a server, AGPL, and by its
   own account not ready for production), pglite-oxide (one connection, no iOS or Android build), postgresql_embedded (a whole Postgres
   beside the app, no mobile), Turso (reads SQLite files, so it stays open; not yet 1.0).

7. **No separate capability names.** Tools stay `<connection>__<tool>`. What an agent can use is what an adapter offers and policy
   grants it.

## Consequences

- `crates/pilot` splits into a core crate and flavour builds. The server flavour is today's Pilot, with the MCP upstream and engine adapters
  moved behind the interface.
- Tower's one stored secret is its own key (2b). Whoever can read its database could pose as it.
- Blocking an agent refuses it at Tower at once, and so on every device.
- Pilots on the cluster need a volume for their SQLite file, and each existing Pilot's data (connections, sealed credentials, tool switches,
  icons) moves over from Postgres once.
- Enforcement stops every workload that calls Tower without an identity, until it is given one.
- Agents in consumer apps can reach Waypoint once an identity provider's adapter exists, since `/hub/mcp` becomes an OAuth-protected MCP server.
- Pilot's `tool_calls` table gains the verified principal and the decision; refusals are recorded.
- Mobile and desktop flavours are native apps that embed the Rust core, so each has its own release and store process.

## Open

- **Where policy is edited:** the Hub writes rules through Tower to the device's Pilot; a rule is about one connection, so it lives on the device that serves it.
