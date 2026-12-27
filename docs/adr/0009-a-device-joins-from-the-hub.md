# ADR 0009 — A device joins from the Hub

- **Status:** accepted, 2026-12-27
- **Builds on:** [ADR 0003](0003-identity-and-capabilities-come-in-through-adapters.md) (Tower authenticates; the device decides),
  [ADR 0004](0004-a-mac-is-a-device-through-a-menu-bar-app.md) (a device signs in as the person, through the Waypoint app's OAuth client),
  [ADR 0007](0007-the-device-decides-tower-carries.md) (the device decides; Tower carries)

## Context

A Mac or an iPhone signs in from its own app: the app asks its Pilot to begin, opens the browser, and gives the Pilot what the browser returns.
A device with no screen of its own (a Linux box, ADR 0010) has no app and no browser. The person has the Hub, on a phone or a laptop, and the
Hub already shows each device as its Pilot says it is, through Tower.

What stands in the way is the first sign-in: Tower reaches a Pilot only over that Pilot's link, and a Pilot links only once signed in. That is
on purpose. A link that is not signed in would let anyone's box attach to a person's Tower.

## Decision

1. **Signing in is the Pilot's API.** `GET /api/sign-in` says how the Pilot stands (signed out, waiting to join, signing in, signed in as whom);
   `POST /api/sign-in` begins, and gives the address to open in a browser; `POST /api/sign-in/finish` takes what the browser returned. The
   Mac's and iPhone's apps use it as they use the Pilot's native calls now, and so does the Hub. The Pilot keeps its own tokens, as now.
2. **A device that is not signed in waits.** It dials the waiting room of whoever fronts Tower (a Tower on its own has its own), and is given a
   short code, `KTRM-4821`, which it shows where it can: in its log and console, or in its app. Waiting, it reaches no Tower, offers no tool,
   and serves nothing but its sign-in API.
3. **The person claims it with the code.** In the Hub they add a device by its code. Being signed in, the Hub says whose it is, and the front
   hands that waiting link to their Tower as a device not signed in yet. A code is used once, and is good for a few minutes.
4. **The Hub signs it in through its own API.** Tower carries the Hub's calls to the claimed device's sign-in API, and nothing else of it. The
   person signs in in their own browser, as the Waypoint app's client, as the Mac does; what the browser returns goes back to the Pilot, which
   makes its tokens itself. The front and Tower hold no token of the device's.
5. **Then it links as any device.** Signed in, the Pilot drops the waiting link and links as ADR 0004 has it, under its own name (ADR 0008).
   What the Hub shows of it, signed in, linked or not, is what the Pilot says.
6. **Either way, for every device.** A Mac or an iPhone may also be signed in from the Hub with its code; a device with no screen only that way.
   Signing out, from the app or the Hub, is the same call.

## Nothing is added to authentication

| What has to be trusted | What already covers it |
|---|---|
| Who claims a waiting device | The person signed in to the Hub, as for anything they do there. |
| That the device signs in as the person | The same OAuth client and sign-in the Mac uses (ADR 0004); only the browser is elsewhere. |
| That a waiting device can do no harm | It reaches nothing but its own sign-in API until it is signed in, and its code is used once. |
| That nobody else holds the device's tokens | The Pilot makes them from what the browser returned, with the secret it began the sign-in with. |

## Consequences

- A device with no screen joins from the Hub; nothing secret is copied onto it, and no network of Tower's is needed to join.
- The apps' sign-in screens and the Hub's are the same calls; the Pilot's state is said in one place.
- Tower gains a link that is not signed in, which reaches only the sign-in API of its device. The front gains the waiting room and claiming.
- The Waypoint app's OAuth client gains a return address on the front, for a sign-in begun from the Hub.

## Build order

1. The Pilot's sign-in API, used by the Mac's and iPhone's apps in place of their native calls.
2. The waiting room and claiming by code, at the front and in Tower; a waiting link reaches only the sign-in API.
3. The Hub's "Add a device": the code, then the sign-in, then the device as its Pilot says it is.

## Not this

- **A key made in the Hub and copied onto the device:** a second way to join, and a secret to handle.
- **Joining by a tailnet's tag, as ADR 0002 did:** it ties every device to one network provider.
- **The front keeping the sign-in for the device and passing it tokens:** the front would hold what only the device should.
