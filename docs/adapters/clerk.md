# Clerk: who is calling

Verifies [Clerk](https://clerk.com) session tokens (a person, in an app of yours) and OAuth access tokens (an agent acting for them) against the
instance's public keys. The agent is the token's OAuth client, which is what rules, the block list and the call log go by.

| Setting | What it is |
|---|---|
| `TOWER_CLERK_ISSUER` | The Clerk instance's address. Setting it turns the adapter on. |
| `TOWER_CLERK_ACCEPTS` | The person (`user_…`) or organization (`org_…`) this Tower is for. A valid token proves an account, not that. |
| `TOWER_CLERK_AUDIENCE` | What an agent's token must be for: the public address of `/hub/mcp`. Unset, agents are refused. |
| `TOWER_AUTH_ENFORCE` | `true` refuses callers who are not accepted. Until then they are only logged, to see who would be. |

Clerk's access tokens stay valid until they expire, up to a day after they are revoked. To cut an agent off at once, block it in Tower.
