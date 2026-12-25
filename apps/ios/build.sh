#!/bin/sh
# Builds the app for an iPhone, or with SDK=iphonesimulator for the simulator: Pilot as a static library, its Swift interface, the Xcode project,
# then the app itself into build/.
#   apps/ios/build.sh [xcodebuild action and settings, default: build]
# It needs an Apple developer team (notifications and the group its extension shares need one) and the address people sign in at: WAYPOINT_TEAM and
# WAYPOINT_HUB, or the files `team` and `hub` of apps/macos.
set -eu
cd "$(dirname "$0")"
root=../..
export IPHONEOS_DEPLOYMENT_TARGET=26.0
export WAYPOINT_TEAM=${WAYPOINT_TEAM:-$(cat ../macos/team)} WAYPOINT_HUB=${WAYPOINT_HUB:-$(cat ../macos/hub)}
# The app's bundle id. Apple gives each to one team, so yours needs its own.
export WAYPOINT_ID=${WAYPOINT_ID:-org.nighthawklabs.waypoint}
sdk=${SDK:-iphoneos}
case $sdk in iphoneos) target=aarch64-apple-ios to='generic/platform=iOS' ;; *) target=aarch64-apple-ios-sim to=${TO:-'generic/platform=iOS Simulator'} ;; esac
cargo build --manifest-path $root/Cargo.toml --release --locked -p pilot-native --lib --target $target
lib=$root/target/$target/release/libpilot_native.a
mkdir -p Generated/Modules "Generated/$sdk"
cp "$lib" "Generated/$sdk/"
bindgen() { env -u IPHONEOS_DEPLOYMENT_TARGET cargo run --manifest-path $root/Cargo.toml --release --locked -q -p pilot-native --bin uniffi-bindgen-swift -- "$PWD/$lib" "$@"; }
bindgen Generated --swift-sources
bindgen Generated/Modules --headers
bindgen Generated/Modules --modulemap --module-name pilot_nativeFFI --modulemap-filename module.modulemap
xcodegen --quiet
# With WAYPOINT_CARPLAY=1, also on a car's screen. A phone takes that only from a team Apple has granted it to; the simulator from anyone.
[ -z "${WAYPOINT_CARPLAY:-}" ] || /usr/libexec/PlistBuddy -c "Add :com.apple.developer.carplay-driving-task bool true" Generated/Waypoint.entitlements
xcodebuild -project Waypoint.xcodeproj -scheme Waypoint -configuration "${CONFIGURATION:-Release}" -destination "$to" -derivedDataPath build -allowProvisioningUpdates -quiet "${@:-build}"
