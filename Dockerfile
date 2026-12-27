# syntax=docker/dockerfile:1
# One Dockerfile for both services: `--target pilot` or `--target tower`. The build runs on the builder's own platform and
# cross-compiles with tonistiigi/xx, so an arm64 image (the Pi) builds at native speed instead of under emulation. Dependencies are
# built in their own layer (cargo-chef), so a change to Waypoint's code rebuilds only Waypoint.

ARG RUST_VERSION=1.100
ARG DEBIAN=bookworm

FROM --platform=$BUILDPLATFORM docker.io/tonistiigi/xx:1.6.1 AS xx

FROM --platform=$BUILDPLATFORM docker.io/library/rust:${RUST_VERSION}-${DEBIAN} AS chef
COPY --from=xx / /
# clang and lld link for any target; the target's own libc and gcc runtime come from xx-apt-get below.
RUN apt-get update && apt-get install -y --no-install-recommends clang lld cmake && rm -rf /var/lib/apt/lists/*
RUN cargo install cargo-chef --locked --version 0.1.78
WORKDIR /src

FROM chef AS planner
COPY . .
RUN cargo chef prepare --recipe-path recipe.json

FROM chef AS build
ARG TARGETPLATFORM
RUN xx-apt-get install -y --no-install-recommends gcc libc6-dev && xx-cargo --setup-target-triple
COPY --from=planner /src/recipe.json recipe.json
RUN xx-cargo chef cook --release --recipe-path recipe.json
COPY . .
RUN xx-cargo build --release --bin pilot --bin tower \
    && mkdir -p /out/data \
    && cp target/$(xx-cargo --print-target-triple)/release/pilot target/$(xx-cargo --print-target-triple)/release/tower /out/ \
    && xx-verify /out/pilot /out/tower

# Pilot's binary alone, for a device that runs it outside a container (a Linux device, deploy/linux, ADR 0010):
# `--target pilot-binary --output type=local,dest=<dir>`. Linked against Debian 12's glibc, so it runs on it and anything newer.
FROM scratch AS pilot-binary
COPY --from=build /out/pilot /pilot

# glibc, CA certificates (rustls reads the system store) and a non-root user; nothing else.
FROM --platform=$TARGETPLATFORM gcr.io/distroless/cc-debian12:nonroot AS runtime
LABEL org.opencontainers.image.source="https://github.com/realnighthawk/waypoint"
USER nonroot:nonroot

FROM runtime AS pilot
COPY --from=build /out/pilot /usr/local/bin/pilot
# Its own, so a volume put there is too.
COPY --from=build --chown=nonroot:nonroot /out/data /data
EXPOSE 8000
ENTRYPOINT ["/usr/local/bin/pilot"]

FROM runtime AS tower
# glibc gives each worker thread a pool of its own and keeps each pool's peak. Tower's tool lists are large and come in bursts, so the
# peaks added up past its memory limit; two pools reuse the same memory (measured: it rose without end to 256 MiB, and with two it
# levelled off near 100 MiB).
ENV MALLOC_ARENA_MAX=2
COPY --from=build /out/tower /usr/local/bin/tower
EXPOSE 8100
ENTRYPOINT ["/usr/local/bin/tower"]
