#!/bin/sh
# Makes macos-pilot, the app as people install it: signed with Developer ID, notarized by Apple, in build/release/macos-pilot.dmg
# and, under the name earlier releases had, Waypoint.dmg.
# Signing uses the Apple account in Xcode (Settings > Accounts). Notarizing uses a login kept in this Mac's keychain, saved once with:
#   xcrun notarytool store-credentials waypoint
# (Not Xcode's own upload, which has the login already: in Xcode 26.6 it crashes sending the file.)
set -eu
cd "$(dirname "$0")"
team=${WAYPOINT_TEAM:-$(cat team 2>/dev/null || true)}
[ -n "$team" ] || { echo "name your Apple developer team in WAYPOINT_TEAM or in apps/macos/team" >&2; exit 1; }
out=$PWD/build/release
rm -rf "$out"; mkdir -p "$out"
./build.sh archive -archivePath "$out/Waypoint.xcarchive"

cat > "$out/export.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
  <key>method</key><string>developer-id</string>
  <key>destination</key><string>export</string>
  <key>signingStyle</key><string>automatic</string>
  <key>teamID</key><string>$team</string>
</dict></plist>
PLIST
xcodebuild -exportArchive -archivePath "$out/Waypoint.xcarchive" -exportOptionsPlist "$out/export.plist" -exportPath "$out/app" -allowProvisioningUpdates -quiet
app=$out/app/Waypoint.app

ditto -c -k --keepParent "$app" "$out/Waypoint.zip"
# Succeeds only if Apple accepted it; `xcrun notarytool log <id> --keychain-profile waypoint` says why not.
xcrun notarytool submit "$out/Waypoint.zip" --keychain-profile waypoint --wait | tee "$out/notary.log"
grep -q "status: Accepted" "$out/notary.log"
# The ticket goes in the app, so it opens on a Mac that is offline.
xcrun stapler staple "$app"
spctl --assess --type execute --verbose "$app"
# What people download: the app, and Applications to drag it to.
mkdir "$out/dmg"
ditto "$app" "$out/dmg/Waypoint.app"
ln -s /Applications "$out/dmg/Applications"
hdiutil create -volname Waypoint -srcfolder "$out/dmg" -fs HFS+ -format UDZO -quiet "$out/macos-pilot.dmg"
cp "$out/macos-pilot.dmg" "$out/Waypoint.dmg"
# To publish it: gh release create mac-<version> --title "macos-pilot <version>" "$out/macos-pilot.dmg" "$out/Waypoint.dmg". The website
# links to macos-pilot.dmg in the latest release; Waypoint.dmg keeps the links people saved working.
echo "$out/macos-pilot.dmg"
