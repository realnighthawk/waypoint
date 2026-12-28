# ADR 0012 — The interface hears, speaks, sees and shows

- **Status:** accepted, 2026-12-27; amended by [ADR 0015](0015-the-interface-is-the-cores.md): the interface is the core's, and a device
says what hardware it has
- **Builds on:** [ADR 0003](0003-identity-and-capabilities-come-in-through-adapters.md) (capabilities come in through adapters),
  [ADR 0006](0006-a-live-session-is-one-stream-with-modes.md) (follow and progress), [ADR 0011](0011-sessions-are-many-per-device.md) (many
  sessions per device). Apps' own features, a camera app's included, are a later ADR's.

## Context

An agent reads and writes through a person's devices: their calendar, messages, a page in their browser. Through `interface`, a device's capability
for its own hardware, it reads what a window shows and clicks and types in it. It cannot hear, speak, see or show. An agent that places a call
through the device's tools has no ears or voice in it; one asked to look at something has no eyes.

A device's hardware is the interface: its microphone and speaker, its camera, its screen. What an app does with them is the app's, a later ADR. Each
platform allows some of the hardware to an app, not all: what is not allowed is not offered.

A capability answers with text today (`Capability::call` gives a string), and so do a follow's changes and a progress step.

## Decision

1. **The interface hears, speaks, sees and shows.** Beside `screen`, `click` and `type`, a device's `interface` offers four tools, each naming its
   source or sink:

   | Tool | Does | Sources and sinks |
   |---|---|---|
   | `see` | An image of it, now | the camera; the screen, or a window, as pixels |
   | `hear` | A recording of it | the microphone; on a Mac, also what an app or the system plays |
   | `speak` | Plays a recording, or says words | the speaker |
   | `show` | Puts an image or words on the screen | the display |

2. **A device offers only what its platform allows it.** The tools and their sources are the device's own, as any capability's are, so an agent sees
   what is there and no more:

   | | Mac | iPhone |
   |---|---|---|
   | `see` | camera, screen, a window | camera, with Waypoint on the screen (iOS gives no app the camera in the background, nor other apps' screens) |
   | `hear` | microphone, an app's or the system's sound | microphone: begun with Waypoint on the screen, then also locked (an app recording goes on in the background, but may not begin there); never a cellular call (iOS gives no app its sound) |
   | `speak` | speaker | speaker, also locked; never into a cellular call |
   | `show` | a window | in Waypoint |

   Speaking into another app's call on a Mac needs a microphone that app can choose: later, if wanted.
3. **Words, too.** `hear` gives the recording, what was said in words, or both; `speak` plays a recording, or says words. The words are the device's
   own: its speech-to-text and its voice, as the OS has them (on-device on macOS 26 and iOS 26). Waypoint processes no sound and no image itself; an
   agent whose model takes audio uses recordings, and any other uses words.
4. **Answers are content, not only text.** A capability's answer is a list of MCP content blocks (text, image, audio), and so are a tool's result, a
   follow's change and a progress step. A capability that answers with text answers with one text block, as now.
5. **Formats every model takes.** Images are JPEG. Recordings are WAV unless the agent asks for M4A (AAC), a tenth the size, which OpenAI's Responses
   API and Gemini take and not every endpoint does.
6. **Live is follow and progress, with these.** Followed, `see` gives a new image when the view changes, and `hear` gives a recording, or its words,
   for each thing said, cut where the speaker pauses. A progress session's steps may be recordings to play, words to say or images to show, in order.
   An agent in a conversation follows `hear` and reports with `speak`, two sessions at once (ADR 0011). It goes a phrase at a time: bytes streamed as
   they happen are not this.
7. **What is large does not wait in line.** A follow's change is said on the link's control stream as a short notice; when the agent reads it, Tower
   fetches its content from the device on a stream of its own, as for a tool call, so a change given only as the latest is never sent at all. A
   progress step that carries media goes to the device as a request of its own, still in order. The control stream carries only what is small.
8. **The person's say is as for any capability, and the OS's.** The interface is switched on, allowed and ruled per tool as any capability is; the
   microphone, camera and screen recording are each the OS's permission as well, asked the first time, and shown as the OS shows them in use. A follow
   or progress is a session the person accepts (ADR 0006). Nothing a call or session carries is kept by Tower or the front.
9. **Never by push.** A locked phone's steps reach it sealed in a push (ADR 0007), of at most 4 KB: words go, media does not. A session that hears or
   speaks keeps the phone's app running, and so linked.

## Consequences

- An agent can look through the camera or at the screen, listen to the room or to an app, and speak, on the Mac and the iPhone, with any model.
- Every capability's answer, follow change and progress step can carry an image or a recording; text ones are unchanged.
- The link gains a fetch of a change's content and a request per media step; the control stream stays small.
- On an iPhone, seeing needs Waypoint on the screen; hearing and speaking go on locked.

## Build order

1. Content blocks: in the capability interface, Pilot's answers, Tower's results, follow changes and progress steps; a change's content fetched on
   its own stream, a media step sent as its own request.
2. The Mac's interface: `see`, `hear`, `speak`, `show`.
3. The iPhone's.
4. Followed and in progress: an image when the view changes, a recording or its words per phrase, steps played and shown in order; tried on both.

## Not this

- **Streaming bytes as they happen:** for realtime throughput, set aside for now; a phrase at a time is what agents can use today.
- **Speech or vision of Waypoint's own:** the device's own words and voice, or the agent's model, do that.
- **A cellular call's sound:** no app has it on an iPhone; a call an app of ours places, with a calling provider, would be its own decision.
