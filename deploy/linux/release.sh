#!/bin/sh
# Makes linux-pilot, Pilot for Linux, as people install it: the binary for x86_64, arm64 and armv7 (a 32-bit Raspberry Pi OS), each packed with its service unit, settings and steps, in
# target/linux-release, with their checksums. Built with the repository's Dockerfile (its pilot-binary stage, which cross-compiles), by
# docker or podman (CONTAINER=podman). Each binary is looked into: one of the other kind would pack without a word, and not start.
#   deploy/linux/release.sh <version>
set -eu
version=${1:?"usage: deploy/linux/release.sh <version>, as 1.0"}
engine=${CONTAINER:-docker}
cd "$(dirname "$0")/../.."
out=$PWD/target/linux-release
rm -rf "$out"
mkdir -p "$out"
# platform, the name people know it by, and its ELF machine (the byte at offset 18).
for triple in amd64:x86_64:3e arm64:arm64:b7 arm/v7:armv7:28; do
    platform=${triple%%:*} rest=${triple#*:}
    arch=${rest%%:*} machine=${rest#*:}
    name=linux-pilot-$version-$arch
    image=localhost/waypoint-pilot-binary-$arch
    "$engine" build --platform "linux/$platform" --target pilot-binary -t "$image" .
    mkdir "$out/$name"
    container=$("$engine" create --platform "linux/$platform" "$image" /pilot)
    "$engine" cp "$container:/pilot" "$out/$name/pilot"
    "$engine" rm "$container" >/dev/null
    found=$(od -An -t x1 -j 18 -N 1 "$out/$name/pilot" | tr -d ' ')
    [ "$found" = "$machine" ] || { echo "$name: the binary is not $arch's (ELF machine $found)" >&2; exit 1; }
    chmod 755 "$out/$name/pilot"
    cp deploy/linux/waypoint-pilot.service deploy/linux/pilot.env deploy/linux/README.md "$out/$name/"
    tar -C "$out" -czf "$out/$name.tar.gz" "$name"
done
(cd "$out" && sha256sum ./*.tar.gz 2>/dev/null || shasum -a 256 ./*.tar.gz) | sed 's|\./||' > "$out/SHA256SUMS"
cat "$out/SHA256SUMS"
