# ADR 0014 — Adapters implement the core's interface, in process, through an SDK per language

- **Status:** accepted, 2026-12-28
- **Builds on:** [ADR 0013](0013-the-core-holds-what-is-shared.md) (the core holds what is shared), whose decision 4 this replaces;
  [ADR 0004](0004-a-mac-is-a-device-through-a-menu-bar-app.md) (Pilot inside a native app)

## Context

ADR 0013 puts every interface in the core and only a device's own work in its adapter. It leaves open how an adapter in another language
reaches that interface, and puts what the Mac and the iPhone share in "one Swift package".

The core already declares its interface once, in Rust: the `Capability` and `Observer` traits and their records in `pilot-native`. UniFFI
generates each language's bindings from them, Swift's today; it makes Kotlin, Python and Ruby too, and others make C#, Go and React Native from
the same definitions. What each app writes around the bindings to use them, though, is written in each app: an observer, starting Pilot,
signing in through the browser, a permission changed. The iPhone compiles seven of the Mac's files by path for the rest.

Other ways were weighed. An adapter as its own process, over RPC, is what an MCP server already is to `adapter-mcp`; no phone runs one, and the
person's side has no such protocol. A WebAssembly component (WASI, with WIT) sandboxes an adapter written in any language, and so cannot reach
the device's own frameworks, which are what the Mac's and the iPhone's adapters are.

## Decision

1. **Adapters are in process.** An adapter runs inside its device's Pilot, implementing the core's traits: a Rust one directly (`adapter-mcp`),
   any other through the bindings.
2. **The core's traits are the interface, defined once.** The bindings for each language are generated from them, never written by hand.
3. **An SDK per language.** The bindings, and what every adapter in that language would otherwise write around them, are its SDK, written
   once: for Swift, `sdk/swift`. What an SDK holds needs its language or its platform's frameworks; anything that needs neither is the core's.
4. **An SDK is a folder its apps compile until something else needs it.** Both Apple apps compile `sdk/swift`; it becomes a Swift package,
   with the core built for each Apple platform, once a project outside them uses it.

## Consequences

- A new platform's app writes its adapters and its screens; the core and its language's SDK give it the rest. Android's would be the Kotlin
  bindings and a Kotlin SDK beside them.
- The Mac and the iPhone share one observer, one way to start Pilot and sign in, and the same capabilities' words.
- Changing the interface changes the core, the bindings and each SDK together, as for any interface change.

## Not this

- **Adapters over RPC, in their own process:** an MCP server already is one, to `adapter-mcp`; nothing else is made for it.
- **WebAssembly components:** for adapters from others, run sandboxed; none is wanted now, and none could reach the device.
