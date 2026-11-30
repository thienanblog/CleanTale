#!/usr/bin/env bash
# Builds a release CleanTale.app with the store entitlements (App Sandbox), signs it ad hoc and
# installs it into ~/Applications, replacing any earlier copy. Not notarized: it is for this Mac
# only. Store builds are signed with the developer identity at release time instead.
#
# Usage: scripts/install-local.sh
set -euo pipefail

if [[ "$(uname -s)" != "Darwin" ]]; then
  echo "install-local.sh only runs on macOS" >&2
  exit 1
fi

repo="$(cd "$(dirname "$0")/.." && pwd)"
cd "$repo"

pnpm install --frozen-lockfile
pnpm tauri build --bundles app --config '{"bundle":{"macOS":{"signingIdentity":"-"}}}'

app="$repo/target/release/bundle/macos/CleanTale.app"
if [[ ! -d "$app" ]]; then
  echo "Build output not found: $app" >&2
  exit 1
fi

# The installed copy must run in the sandbox like the store build.
if ! codesign -d --entitlements - --xml "$app" 2>/dev/null | grep -q "com.apple.security.app-sandbox"; then
  echo "Built app is missing the App Sandbox entitlement; refusing to install" >&2
  exit 1
fi

dest_dir="$HOME/Applications"
dest="$dest_dir/CleanTale.app"
mkdir -p "$dest_dir"

# Quit a running copy so the bundle can be replaced.
osascript -e 'tell application id "com.cleantale.desktop" to quit' >/dev/null 2>&1 || true
for _ in 1 2 3 4 5 6 7 8 9 10; do
  pgrep -f "$dest/Contents/MacOS/" >/dev/null || break
  sleep 0.5
done
if pgrep -f "$dest/Contents/MacOS/" >/dev/null; then
  echo "CleanTale is still running; quit it and run this script again" >&2
  exit 1
fi

# The old copy is our own build output, so it is replaced outright (user data lives in the
# app container, not in the bundle).
rm -rf "$dest"
ditto "$app" "$dest"

# Refresh Launch Services so Finder and the Dock pick up the new icon and version.
lsregister=/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister
[[ -x "$lsregister" ]] && "$lsregister" -f "$dest" >/dev/null 2>&1 || true

version="$(defaults read "$dest/Contents/Info.plist" CFBundleShortVersionString 2>/dev/null || echo "?")"
echo "Installed CleanTale $version at ~/Applications/CleanTale.app (sandboxed, ad hoc signed)"
