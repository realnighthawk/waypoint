# Security

Waypoint holds sign-ins and lets agents act on your devices, so please report a weakness privately: on GitHub, **Security → Report a
vulnerability**. Don't open an issue for it.

Say what someone could do, and how to see it happen. Only the latest version is fixed.

What to know when running it:

- Without a [caller-identity adapter](docs/adapters/README.md), Tower serves whoever reaches it. Turn one on before anyone else can.
- A device takes the first Tower that answers at its address as its own, and refuses any other after that.
- Whoever can read Tower's database could pose as it. Whoever has a Pilot's secret key and its database has its sign-ins.
