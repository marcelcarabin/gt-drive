#!/bin/sh
# Builds GTI Drive and installs it as ~/Applications/GTI Drive.app
set -e
cd "$(dirname "$0")"
[ -f assets/map.bin ] || python3 tools/osm2map.py
[ -f assets/icon.icns ] || python3 tools/make_icon.py
cargo build --release
APP="$HOME/Applications/GTI Drive.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp target/release/gti-drive "$APP/Contents/MacOS/GTI Drive"
cp assets/map.bin "$APP/Contents/Resources/map.bin"
cp assets/icon.icns "$APP/Contents/Resources/icon.icns"
cp assets/OFL.txt "$APP/Contents/Resources/Fonts-OFL.txt"
echo "Map data © OpenStreetMap contributors, available under the Open Database License (ODbL)." > "$APP/Contents/Resources/MAP-LICENSE.txt"
cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>GTI Drive</string>
    <key>CFBundleDisplayName</key><string>GTI Drive</string>
    <key>CFBundleIdentifier</key><string>com.marcel.gti-drive</string>
    <key>CFBundleExecutable</key><string>GTI Drive</string>
    <key>CFBundleIconFile</key><string>icon</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>0.1.0</string>
    <key>CFBundleVersion</key><string>1</string>
    <key>LSMinimumSystemVersion</key><string>13.0</string>
    <key>LSApplicationCategoryType</key><string>public.app-category.racing-games</string>
    <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PLIST
codesign --force --sign - "$APP"
echo "Installed $APP"
