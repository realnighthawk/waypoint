#!/bin/sh
# Builds the app: Pilot as a static library, its Swift interface, the Xcode project, then the app itself into build/.
#   apps/macos/build.sh [xcodebuild action and settings, default: build]      e.g. build.sh test
set -eu
cd "$(dirname "$0")"
root=../..
export MACOSX_DEPLOYMENT_TARGET=26.0
# Your Apple developer team, from the environment or the file `team`. Without one the app is signed to run on this Mac only.
export WAYPOINT_TEAM=${WAYPOINT_TEAM:-$(cat team 2>/dev/null || true)}
# Where this build's people sign in: the public address in front of their Towers, from the environment or the file `hub`. Without one, everyone
# names a Tower of their own in Settings.
export WAYPOINT_HUB=${WAYPOINT_HUB:-$(cat hub 2>/dev/null || true)}
[ -n "$WAYPOINT_TEAM" ] || signing="CODE_SIGN_STYLE=Manual CODE_SIGN_IDENTITY=-"
cargo build --manifest-path $root/Cargo.toml --release --locked -p pilot-native --lib
lib=$root/target/release/libpilot_native.a
mkdir -p Generated/Modules
cp $lib Generated/
bindgen() { cargo run --manifest-path $root/Cargo.toml --release --locked -q -p pilot-native --bin uniffi-bindgen-swift -- "$PWD/$lib" "$@"; }
bindgen Generated --swift-sources
bindgen Generated/Modules --headers
bindgen Generated/Modules --modulemap --module-name pilot_nativeFFI --modulemap-filename module.modulemap
xcodegen --quiet
# A build to try beside the one in use: WAYPOINT_VARIANT=test is org.nighthawklabs.waypoint.test, another device with its own folder.
[ -n "${WAYPOINT_VARIANT:-}" ] && variant="PRODUCT_BUNDLE_IDENTIFIER=org.nighthawklabs.waypoint.$WAYPOINT_VARIANT"
xcodebuild -project Waypoint.xcodeproj -scheme Waypoint -configuration Release -derivedDataPath build${WAYPOINT_VARIANT:+-$WAYPOINT_VARIANT} -quiet ${signing:-} ${variant:-} "${@:-build}"
