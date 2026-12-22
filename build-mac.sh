#!/bin/sh
# Builds "dist/Title Slideshow.app" for testing on this Mac.
set -e
cd "$(dirname "$0")"
cargo build --release
app="dist/Title Slideshow.app/Contents"
mkdir -p "$app/MacOS" "$app/Resources"
cp target/release/title-slideshow "$app/MacOS/"
cp assets/icon.icns "$app/Resources/"
cat > "$app/Info.plist" <<'P'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>title-slideshow</string>
<key>CFBundleIdentifier</key><string>io.github.title-slideshow</string>
<key>CFBundleName</key><string>Title Slideshow</string>
<key>CFBundleIconFile</key><string>icon</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>1.3.0</string>
<key>NSMicrophoneUsageDescription</key><string>Listens for voice commands such as “slideshow pause”. Sound never leaves this computer.</string>
<key>NSHighResolutionCapable</key><true/>
</dict></plist>
P
codesign --force --sign - "dist/Title Slideshow.app"
echo "Built dist/Title Slideshow.app"
