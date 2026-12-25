# ADR 0006 — A live session is one stream with modes

- **Status:** proposed, 2026-12-25
- **Builds on:** [ADR 0004](0004-a-mac-is-a-device-through-a-menu-bar-app.md) (a Mac links by its person's sign-in),
  [ADR 0005](0005-a-phone-sleeps-and-is-woken-for-a-call.md) (a phone sleeps, and is woken for a call); this decides the "following
  something as it changes" it left open.

## Context

An ordinary tool call gives one answer. Some work has no single answer: where the phone is over the next half hour, a build that is still running, a
call the agent is having. Today an agent can only ask again and again, and every call wakes the device and shows the person that it did; the hub's
instructions tell agents not to do that. ADR 0005 says a followed device stays linked for a time the person agreed to, and one call gives updates
until it ends. That was left to be decided with its first use, on the Mac.

Three things need that: **follow** (a device streams what is changing to the agent), **live progress** (an agent reports what it is doing, as it does
it) and **voice or video** (the agent hears or speaks through the device). They differ in what flows and which way, not in what they ask of the person:
a limited time, a visible sign that it is on, and a way to stop it.

## Decision

1. **One kind of session, with modes.** A live session is opened by an agent for one person, on one of their devices, for a bounded time. Its modes
   are **follow**, **progress**, **audio** and **video**; an agent asks for the ones it needs, and each is shown to the person in words. Follow
   carries the device's changes (location, a page, a log, a value); progress carries the agent's steps to the person; audio and video carry media
   both ways.
2. **The person opens it, and can close it.** A session does not start until the person accepts it on the device where it is to run, and they see
   who asks, what for and for how long. A locked phone may ask them to unlock first. While it is open it stays visible: in the menu bar on a Mac, in
   a Live Activity and the Dynamic Island on an iPhone. Stop ends it at once, on the device and for the agent; nothing extends a session without
   asking again. There is no standing "always allow" at first.
3. **A session is logged like a call.** The device records who asked, the modes, when it began and ended, and how it ended; Tower records the
   same for the person's view. What passes through a session is not stored by us, as with any other call.
4. **Tower opens it; media does not go through Tower.** Tower checks who asks, that the device allows the capability and that the person accepted,
   and records the session. The ends are introduced to each other and get short-lived credentials; the data or media then takes the shortest path,
   directly between them or through a WebRTC relay. We run LiveKit as the first relay (open source, beside Tower); the contract is WebRTC, so
   another relay fits. A service that fronts Tower that isn't ours need not provide media.
5. **Data-only modes need no WebRTC.** Follow and progress on a Mac ride the link the device already has; a phone already has a waking link and
   pushes. WebRTC is for when audio or video is in the session, and it can carry its data then too. This keeps the first build small and works on a
   self-hosted Waypoint with no relay at all.
6. **A phone is awake only as far as iOS allows.** A Live Activity is a sign, not a connection: it does not keep an app's socket open. While locked,
   a phone with an audio or video session runs under CallKit, like any call; a follow-only session gets its changes by the wake-and-push path of ADR
   0005, or by the system's background location service when location is what is followed. Each has to be tried on the phone before it is promised.
   An approved session wakes the phone by itself; the person is not asked again for each update.
7. **Voice and video are another mode, not another product.** Microphone and camera are separate permissions, asked for the first time a session
   needs them and shown while in use. An agent cannot open either without a session the person accepted.
8. **The Phone app is out of reach; a call through our app is not.** iOS gives no app the audio of a cellular call, so an agent can neither join
   one nor speak in it. An agent can have a conversation only in a call our own app places through CallKit, with the agent's voice on the other
   side over a media bridge. Calling a real number that way needs a telephony provider, and the other person must be told they are speaking to an
   AI where the law requires it. That is a separate piece of work; the mode here is what makes it possible.

## How an agent receives a session

How updates reach an agent depends on what its MCP client can take. A client that handles streamed results or tasks can be fed as they come.
For the rest, the session offers the next update (waiting for it, up to a limit) inside the same approved session; that is one wait, not polling the
device. The shape is settled with the first agent tried (Claude Code on the Mac) before the tool is named.

## First steps

1. **Follow on the Mac**, for something the Mac already offers (a running command's output or a watched page), over its existing link, with the menu
   bar sign and Stop. No relay, no phone.
2. **Progress**, for an agent that is doing something long, shown on the device the session is on.
3. **Follow on the iPhone**, behind an approval, a Live Activity and the phone's wake path, tried locked on a real phone.
4. **Voice and video**, as modes on the same session, with WebRTC and CallKit, starting with the person talking to their agent on the phone.
   Calling someone else comes after that.

## Not this

- **Asking in other ways** (a switch, a glance, signing) was considered as "requests in any medium". Since agents are the ones asking, it is dropped.
- **Waiting for other platforms or apps:** photos on the iPhone, Chrome's file uploads and picture-only pages, CarPlay's approval, the App Store,
  more built-in Mac apps, Android, Linux desktop and Windows stay where they are for now. They do not block any of the above.
