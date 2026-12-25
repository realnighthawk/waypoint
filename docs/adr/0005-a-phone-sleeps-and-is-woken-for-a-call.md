# ADR 0005 — A phone sleeps, and is woken for a call

- **Status:** accepted, 2026-12-25
- **Builds on:** [ADR 0001](0001-tower-is-its-own-service-and-devices-sit-behind-it.md) (a device dials one link to Tower),
  [ADR 0004](0004-a-mac-is-a-device-through-a-menu-bar-app.md) (the native core, signing in)

## Context

iOS suspends an app seconds after it leaves the screen, so a phone can't hold a link. Tried on a locked iPhone (iOS 26.6): a visible notification
that runs the app's extension woke it 8 times of 8, in about 2 seconds or less. Silent notifications, and visible ones that wake the app itself,
stopped waking it after half an hour. Pilot ran in the extension with 4 MB, linked and answered in under a second.

A VPN's extension is kept running, but a phone has one VPN at a time, so ours would put out the person's own, and Apple keeps it for VPNs. The
location push extension is for sharing one's place with other people.

## Decision

1. **A device may say how to wake it** (`wake` in its hello): an address that wakes it when posted to, as a browser's push subscription has one.
   Tower knows no notification service. Without one a device is offline when its link ends, as before.
2. **Tower keeps a sleeping device's tools listed** and calls it when one is used. The device says what it offers the person, an agent no rule
   names, and each agent a rule names, with its rules applied, so a denied tool isn't shown because its device sleeps. It is kept in Tower's
   database, for when Tower restarts. Listing wakes nothing. The Hub shows the device as asleep.
3. **An agent isn't told to manage any of this.** A call to a sleeping device is a call that takes a few seconds; one that isn't answered in 20 says
   so. The hub's instructions tell agents to ask once and not to watch something by calling over and over.
4. **Whoever fronts Tower sends the notification.** The signed-in app gives its push token at `/device/wake` and gets the address: the token, sealed,
   so nothing is stored. The notification names no agent, tool or person: the phone writes that itself once it knows, so neither Apple nor the
   router learns it.
5. **Every use shows,** as a quiet notification that replaces the last. That is the price of waking reliably, and a record for the person.
6. **Off is off:** switched off, the phone links once without a wake address, and Tower lets go of its tools.

## Following something as it changes

Not this. A device that is followed stays linked for a time the person agreed to (on a phone, with a Live Activity), and one call gives updates
until it ends. To be decided with the first use, on the Mac, whose link is open already.

## Known limits

- The Hub lists a sleeping device's tools but not its connections' settings, rules or log: those are read from the device, which isn't woken for it.
- Tried with one iPhone: locked, it answered in 2 to 5 seconds on Wi-Fi, mobile data and in Low Power Mode, and through one night, asked four times two to three
  hours apart, in 2 to 9.
