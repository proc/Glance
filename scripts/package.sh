#!/bin/sh
# Builds Glance.app and packages it for download. Leaves in dist/:
#   Glance-<version>-macos-<arch>.zip   the app, zipped
#   Glance-<version>-macos-<arch>.dmg   a disk image to drag it out of
#   SHA256SUMS.txt                      checksums of both
set -eu
cd "$(dirname "$0")/.."

./scripts/bundle.sh

APP=dist/Glance.app
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
ARCH=$(lipo -archs "$APP/Contents/MacOS/glance" | tr ' ' '-')
NAME="Glance-$VERSION-macos-$ARCH"

rm -f dist/Glance-*.zip dist/Glance-*.dmg dist/SHA256SUMS.txt

# ditto, unlike zip, keeps everything the code signature depends on.
ditto -c -k --sequesterRsrc --keepParent "$APP" "dist/$NAME.zip"

# The disk image holds the app next to a shortcut to Applications.
stage=$(mktemp -d)
ditto "$APP" "$stage/Glance.app"
ln -s /Applications "$stage/Applications"
hdiutil create -volname Glance -srcfolder "$stage" -ov -format UDZO "dist/$NAME.dmg" >/dev/null
rm -rf "$stage"

(cd dist && shasum -a 256 "$NAME.zip" "$NAME.dmg" > SHA256SUMS.txt)

echo "Packaged dist/$NAME.zip and dist/$NAME.dmg"
