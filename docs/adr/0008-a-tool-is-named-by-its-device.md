# ADR 0008 — A tool is named by its device

- **Status:** accepted, 2026-12-27; amended 2026-12-29: names are published with underscores (decision 7)
- **Supersedes:** the tool names of [ADR 0001](0001-tower-is-its-own-service-and-devices-sit-behind-it.md) ("tool names stay
  `<connection>__<tool>`") and [ADR 0003](0003-identity-and-capabilities-come-in-through-adapters.md) decision 7, for the names agents see
  through Tower. A device's own names, its rules and its records are unchanged.

## Context

Agents see each tool as `<connection>__<tool>`, and Tower sends a call to the device that declared that connection. Nothing makes a
connection's name unique across the person's devices: each device names its own connections, and declares all of them, open or not. When
two linked devices declare the same name, Tower picks one by chance, in an order that changes as devices link and unlink. A device that has
the name but not the service then wins now and then, and the other device's tools leave the list with it.

Seen on 2026-12-27: about 330 tools of one device left an agent's list and came back, again and again, while that device stayed linked and
served them throughout.

A tool belongs to a device: the device serves it, and its person decides there what may use it (ADR 0003, ADR 0007 decision 1). The name an
agent sees should say which device, and Tower should need nothing else to route it.

## Decision

1. **Agents see `<device>__<tool>`.** `<device>` is the device's id, which never holds the separator (`[a-z0-9-]`); `<tool>` is the name
   the device gives the tool (3). `iphone__current_location`, `home__daily`.
2. **Tower routes by the device alone.** It splits a name at its first `__`, and sends the rest to that device over its link, as the device
   named it. It keeps no map from connections to devices for calls: two devices with a connection of the same name are two devices with
   their own tools, and neither shadows the other.
3. **The device names its tools, uniquely.** A tool keeps the name its service gave it. Where two of the device's connections give the same
   name, each of those is `<connection>__<tool>` instead, so neither is lost or hidden. The device takes back the names it gave. A name may
   change when the device adds a connection whose tool takes the same name; that is the device's to show its person.
4. **What a device offers says no more about where.** The "On `<device>`." Tower adds to each description goes: the name says it. The
   description is the service's own.
5. **Names stay within what agents take.** Several model APIs take tool names of at most 64 characters. Tower lists every tool, and logs
   one whose name is longer, so the person can give that device a shorter id; no tool is cut or dropped.
6. **One change, once.** Tower lists only the new names from the release that makes it. What an agent kept of the old ones (its
   permissions, a skill, code that imports a tool) is named anew; Tower's instructions and skill say the new shape.

7. **Names are published with underscores** (2026-12-29). Every agent's client takes `_` in a tool's name; some take no `-`. So in the
   names agents see, each `-` is an `_`: the device's part (`abisheks_macbook_pro__hear` for `abisheks-macbook-pro`), a connection's
   where a name holds it (`home_server__status`), and the tool's (`get_weather` for an MCP server's `get-weather`). Device and connection
   names keep their hyphens everywhere else, and hold no underscore of their own, so a published name is one device's or one
   connection's; Tower and the device take a tool back by its published name alone. `progress` names its device the same way.

## What does not change

| What | Why not |
|---|---|
| A device's own MCP endpoint, rules, call log and records | They are the device's: it names its tools by connection there, as before. |
| How a device routes a call to a connection | The device resolves the names it gave (3). |
| Follow and progress | `follow` takes the tool's name as agents see it; the device it is on is in the name. |
| Identity, authorization | Nothing is added: the link still says which device speaks (ADR 0003, ADR 0007). |

## Consequences

- The tool list stops changing when one device has a connection of the same name as another's.
- Every tool name an agent sees changes once; agents and skills that kept names must take the new ones.
- Tower no longer needs a device's connections to route a call; it still keeps declarations for app APIs and services it reaches by name.
- Names are shorter for most tools, and a connection is no longer in the name unless two of a device's connections share a tool name.

## Build order

1. The device names its tools uniquely, and resolves those names when called (Pilot).
2. Tower lists `<device>__<tool>` and routes by the device; `follow` takes the new name; descriptions lose "On `<device>`."; the
   instructions and skill say the new shape.
3. The apps: anything that reads a tool's name as `<connection>__<tool>` from Tower reads it as the device gave it.

## Not this

- **`<device>__<connection>__<tool>`:** always unique without a rule, but longer, and it keeps naming the bridge rather than what the tool is.
- **Refusing a second device with the same connection name:** it keeps Tower in the business of connections, and leaves a device unlinked
  for a name that does it no harm once tools are named by device.
