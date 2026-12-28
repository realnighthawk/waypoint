# ADR 0011 — Sessions are many per device

- **Status:** accepted, 2026-12-27
- **Builds on:** [ADR 0006](0006-a-live-session-is-one-stream-with-modes.md) (a live session is one stream with modes),
  [ADR 0007](0007-the-device-decides-tower-carries.md) (the device decides; Tower carries what it accepted). This replaces the rule, kept in the
  link's contract and Tower's tools though never in an ADR, that a device runs one session at a time.

## Context

An agent uses a device live through sessions: `follow` streams a tool's changes to it, `progress` shows its steps to the person. Each is opened by
the agent, accepted by the person on the device, shown while it runs, stopped at once, and bounded in time.

A device runs one session at a time. Tower holds sessions by device, and asking for another ends the one running (`REPLACED`); Pilot has one
follow, one progress and one ask waiting, and a second ask takes the place of the first; the iPhone shows one sign. So an agent can't follow the
phone's location and report its progress there together, nor follow two things at once. A session is a tool call that lasts: tool calls run in
parallel, and so should these.

## Decision

1. **A device runs any number of sessions at once.** Each is its own: its id, its mode, its tool, its time, its end, its Stop. Starting one ends no
   other. An agent may hold several on one device, and several agents may each hold theirs.
2. **Each is accepted on its own, and asks wait their turn.** Every session still needs the person's accept, as ADR 0006 has it. Asks made while
   another waits are held in order on the device, none taking another's place; each is answered, or not, as now, within its own time.
3. **Each shows on its own.** One sign per session: a row in the Mac's menu bar, a Live Activity on an iPhone, each with its own Stop. iOS limits how
   many Live Activities an app shows at once (about five, unpublished); past that, a session runs and shows only in the app, and its ask says so.
4. **What a session is, is unchanged.** Its life follows what was accepted (ADR 0007); Stop is by its id; Tower keeps its record; steps reach a
   locked phone sealed. `follow` gives the latest change, and `progress` goes one way.
5. **Keyed by the session's id, everywhere.** Tower, Pilot and the apps hold sessions by id. Where something is one per device (the iPhone's location
   tracking, a device's link held awake), it is held for as long as any session needs it.
6. **A follow's changes are shaped as MCP Events' occurrences.** The standard for being told what changes is MCP's Events extension (SEP-3415),
   whose poll mode is what `follow` does. A follow keeps its own shape, which is the agent's and short (Events' subscriptions are a client's, and open-
   ended), but its changes read as Events' do: each has its number, which `after` is the position of, as Events' cursor is; and the answer says when
   changes came between, which it gives only the latest of (`truncated`, in Events' word). Offering Events itself, for subscriptions a person sets up in
   their agent's client, is then a later step on the same changes.

## Consequences

- An agent can follow location and report progress on the same phone, or follow several things, together.
- More asks reach the person when an agent opens several sessions: each is still theirs to answer.
- A device runs a follow for each, so a tool with no change signal of its own is read again for each follow of it; reading less, where a service
  says its own changes, is worth more now (a separate change).
- The link's frames already carry a session's id; no frame changes. The `REPLACED` end goes.

## Libraries

What is needed is a standard to keep to, not a framework: MCP's Events (for what a follow says) and Tasks (SEP-2663, for long calls) are where the
protocol has these; rmcp has Tasks, and Events is in review. A session's lifecycle, timers and cancellation are what tokio and tokio-util, already used,
are for.

## Build order

1. Tower: sessions by id; no session ends another.
2. Pilot: any number of follows and progress sessions, and asks in order.
3. The apps: a sign per session, the iPhone's location tracking held while any follow needs it; tried on the iPhone and the Mac.
4. Later, a step of its own: MCP Events, for monitoring a person sets up in their agent's client, asked for once on the device.

## Not this

- **One accept for every session an agent opens on a device:** fewer taps, but a grant broader than what the person read.
- **One sign per device listing its sessions:** clearer when there are many, but each session's own Stop and time read less plainly; per session was chosen,
  with iOS's limit accepted.
