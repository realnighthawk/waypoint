# ADR 0007 — The device decides; Tower carries what it accepted

- **Status:** accepted, 2026-12-26
- **Builds on:** [ADR 0003](0003-identity-and-capabilities-come-in-through-adapters.md) (Tower authenticates; Pilot authorizes and records),
  [ADR 0005](0005-a-phone-sleeps-and-is-woken-for-a-call.md) (a phone sleeps, and is woken for a call),
  [ADR 0006](0006-a-live-session-is-one-stream-with-modes.md) (a live session is one stream with modes); this refines how a session lives
  and is delivered when the device can't take part, and what Tower keeps of it.

## Context

ADR 0003 drew the line: Tower says who is asking, through the auth layer's adapters, and the device decides what may be done and records it.
Live sessions push against that line. A phone sleeps between links, so for most of a session nobody on the device can answer: an agent's
progress has nowhere to go, the person's Stop on the Lock Screen may start an app that does not know the session, and a session tied to
a link ends each time the phone's link does. Tower is also the only part that is up the whole time, so it is tempting to let it decide what
the device would have.

Seen on a locked iPhone (2026-12-26): a session that ended with its link, a Tower restart that lost every session, and a progress ask offered
again after the person had accepted it.

## Decision

1. **The device decides; Tower carries.** Every decision that is the person's stays on the device that serves them: what is allowed (its
   capabilities, switches and rules), whether an ask is accepted, how long a session may run, and when it stops. Tower identifies callers
   through the auth layer, routes, wakes, and holds or delivers what the device can't take now. It does not evaluate a rule, extend a
   session, or start one the device did not accept.
2. **Accepting says how to carry it.** When the person accepts a session, the device says so on its link, and says how to reach it if it
   sleeps: an address from whoever fronts Tower, and a key of its own to seal what goes there. A device that does not sleep gives neither.
   What Tower keeps of a session is what the device said when it accepted, and nothing it decided itself.
3. **A session lives as long as it was accepted for, not as long as a link.** It ends when its time is up, when the person stops it, or when
   the agent is done. A link that drops or comes back ends nothing: a phone's link comes and goes all the time. Stop is the device saying the
   session ended, over its link, from whichever of its processes the person used; a process that has just started links as any other.
4. **Delivery belongs to whoever fronts Tower** (as ADR 0005 decision 4 has it for waking). The device gets an opaque address from the front
   and gives it to Tower; Tower posts to it, and knows no notification service. The front turns a post into whatever the platform has: a wake
   today, an update of a Live Activity for progress.
5. **What is delivered is sealed for the device.** Tower seals each step with the device's key before posting it, so the front and the
   platform's push service see only sealed bytes and when they were sent, as ADR 0005 decision 4 asks of a wake. The device unseals it
   where it shows it.
6. **Tower keeps its sessions in its database.** A Tower that restarts keeps the sessions that were open, and what was accepted for each. The
   same record is what ADR 0006 decision 3 asks of Tower for the person's view: who asked, the mode, the device, when it began and ended,
   and how. What passes through a session is not kept, and the device keeps its own record (ADR 0003 decision 4).

## Nothing is added to authentication or authorization

| What has to be trusted | What already covers it |
|---|---|
| Who is asking | The auth layer's caller-identity adapters, as for any call (ADR 0003 decision 1). |
| That only the agent who asked waits on or sends to a session | Tower holds each session for the principal that began it. |
| That an acceptance or a Stop is the device's | It comes over the device's link, which the device's sign-in and install key admit (ADR 0003 2a, 2b, ADR 0004). |
| That only that device is delivered to | The front's address, sealed by the front, as a wake address is: having it reaches one device, and is not a credential. |
| That only the device reads what is delivered | The device's own key. It is encryption, not authentication. |

There are no tokens, scopes or grants: what Tower keeps is what the device said, and the device can end it at any time.

## Consequences

- Tower gains a table of sessions; ADR 0006's session record and the end of losing sessions on a restart come from it.
- A device's link ending no longer ends its sessions. Pilot keeps an accepted session until it is done, stopped or out of time, and tells
  Tower its end when it next links if it could not before. This changes the Mac's behaviour too.
- The link gains the acceptance's delivery details; the front gains an address for updating a Live Activity.
- The iPhone app starts its Live Activity able to be updated by push, keeps a key for each session, and the widget unseals what comes.
- A step sent while a phone sleeps reaches its Lock Screen; Stop works from the Lock Screen whatever the app was doing.
- A self-hosted Tower with no front to deliver for it shows progress only while the app is running, as now.

## Build order

1. Tower keeps sessions in its database: the record, and sessions surviving a restart.
2. A session's life follows what was accepted, not the link: Pilot and Tower both.
3. Stop from any of the device's processes, by the session's id.
4. The front's address for a Live Activity, and Tower posting sealed steps to it.
5. The iPhone: a Live Activity updated by push, its key, and the widget unsealing.

## Not this

- **Tower deciding for the device:** extending a session, accepting an ask, or keeping a rule of its own. Each would make Tower a second
  place where the person's decisions live.
- **Credentials for sessions:** a token or grant the device issues for Tower to present. Tower is already trusted to carry for the person,
  and the link already says which device speaks; a credential would add a second way to say the same.
- **Streaming steps through the front unsealed:** the front and Apple would read what the agent says to the person.
