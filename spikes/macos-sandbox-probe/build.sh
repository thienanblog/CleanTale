#!/bin/sh
# Builds an ad-hoc signed, sandboxed probe app into ./build.
set -e
cd "$(dirname "$0")"
APP=build/CleanTaleProbe.app
rm -rf build && mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp Info.plist "$APP/Contents/Info.plist"
cp candidates.txt "$APP/Contents/Resources/"
swiftc -O main.swift -o "$APP/Contents/MacOS/CleanTaleProbe"
codesign --force --sign - --entitlements entitlements.plist "$APP"
codesign -d --entitlements - "$APP" | grep -c app-sandbox
