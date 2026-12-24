# Contributing

Open an issue before a large change, so we can agree on it first. Small fixes can go straight to a pull request.

Before sending one:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked        # needs Docker, for Tower's Postgres
apps/macos/build.sh test               # for the Mac app: Xcode 26 and xcodegen
```

- The decisions behind the design are in [docs/adr](docs/adr). A change that goes against one changes it too.
- Waypoint is tied to no provider and knows no particular agent. What is specific to one goes in an [adapter](docs/adapters/README.md).
- What you contribute is under the [Apache License 2.0](LICENSE), like the rest.
