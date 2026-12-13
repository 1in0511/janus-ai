#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
APP_NAME="Janus"
APP_ID="local.janus.desktop"
APP_BUNDLE="$ROOT_DIR/dist/$APP_NAME.app"
APP_MACOS="$APP_BUNDLE/Contents/MacOS"
APP_EXECUTABLE="$APP_MACOS/$APP_NAME"
APP_RESOURCES="$APP_BUNDLE/Contents/Resources"
ICON_CACHE="$ROOT_DIR/target/app-icons"
MODE="run"
for argument in "$@"; do
  case "$argument" in
    run|--verify) MODE="$argument" ;;
    *) echo "usage: $0 [--verify]" >&2; exit 2 ;;
  esac
done

cd "$ROOT_DIR"
if [[ "$(uname -s)" == "Linux" ]]; then
  case "$MODE" in
    --verify) cargo build --locked --bin janus; exec target/debug/janus --smoke-ui ;;
    *) exec cargo run --locked --bin janus ;;
  esac
fi

# Build before stopping the running app, so a failed build leaves it open.
cargo build --locked --bins
if [[ ! -f "$ICON_CACHE/app.icns" || target/debug/janus-icons -nt "$ICON_CACHE/app.icns" || assets/icons/app.svg -nt "$ICON_CACHE/app.icns" ]]; then
  target/debug/janus-icons "$ICON_CACHE"
fi
mkdir -p "$APP_MACOS" "$APP_RESOURCES"
ICON_HASH="$(/usr/bin/shasum -a 256 "$ICON_CACHE/app.icns" | cut -c1-12)"
ICON_FILE="$APP_NAME-$ICON_HASH.icns"
APP_VERSION="$(awk -F '"' '/^version = "/ { print $2; exit }' Cargo.toml)"
cp "$ICON_CACHE/app.icns" "$APP_RESOURCES/$ICON_FILE"
cp LICENSE NOTICE "$APP_RESOURCES/"
cp -R assets/licenses "$APP_RESOURCES/"

app_pids() {
  local executable="$1" app_pid invocation
  while IFS= read -r app_pid; do
    invocation="$(/bin/ps -p "$app_pid" -o command= 2>/dev/null || true)"
    if [[ "$invocation" == "$executable" || "$invocation" == "$executable -psn_"* ]]; then
      printf '%s\n' "$app_pid"
    fi
  done < <(/usr/bin/pgrep -f "$executable" || true)
}

stop_app() {
  local app_pid
  # Leave process guards alive to clean up the terminated application's children.
  while IFS= read -r app_pid; do
    kill -TERM "$app_pid" 2>/dev/null || true
  done < <(app_pids "$1")
}

stop_app "$APP_EXECUTABLE"
cp target/debug/janus "$APP_MACOS/.janus.next"
mv "$APP_MACOS/.janus.next" "$APP_EXECUTABLE"
chmod +x "$APP_EXECUTABLE"
cat > "$APP_BUNDLE/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleExecutable</key><string>$APP_NAME</string>
  <key>CFBundleIdentifier</key><string>$APP_ID</string>
  <key>CFBundleName</key><string>$APP_NAME</string>
  <key>CFBundleDisplayName</key><string>$APP_NAME</string>
  <key>CFBundleIconFile</key><string>$ICON_FILE</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$APP_VERSION</string>
  <key>CFBundleVersion</key><string>1</string>
  <key>LSMinimumSystemVersion</key><string>12.0</string>
  <key>NSPrincipalClass</key><string>NSApplication</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>CFBundleDevelopmentRegion</key><string>en</string>
  <key>CFBundleLocalizations</key><array><string>en</string><string>zh-Hans</string><string>zh-Hant</string></array>
  <key>NSSupportsAutomaticGraphicsSwitching</key><true/>
</dict></plist>
PLIST

launch_app() {
  touch "$APP_BUNDLE"
  local lsregister="/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister"
  if [[ -x "$lsregister" ]]; then
    "$lsregister" -f "$APP_BUNDLE" >/dev/null 2>&1 || true
  fi
  /usr/bin/open -n "$APP_BUNDLE"
}

case "$MODE" in
  run) launch_app ;;
  --verify)
    launch_app
    for attempt in {1..20}; do
      if [[ -n "$(app_pids "$APP_EXECUTABLE")" ]]; then
        echo "Launched: $APP_BUNDLE"
        exit 0
      fi
      sleep 0.2
    done
    echo "App process did not start" >&2; exit 1
    ;;
esac
