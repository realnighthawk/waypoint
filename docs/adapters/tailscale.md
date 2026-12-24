# Tailscale: which device is linking

Two separate uses, either without the other:

- **To reach Tower.** Any private network does. The charts can put a release on a [Tailscale](https://tailscale.com) network (a tailnet) with a
  sidecar, and the Raspberry Pi image and the Mac app use the machine's own Tailscale.
- **To know which device is linking.** Tower asks the sidecar which node is at the other end of a link. The first node to link with a device id
  owns it, and any other is refused until the device is removed.

## In the charts

`tailnet.enabled` gives a release a sidecar (`waypoint-lib/templates/_tailnet.tpl`): Tailscale's own image, in userspace mode, so it needs no
privileges. On a Tower it also shares the sidecar's socket and sets
`TOWER_TAILSCALE_SOCKET`, which turns the adapter on: Tailscale knows which node is behind each connection it proxies to localhost. A Pilot's link to Tower, and only that, goes through the
sidecar's SOCKS5 port (`PILOT_TOWER_PROXY`), so its services and outside connections stay on the cluster network. The node keeps its identity in
the Secret `<release>-tailnet`, which only its own pod may read or change.

## Setting it up

1. In the tailnet's policy, a parent tag for Waypoint's OAuth client that owns the device tags (a client may issue keys only for tags its own tags
   own), and for each tenant a tag, with a grant that lets its Pilots reach only its Tower:
   ```json
   "tagOwners": {
     "tag:waypoint": ["autogroup:admin"],
     "tag:tower": ["autogroup:admin", "tag:waypoint"],
     "tag:pilot": ["autogroup:admin", "tag:waypoint"],
     "tag:tenant-<name>": ["tag:waypoint"]
   },
   "grants": [
     { "src": ["tag:tenant-<name>"], "dst": ["tag:tenant-<name>"], "ip": ["tcp:8100"] }
   ]
   ```
2. An OAuth client with the scope Keys → Auth Keys: write and the tag `tag:waypoint`. Its secret goes in the Secret that
   `tailnet.authKey.existingSecret` names.
3. A Mac uses the Tailscale already on it, so it needs a grant of its own:
   `{ "src": ["<the Mac>"], "dst": ["tag:tenant-<name>"], "ip": ["tcp:8100"] }`. A tagged Mac is its tag, not its owner. Until the grant holds,
   Tower's name does not even resolve.

A Raspberry Pi image joins with Tailscale SSH on, since it runs no other SSH server. To read a Pi's logs, let the admins in:

```json
"grants": [{ "src": ["autogroup:admin"], "dst": ["tag:pilot"], "ip": ["tcp:22"] }],
"ssh": [{ "action": "accept", "src": ["autogroup:admin"], "dst": ["tag:pilot"], "users": ["root"] }]
```
