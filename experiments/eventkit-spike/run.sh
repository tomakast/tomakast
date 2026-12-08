#!/usr/bin/env bash
# Builds the spike, wraps it in Spike.app, signs it with the first Developer ID (or ad hoc with
# SIGN=adhoc), and starts it. `--no-open` builds and signs without starting. Other arguments go
# to the spike (`open` opens the first event). The result is in spike.log.
set -euo pipefail
cd "$(dirname "$0")"
open_app=yes
args=()
for a in "$@"; do
    if [ "$a" = --no-open ]; then open_app=''; else args+=("$a"); fi
done
cargo build --release
app="$PWD/Spike.app"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS"
install -m755 target/release/eventkit-spike "$app/Contents/MacOS/eventkit-spike"
desc='tomakast shows your upcoming events and lets you join meetings.'
printf '%s\n' '<?xml version="1.0" encoding="UTF-8"?>' \
    '<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">' \
    '<plist version="1.0">' '<dict>' \
    '<key>CFBundleExecutable</key><string>eventkit-spike</string>' \
    '<key>CFBundleIdentifier</key><string>app.tomakast.spike</string>' \
    '<key>CFBundleName</key><string>tomakast</string>' \
    '<key>CFBundlePackageType</key><string>APPL</string>' \
    '<key>CFBundleShortVersionString</key><string>0.0.0</string>' \
    '<key>CFBundleVersion</key><string>0.0.0</string>' \
    "<key>NSCalendarsFullAccessUsageDescription</key><string>$desc</string>" \
    "<key>NSCalendarsUsageDescription</key><string>$desc</string>" \
    '</dict>' '</plist>' > "$app/Contents/Info.plist"
id=''
if [ "${SIGN:-}" != adhoc ]; then
    id="$(security find-identity -v -p codesigning | sed -n 's/.*"\(Developer ID Application: [^"]*\)".*/\1/p' | head -1)"
fi
if [ -z "$id" ]; then id=-; echo "signing ad hoc"; fi
codesign --force --sign "$id" --identifier app.tomakast.spike "$app"
if [ -n "$open_app" ]; then
    open -n "$app" ${args[@]+--args "${args[@]}"}
    echo "started; see $PWD/spike.log"
fi
