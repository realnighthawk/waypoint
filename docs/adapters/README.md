# Adapters

Waypoint asks two questions about whoever reaches it, each through an interface, so it is tied to no provider:

| Question | Interface | Adapters today |
|---|---|---|
| Who is calling Tower? | `CallerIdentity` ([`auth.rs`](../../crates/tower/src/auth.rs)) | [Clerk](clerk.md) for people and agents, [Kubernetes](kubernetes.md) for workloads beside Tower |
| Which device is at the other end of a link? | `PeerIdentity` ([`peer.rs`](../../crates/tower/src/peer.rs)) | [Tailscale](tailscale.md) |

The other way round needs no adapter: a device knows its Tower by Tower's own key, and the link is encrypted on any network (ADR 0003, 2b).

Each is off until it is configured. **Without a caller-identity adapter, whoever reaches Tower is served; without a peer-identity adapter, whoever
reaches it may link as any device.** Tower says so in its log when it starts. Run it that way only on a network you trust.

Adding one is implementing its trait, one method each, and choosing it in Tower's `main.rs` from a setting of its own. Several caller-identity
adapters can be on at once; the first that knows the caller names it.

What brings tools into a Pilot is an adapter too: see [ADR 0003](../adr/0003-identity-and-capabilities-come-in-through-adapters.md).
