# ADR 0004 — A Mac is a device, through a menu bar app

- **Status:** accepted, 2026-12-23
- **Builds on:** [ADR 0003](0003-identity-and-capabilities-come-in-through-adapters.md) (adapters, flavours)

## Decision

1. **The macOS flavour is a menu bar app with Pilot inside** (`apps/macos`). `crates/pilot-native` is the core as a native app embeds it, with the
   MCP upstream adapter; the app gives it capabilities written in Swift, through UniFFI. The same crate is for iOS and Android later.
2. **Each capability is one connection** with its own tools and its own macOS permission: Calendar first, then Reminders, Shortcuts, Notes and Chrome. It is
   an ordinary connection in the Hub, under the same rules, switches and call log. Its address is `device:<name>`; every other address is an
   MCP server, so a Mac can hold those too.
3. **A capability without its permission has no tools,** and says why. macOS asks when the person presses Allow, never by itself.
4. **The app listens on no port.** Only Tower reaches Pilot, over the link. A local port would let any program on the Mac use a permission the
   person gave this app alone.
   Shortcuts has no permission of macOS's, so the app keeps one, off until allowed.
4a. **An app's own interface comes first.** Chrome is used through its scripting: its tabs, a page's text, and clicking and filling the controls a read listed, which need Chrome's own setting
   (View > Developer > Allow JavaScript from Apple Events). **Interface** is for apps without one: one
   connection that reads, presses and types through Accessibility, only in the apps the person adds to it, and never in password apps or Waypoint.
   Screenshots, and clicks by position, come only if that falls short.
5. **It brings no network of its own.** A Mac that reaches Tower links to it, and with a peer-identity adapter is bound to its node like any device.
   Anywhere else, **the person signs in** and the link carries their token (2026-12-24): a Mac is on one VPN at a time, often not Tower's.
   - It is the sign-in an MCP client makes: the browser, to the provider the address names (RFC 9728, PKCE), as the client described at
     `/device/client.json` beside it. Pilot makes it and keeps the tokens, sealed; the app only opens the browser. No provider's SDK is in the app.
   - The token must be for `/device/link`, so one an agent holds never adds a device.
   - The link is a WebSocket, which any proxy on the way passes on. Inside is the same TLS with Tower's own key, so none of them can read it.
   - A person's installs are told apart by a key each makes for itself. The same name on another Mac is refused; a renamed Mac stays the same device;
     one removed in the Hub is signed out and stays away until the person signs in there again.
   - Which address people sign in at is the build's (`WAYPOINT_HUB`). Without one, and by choice with one, a person names their own Tower.
5a. **Its window shows what Pilot knows:** the call log, the connections with their tools and switches, and the agents that have called, with what
   they are doing now. It reads Pilot's own API in-process. It sets no permissions per agent: agents have their own lists of allowed tools.
5b. **Stop ends every running call and refuses new ones** until the person resumes, also after the app or the Mac restarts. The agent hears that
   a call was stopped before it finished, since part of it may have been done; a new call is only "not available".
6. **Distributed signed with Developer ID and notarized, not in the App Store,** whose sandbox would rule out capabilities that act on other
   apps. It needs macOS 26.

## Known limits

- Two Macs would both offer `calendar`; Tower keeps the first that links. Naming connections per device lifts it.
- A service that signs in with OAuth cannot be connected on a Mac yet: Pilot has no public address there for the provider to return to.
