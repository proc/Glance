#!/bin/sh
# Builds dist/Glance.app, a self-contained macOS application bundle.
set -eu
cd "$(dirname "$0")/.."

APP=dist/Glance.app
ICON=assets/Glance.icns
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)

cargo build --release

# The icon is rendered once and kept in assets/; delete it to regenerate.
if [ ! -f "$ICON" ]; then
    work=$(mktemp -d)
    swift scripts/make-icon.swift "$work/icon.png"
    mkdir "$work/Glance.iconset"
    for s in 16 32 128 256 512; do
        sips -z "$s" "$s" "$work/icon.png" --out "$work/Glance.iconset/icon_${s}x${s}.png" >/dev/null
        d=$((s * 2))
        sips -z "$d" "$d" "$work/icon.png" --out "$work/Glance.iconset/icon_${s}x${s}@2x.png" >/dev/null
    done
    iconutil -c icns "$work/Glance.iconset" -o "$ICON"
    rm -r "$work"
fi

rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp target/release/glance "$APP/Contents/MacOS/glance"
cp "$ICON" "$APP/Contents/Resources/Glance.icns"

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key>
    <string>Glance</string>
    <key>CFBundleDisplayName</key>
    <string>Glance</string>
    <key>CFBundleIdentifier</key>
    <string>local.glance</string>
    <key>CFBundleExecutable</key>
    <string>glance</string>
    <key>CFBundleIconFile</key>
    <string>Glance</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleInfoDictionaryVersion</key>
    <string>6.0</string>
    <key>CFBundleShortVersionString</key>
    <string>$VERSION</string>
    <key>CFBundleVersion</key>
    <string>$VERSION</string>
    <key>LSMinimumSystemVersion</key>
    <string>11.0</string>
    <key>LSApplicationCategoryType</key>
    <string>public.app-category.photography</string>
    <key>NSHighResolutionCapable</key>
    <true/>
    <key>CFBundleDocumentTypes</key>
    <array>
        <dict>
            <key>CFBundleTypeName</key>
            <string>Image</string>
            <key>CFBundleTypeRole</key>
            <string>Viewer</string>
            <key>LSHandlerRank</key>
            <string>Alternate</string>
            <key>LSItemContentTypes</key>
            <array>
                <string>public.image</string>
            </array>
        </dict>
        <dict>
            <key>CFBundleTypeName</key>
            <string>Comic Book Archive</string>
            <key>CFBundleTypeRole</key>
            <string>Viewer</string>
            <key>LSHandlerRank</key>
            <string>Alternate</string>
            <key>LSItemContentTypes</key>
            <array>
                <string>local.glance.cbz</string>
                <string>local.glance.cbr</string>
            </array>
        </dict>
        <dict>
            <!-- Other apps may have named these types first; claim the
                 extensions too so Glance is offered either way. -->
            <key>CFBundleTypeName</key>
            <string>Comic Book Archive</string>
            <key>CFBundleTypeRole</key>
            <string>Viewer</string>
            <key>LSHandlerRank</key>
            <string>Alternate</string>
            <key>CFBundleTypeExtensions</key>
            <array>
                <string>cbz</string>
                <string>cbr</string>
            </array>
        </dict>
        <dict>
            <key>CFBundleTypeName</key>
            <string>Image</string>
            <key>CFBundleTypeRole</key>
            <string>Viewer</string>
            <key>LSHandlerRank</key>
            <string>Alternate</string>
            <key>CFBundleTypeExtensions</key>
            <array>
                <string>qoi</string>
                <string>ff</string>
                <string>dds</string>
                <string>tga</string>
                <string>hdr</string>
                <string>exr</string>
                <string>pnm</string>
                <string>pbm</string>
                <string>pgm</string>
                <string>ppm</string>
            </array>
        </dict>
        <dict>
            <key>CFBundleTypeName</key>
            <string>Folder</string>
            <key>CFBundleTypeRole</key>
            <string>Viewer</string>
            <key>LSHandlerRank</key>
            <string>None</string>
            <key>LSItemContentTypes</key>
            <array>
                <string>public.folder</string>
            </array>
        </dict>
    </array>
    <key>UTExportedTypeDeclarations</key>
    <array>
        <dict>
            <key>UTTypeIdentifier</key>
            <string>local.glance.cbz</string>
            <key>UTTypeDescription</key>
            <string>Comic Book Archive (Zip)</string>
            <key>UTTypeConformsTo</key>
            <array>
                <string>public.data</string>
                <string>public.archive</string>
            </array>
            <key>UTTypeTagSpecification</key>
            <dict>
                <key>public.filename-extension</key>
                <array>
                    <string>cbz</string>
                </array>
            </dict>
        </dict>
        <dict>
            <key>UTTypeIdentifier</key>
            <string>local.glance.cbr</string>
            <key>UTTypeDescription</key>
            <string>Comic Book Archive (RAR)</string>
            <key>UTTypeConformsTo</key>
            <array>
                <string>public.data</string>
                <string>public.archive</string>
            </array>
            <key>UTTypeTagSpecification</key>
            <dict>
                <key>public.filename-extension</key>
                <array>
                    <string>cbr</string>
                </array>
            </dict>
        </dict>
    </array>
    <key>NSPrincipalClass</key>
    <string>NSApplication</string>
</dict>
</plist>
PLIST

# Ad-hoc signature: enough to run on this Mac, not for distribution.
codesign --force --sign - "$APP"

echo "Built $APP ($VERSION)"
