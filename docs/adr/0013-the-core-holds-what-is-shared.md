# ADR 0013 — The core holds what is shared; an adapter holds only its device's

- **Status:** accepted, 2026-12-28
- **Builds on:** [ADR 0003](0003-identity-and-capabilities-come-in-through-adapters.md) (adapters and flavours),
  [ADR 0004](0004-a-mac-is-a-device-through-a-menu-bar-app.md) (Pilot inside a native app), [ADR 0011](0011-sessions-are-many-per-device.md)
  (a sign per session)

## Context

ADR 0003 names the parts: an **adapter** is one source of capabilities, and a **flavour** is the Pilot core with a chosen set of adapters,
packaged for a platform. It does not say where a piece of logic belongs when more than one device needs it, and the code has drifted:

- **Showing sessions is no interface of the core.** The apps read `/api/sessions` every two seconds and work out each sign themselves: the
  iPhone writes its headline, picks its symbol and remembers who asked for a session the Pilot had forgotten. The Mac would have to write the
  same again, and a Linux device has no way in at all.
- **The person-facing callbacks live in the Apple bridge.** `Observer` (the link's state, the calls in use) is `pilot-native`'s, so only the
  Apple flavour can have it.
- **The two apps repeat each other.** The same Pilot answers are decoded, and the same words are made from them, in both.

Apple's own frameworks (ActivityKit, App Intents, WidgetKit, EventKit, a notification extension, SwiftUI) are used from Swift, so an Apple
device's adapters cannot all be Rust crates.

## Decision

1. **The core holds every interface and everything shared.** `pilot` defines each trait an adapter implements and does all a device's work
   that is not its own: sessions and asks, what each is and says, who asked, when it ends, the link, rules, the record. What two flavours would
   each write is the core's.
2. **An adapter holds only its device's.** It implements a core trait with its platform's own means (EventKit, a Live Activity, AppleScript,
   an MCP server) and decides nothing the core could. Two kinds:
   - **Capabilities** (ADR 0003): what the device can do, as tools. The trait is `Adapter`.
   - **The person's side:** what the device shows the person and how they answer. The trait is the core's, and the core tells it each change as
     it happens (the link's state, the calls in use, the sessions and asks with everything a sign says); it shows them its own way, and answers
     by id through the core. An iPhone shows a Live Activity per session; a Mac a row per session and its menu bar icon; a Linux server, with no
     screen, nothing, its sessions still answered through its API.
3. **An adapter is a crate where it can be.** One written in Rust is its own crate (`adapter-mcp`), and a flavour is the crate that takes the
   core and its adapters (`pilot-server`). On Apple, adapters are Swift, implementing the core's traits through the bridge (`pilot-native`),
   which itself decides nothing.
4. *(Replaced by [ADR 0014](0014-adapters-implement-the-core-through-an-sdk.md): an SDK per language, `sdk/swift` for Apple's.)*
   **What only Apple's devices share is one Swift package.** Code the Mac and the iPhone both need, and that needs Swift or Apple's frameworks,
   is written once in a package both apps take; anything that needs neither goes down into the core.
5. **Pushed, not polled.** An adapter is told of a change when it happens; it does not read the core over and over to find out.

## Consequences

- A new device type writes only what its platform does differently; sessions, signs' words and answers come with the core.
- A Linux device gains the person's side too, even if it shows nothing.
- The apps get smaller, and the Mac and the iPhone say the same things the same way.
- The bridge's interface grows by the person's side; changing it means changing both apps, as for any interface change.

## Build order

Each step is its own change, from an audit of both apps (2026-12-28). All six are done: #58, #59, #60, #61, #62 and the wake.

1. **The person's side, pushed.** A core trait for the link, the calls in use and the sessions and asks; `pilot-native` and `pilot-server`
   take it, and the apps' two-second reading of `/api/sessions` goes. A session keeps who asked, and says its words, its connection and tool,
   when it ends and its latest step; accept and stop name one by id; a sign's address is carried by one call, retried in the core. ADR 0011
   step 3 is built on it: a sign per session on the iPhone and the Mac.
2. **A typed bridge, with the words in the core.** Calls, connections, tools, usage and signing in become `pilot-native` functions and records,
   so no Pilot JSON is decoded in Swift. The core says an agent's name (`Agent.name(of:)` today), a tool's words, a call's outcome and its
   sentence, why a rule denied it, and "on <device>" in what a capability offers; `/api/calls` says them too, for any flavour.
3. **One device id.** Made from the device's name in the core, as the apps and `pilot-server` each make it today, differently.
4. **A capability is told who calls.** `Capability::call` takes the agent, which the iPhone now guesses from the calls in use.
5. **The Apple package.** The Mac files the iPhone compiles by path, and what both apps repeat (the observer, starting Pilot, signing in through
   the browser, a permission changed, the link's words, Calendar's and Reminders' `about`, which the Mac lacks), become one Swift package.
6. **A wake served by the core.** What the iPhone's notification extension and widget decide (link for a while, serve, then say what was
   done, or that it is signed out or off) becomes core calls; the extension keeps only iOS's own.

## Not this

- **Rust for Apple's adapters:** the frameworks are Swift's; calling them from Rust through Objective-C reaches some and not others.
- **One app for Mac and iPhone:** each is its own platform's app; they share a package, not a target.
