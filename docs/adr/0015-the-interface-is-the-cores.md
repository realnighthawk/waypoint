# ADR 0015 — The interface is the core's; a device says what hardware it has

- **Status:** accepted, 2026-12-28
- **Amends:** [ADR 0012](0012-the-interface-hears-speaks-sees-and-shows.md) (the interface hears, speaks, sees and shows), by
  [ADR 0013](0013-the-core-holds-what-is-shared.md) and [ADR 0014](0014-adapters-implement-the-core-through-an-sdk.md)

## Context

ADR 0012 gives a device's `interface` four more tools beside `screen`, `click` and `type`, each offered as far as the device's platform allows.
Today the interface is the Mac app's own: its Swift defines the tools, their arguments, what they say in the log and how they answer. Written
that way, each device would write `see`, `hear`, `speak` and `show` again, and decide for itself what each takes and allows. By ADR 0013 that
is the core's; only driving the hardware is the device's.

Devices differ in what they have, not in what the tools are: a Mac has cameras, its displays, windows, a microphone, apps' and the system's
sound and a speaker; an iPhone a front and a back camera, its microphone and speaker, and its screen only within Waypoint; a Raspberry Pi
perhaps a speaker, perhaps nothing.

## Decision

1. **The core defines the interface.** Its tools, the same on every device: `screen`, `click` and `type` (an app's controls), `see` (an image),
   `hear` (a recording, or its words), `speak` (a recording, or words said) and `show` (an image or words on the screen). The core gives
   their descriptions and argument schemas, checks every argument and limit, says each call in words for the log, and makes the answer's
   content (ADR 0012's formats).
2. **A device says what it has, as facts.** Its adapter describes its hardware, typed, and again whenever it changes (a permission granted,
   an app added):
   - what it **sees** from: cameras (each by name, front or back), its display, windows;
   - what it **hears** from: its microphone, an app's sound, the system's;
   - what it **speaks** to (a speaker) and **shows** on (its display);
   - whether it turns **speech into words** and **words into speech**, and the recording formats it makes;
   - whether it can use **apps' controls**, and the **apps** the person lets it use;
   - for each, a constraint the agent must know, as a fact: usable only while Waypoint is open.

   The core offers only what is there: a tool with nothing to use is not offered, and its arguments name only what the device has. A Pi with
   a speaker offers `speak`; a device with nothing offers no interface.
3. **The adapter drives the hardware, and decides nothing else.** One primitive for each tool: an image of a source at most so large; a
   recording of a source for so long, as a recording and or words; playing a recording or saying words; showing an image or words; reading
   an app's controls, pressing one, typing into one. What it cannot do now it says, and the core tells the agent.
4. **What only the device can hold stays the device's.** A control's id (`3.12`) stands for what the device's accessibility gave it; the core
   passes it as it is. Which apps may never be used (a password manager, Waypoint itself) is the device's to know.
5. **One trait, through the SDK.** The core's `Interface` trait is the interface; Swift adapters implement it through the bridge (ADR 0014),
   and one for Linux would be a Rust crate.

## Consequences

- Every device's interface reads and behaves the same; a new device writes only its hardware.
- The Mac's `screen`, `click` and `type` keep working as they do, defined by the core instead of its Swift.
- What a device lacks never shows up as a tool that fails; what it has only sometimes says so in the tool's description.

## Build order

ADR 0012's, with its second step first done here:

1. Media in answers (done, #64).
2. The interface in the core: the trait, the tools built from a device's hardware, the bridge; the Mac's `screen`, `click` and `type` under it.
3. The Mac's `see`, `hear`, `speak` and `show`.
4. The iPhone's.
5. Followed and in progress.
