# ADR 0010 — A Linux device is the Pilot binary, in flavours

- **Status:** accepted, 2026-12-27
- **Supersedes:** [ADR 0002](0002-a-raspberry-pi-pilot-from-one-flashed-image.md) (a Raspberry Pi Pilot from one flashed image)
- **Builds on:** [ADR 0009](0009-a-device-joins-from-the-hub.md) (a device joins from the Hub), [ADR 0008](0008-a-tool-is-named-by-its-device.md)

## Context

ADR 0002 made a Raspberry Pi a device by flashing one image: a pinned OS, Pilot, and a tailnet join with a key baked in. CI stopped building
the image on 2026-12-23; `deploy/pi` builds it by hand. An image is one board's, ties joining to one network provider, and makes Waypoint
keep an operating system.

What a Pi runs is `pilot-server`, the same Pilot `home` runs in the cluster. Any small Linux machine can run it as well: a Pi, a NUC, a NAS,
a VPS, an old laptop.

## Decision

1. **A Linux device is `pilot-server` and its setup.** Each release gives the binary for Linux on arm64 and x86_64, a systemd unit, a settings
   file to fill in, and the steps to install it. Nothing of the operating system is Waypoint's.
2. **It joins from the Hub** (ADR 0009): started without a sign-in, it waits and shows its code; the person adds it in the Hub. No key, and no
   network of Tower's, is needed to join.
3. **Its name is the machine's** (ADR 0008): the hostname, made a device id as the Mac's name is, unless its settings name it.
4. **Flavours are packaging, not forks.** A flavour is how the same binary is put on one kind of machine: a container image, a NAS package, a
   Pi's own steps. Each is added when there is a machine to try it on, and says what it was tried on. The Pilot is the same in each.
5. **The image goes.** `deploy/pi` and the image's instructions are removed; the Pi is the first machine the Linux steps are tried on.
6. **In the cluster, as now.** `home` is the container flavour, deployed by the tenant's chart, and links as it does today.

## Consequences

- Any Linux machine the person has can be a device, with one set of steps.
- Waypoint ships and tests one Linux Pilot per architecture, not an operating system per board.
- A device made from the image keeps working; it is set up anew from the Linux steps when next touched.
- Joining from the Hub (ADR 0009) comes first: until it is built, a Linux device has no way to sign in.

## Build order

1. The release builds `pilot-server` for Linux arm64 and x86_64, with the unit, the settings file and the steps.
2. The steps, tried on a Raspberry Pi, joining from the Hub.
3. `deploy/pi` removed.
4. Flavours, one at a time: the container image first, as `home` already runs one.

## Not this

- **Keeping an image per board:** each one is an operating system to keep current, for one board.
- **An install script that fetches and runs as root:** the steps are few; a person can read what they run.
