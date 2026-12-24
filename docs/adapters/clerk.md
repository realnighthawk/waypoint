# Clerk: who is calling

Verifies [Clerk](https://clerk.com) session tokens (a person, in an app of yours) and OAuth access tokens (an agent acting for them) against the
instance's public keys. The agent is the token's OAuth client, which is what rules, the block list and the call log go by.

| Setting | What it is |
|---|---|
| `TOWER_CLERK_ISSUER` | The Clerk instance's address. Setting it turns the adapter on. |
| `TOWER_CLERK_ACCEPTS` | The person (`user_…`) or organization (`org_…`) this Tower is for. A valid token proves an account, not that. |
| `TOWER_CLERK_AUDIENCE` | What an agent's token must be for: the public address of `/hub/mcp`. Unset, agents are refused. |
| `TOWER_CLERK_DEVICE_AUDIENCE` | What the token of a device its person signed in on must be for: the public address of `/device/link`. Unset, devices are known by their network alone. |
| `TOWER_AUTH_ENFORCE` | `true` refuses callers who are not accepted. Until then they are only logged, to see who would be. |

Clerk's access tokens stay valid until they expire, up to a day after they are revoked. To cut an agent off at once, block it in Tower.

## Devices that sign in

A Mac on no network of Tower's links by its person's sign-in ([ADR 0004](../adr/0004-a-mac-is-a-device-through-a-menu-bar-app.md), 5). Whatever is in
front of Tower serves, at its public address:

- `/device/link`: Tower's own, WebSocket upgrades and the `Authorization` header passed on. Without a token it answers 401.
- `/.well-known/oauth-protected-resource/device/link`: the resource `<address>/device/link`, and Clerk as its authorization server.
- `/device/client.json`: the app as an OAuth client, with `client_id` this address itself, `redirect_uris`
  `["org.nighthawklabs.waypoint:/signed-in"]`, `application_type` `native` and `token_endpoint_auth_method` `none`.

Accept there only tokens whose `client_id` is that document's address: any other client a person approved could ask for the same audience.
