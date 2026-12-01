#!/usr/bin/env bash
#
# make-app.sh — assemble a minimal .app bundle for the macOS frontend and
# ad-hoc sign it, so UNUserNotificationCenter (and the Dock icon) work.
#
# Usage (from frontends/macos/):
#   ./Scripts/make-app.sh                 # debug build
#   ./Scripts/make-app.sh release         # release build
#   EZSN_LIB_DIR=../../target/aarch64-apple-darwin/release ./Scripts/make-app.sh release
#
# EZSN_LIB_DIR must contain libezstickynotes.a (see BRIDGE.md for building it).
set -euo pipefail

CONFIG="${1:-debug}"
LIB_DIR="${EZSN_LIB_DIR:-../../target/release}"
APP_NAME="EZstickynotes"
BUNDLE_ID="app.ezstickynotes.mac"
APP="build/${APP_NAME}.app"
VERSION="0.1.0"

cd "$(dirname "$0")/.."

if [[ ! -f "${LIB_DIR}/libezstickynotes.a" ]]; then
  echo "error: ${LIB_DIR}/libezstickynotes.a not found." >&2
  echo "Build it first, e.g.:" >&2
  echo "  cargo build --release -p ezstickynotes-ffi --target aarch64-apple-darwin" >&2
  echo "then re-run with EZSN_LIB_DIR=../../target/aarch64-apple-darwin/release" >&2
  exit 1
fi

echo "==> swift build (-c ${CONFIG}, LIBRARY_PATH=${LIB_DIR})"
LIBRARY_PATH="${LIB_DIR}" swift build -c "${CONFIG}"

BIN=".build/${CONFIG}/EZstickynotes"
if [[ ! -f "${BIN}" ]]; then
  # Xcode-derivedtoolchains may use a different path layout; fall back.
  BIN="$(find .build -type f -name EZstickynotes -perm +111 | head -1)"
fi

echo "==> assembling ${APP}"
rm -rf "${APP}"
mkdir -p "${APP}/Contents/MacOS" "${APP}/Contents/Resources"

cat > "${APP}/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key>                 <string>EZstickynotes</string>
    <key>CFBundleDisplayName</key>          <string>EZstickynotes</string>
    <key>CFBundleIdentifier</key>           <string>${BUNDLE_ID}</string>
    <key>CFBundleExecutable</key>           <string>${APP_NAME}</string>
    <key>CFBundlePackageType</key>          <string>APPL</string>
    <key>CFBundleShortVersionString</key>   <string>${VERSION}</string>
    <key>CFBundleVersion</key>              <string>${VERSION}</string>
    <key>LSMinimumSystemVersion</key>       <string>14.0</string>
    <key>NSPrincipalClass</key>             <string>NSApplication</string>
    <key>NSHighResolutionCapable</key>      <true/>
    <key>LSApplicationCategoryType</key>    <string>public.app-category.productivity</string>
</dict>
</plist>
PLIST

cp "${BIN}" "${APP}/Contents/MacOS/${APP_NAME}"

echo "==> ad-hoc codesign (dev builds only)"
codesign --force --deep --sign - "${APP}"

echo
echo "Done: ${APP}"
echo "Run:  open ${APP}    (first launch: allow Notifications when asked)"
echo "For distribution signing/notarization see BRIDGE.md."
