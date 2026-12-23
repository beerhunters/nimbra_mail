#!/usr/bin/env bash
# Builds target/bundle/Nimbra.app: the release binary plus the Icon Composer icon, the
# alternate icons and the Dock tile plug-in.
# Needs Xcode 26 or newer for `actool` support of .icon files.
set -euo pipefail
cd "$(dirname "$0")/.."

# NIMBRA_MAC_TARGET (x86_64-apple-darwin) builds for that kind of Mac instead of this one,
# into target/bundle-<target>: the Intel Macs' build.
TARGET="${NIMBRA_MAC_TARGET:-}"
PROFILE="${NIMBRA_CARGO_PROFILE:-release}"
if [ -n "$TARGET" ]; then
  APP="target/bundle-$TARGET/Nimbra.app"
  BIN="target/$TARGET/$PROFILE/nimbra"
else
  APP="target/bundle/Nimbra.app"
  BIN="target/$PROFILE/nimbra"
fi
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)"

# Build-time settings for official builds (the usage-count key), kept outside the repo.
# Without the file the build sends no usage counts.
BUILD_ENV="${HOME}/.config/nimbra/build.env"
if [ -f "$BUILD_ENV" ]; then
  set -a
  # shellcheck disable=SC1090
  . "$BUILD_ENV"
  set +a
fi

# A release build carries the Google and Microsoft sign-in clients, so that anyone can add
# those accounts (see `built_in` in nimbra-core's gmail.rs). They are read from oauth.env, line by
# line and never run as a script; other builds read that file at run time instead.
OAUTH_ENV="${HOME}/.config/nimbra/oauth.env"
if [ "${NIMBRA_RELEASE:-}" = "1" ] && [ -f "$OAUTH_ENV" ]; then
  oauth_value() {
    sed -n "s/^[[:space:]]*$1[[:space:]]*=[[:space:]]*//p" "$OAUTH_ENV" | head -1 | tr -d '"'
  }
  export NIMBRA_BUILTIN_GOOGLE_CLIENT_ID="$(oauth_value NIMBRA_GOOGLE_CLIENT_ID)"
  export NIMBRA_BUILTIN_GOOGLE_CLIENT_SECRET="$(oauth_value NIMBRA_GOOGLE_CLIENT_SECRET)"
  export NIMBRA_BUILTIN_MICROSOFT_CLIENT_ID="$(oauth_value NIMBRA_MICROSOFT_CLIENT_ID)"
fi
# The release workflow passes them in the environment instead (from GitHub secrets). A
# release without them would ship without Gmail and Microsoft sign-in: stop.
if [ "${NIMBRA_RELEASE:-}" = "1" ]; then
  for name in NIMBRA_BUILTIN_GOOGLE_CLIENT_ID NIMBRA_BUILTIN_GOOGLE_CLIENT_SECRET NIMBRA_BUILTIN_MICROSOFT_CLIENT_ID; do
    [ -n "${!name:-}" ] || { echo "error: $name is empty: set it, or put it in $OAUTH_ENV" >&2; exit 1; }
  done
  echo "Including the Google and Microsoft sign-in clients"
fi

# Release builds update themselves from the website's manifest (src/update.rs); others never.
if [ "${NIMBRA_RELEASE:-}" = "1" ]; then
  export NIMBRA_UPDATE_FEED="https://nimbra.me/releases/latest.json"
fi

scripts/gpui-patch.sh sync
if [ -n "$TARGET" ]; then
  # Rustup's toolchain: Homebrew's Rust, often first on PATH, builds only for this Mac.
  export PATH="$HOME/.cargo/bin:$PATH"
  rustup target add "$TARGET" >/dev/null
  cargo build --profile "$PROFILE" --target "$TARGET"
else
  cargo build --profile "$PROFILE"
fi

rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BIN" "$APP/Contents/MacOS/nimbra"
# The assistants' helper (`src/bin/nimbra-mcp.rs`), built beside the app: assistants start it
# from inside the app, so it always matches the app it reaches.
cp "$(dirname "$BIN")/nimbra-mcp" "$APP/Contents/MacOS/nimbra-mcp"
# The sound mail notifications play (src/notify.rs).
cp assets/sounds/mail.caf "$APP/Contents/Resources/mail.caf"
cp assets/sounds/welcome.caf "$APP/Contents/Resources/welcome.caf"

# The alternate app icons (Settings › Appearance › App Icon), and the Dock tile plug-in
# that keeps the picked one on the Dock while Nimbra is closed (macos/DockTile).
mkdir -p "$APP/Contents/Resources/AppIcons"
cp assets/app-icons/*.png "$APP/Contents/Resources/AppIcons/"
PLUGIN="$APP/Contents/PlugIns/NimbraDockTile.docktileplugin"
mkdir -p "$PLUGIN/Contents/MacOS"
xcrun clang -fobjc-arc -fmodules -bundle -arch arm64 -arch x86_64 -mmacosx-version-min=12.0 \
  -framework AppKit -O2 -Wall -Werror \
  -o "$PLUGIN/Contents/MacOS/NimbraDockTile" macos/DockTile/NimbraDockTile.m
cat > "$PLUGIN/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key><string>com.riangle.nimbra.docktile</string>
  <key>CFBundleName</key><string>NimbraDockTile</string>
  <key>CFBundleExecutable</key><string>NimbraDockTile</string>
  <key>CFBundlePackageType</key><string>BNDL</string>
  <key>CFBundleShortVersionString</key><string>${VERSION}</string>
  <key>CFBundleVersion</key><string>${VERSION}</string>
  <key>NSPrincipalClass</key><string>NimbraDockTile</string>
  <key>LSMinimumSystemVersion</key><string>12.0</string>
</dict>
</plist>
PLIST

# Compile the layered icon into Assets.car (for macOS 26+) and AppIcon.icns (fallback).
xcrun actool assets/AppIcon.icon \
  --compile "$APP/Contents/Resources" \
  --app-icon AppIcon \
  --platform macosx \
  --target-device mac \
  --minimum-deployment-target 12.0 \
  --output-partial-info-plist "$(dirname "$APP")/icon-info.plist" \
  --output-format human-readable-text --errors --warnings >/dev/null

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>Nimbra</string>
  <key>CFBundleDisplayName</key><string>Nimbra</string>
  <!-- The languages Nimbra speaks (locales/), so macOS's own panels (open, save, the
       permission prompts) are in the user's language when it is one of them. -->
  <key>CFBundleDevelopmentRegion</key><string>en</string>
  <key>CFBundleLocalizations</key>
  <array><string>en</string><string>de</string><string>fr</string><string>es</string><string>it</string><string>pt-BR</string><string>pt-PT</string><string>sq</string><string>nl</string><string>da</string><string>sv</string><string>nb</string><string>pl</string><string>cs</string><string>tr</string><string>ru</string><string>uk</string><string>ja</string><string>ko</string><string>zh-Hans</string><string>zh-Hant</string><string>fi</string><string>hu</string><string>ro</string><string>el</string></array>
  <key>CFBundleIdentifier</key><string>com.riangle.nimbra</string>
  <key>CFBundleExecutable</key><string>nimbra</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>${VERSION}</string>
  <key>CFBundleVersion</key><string>${VERSION}</string>
  <key>CFBundleIconName</key><string>AppIcon</string>
  <key>CFBundleIconFile</key><string>AppIcon</string>
  <key>LSMinimumSystemVersion</key><string>12.0</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.productivity</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSDockTilePlugIn</key><string>NimbraDockTile.docktileplugin</string>
  <key>NSHumanReadableCopyright</key><string>© 2026 Luan Gjokaj</string>
  <key>LSFileQuarantineEnabled</key><true/>
  <key>NSUserActivityTypes</key><array><string>INSendMessageIntent</string></array>
  <key>NSContactsUsageDescription</key><string>Nimbra reads your contacts on this Mac to suggest addresses, find people in search and show their photos. Your contacts stay on this Mac and are never sent anywhere.</string>
  <key>NSCalendarsUsageDescription</key><string>Nimbra reads upcoming meetings from your Mac Calendar to show join reminders before your calls start. Your calendar stays on this Mac and is never sent anywhere.</string>
  <key>NSCalendarsFullAccessUsageDescription</key><string>Nimbra reads upcoming meetings from your Mac Calendar to show join reminders before your calls start. Your calendar stays on this Mac and is never sent anywhere.</string>
  <key>CFBundleURLTypes</key>
  <array>
    <dict>
      <key>CFBundleURLName</key><string>Email Address URL</string>
      <key>CFBundleURLSchemes</key><array><string>mailto</string></array>
      <key>CFBundleTypeRole</key><string>Editor</string>
    </dict>
  </array>
</dict>
</plist>
PLIST

# Sign with a stable identity. macOS ties Keychain permission to the app's signature, so an
# unsigned build is a "new app" after every rebuild and asks for the Keychain again.
# NIMBRA_SKIP_SIGN=1 leaves it unsigned: the release workflow builds in one job and signs in
# another, so the crates' build scripts never run where the signing key is.
if [ "${NIMBRA_SKIP_SIGN:-}" = 1 ]; then
  echo "Left $APP unsigned (NIMBRA_SKIP_SIGN)"
else
  "$(dirname "$0")/sign-macos.sh" "$APP"
fi

echo "Built $APP"
