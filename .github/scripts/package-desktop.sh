#!/usr/bin/env bash
set -euo pipefail
os=$1
arch=$2
stage=$(mktemp -d)
version=$(cargo metadata --no-deps --format-version 1 | jq -r '.packages[] | select(.name == "twinkey").version')
mkdir -p dist
if [[ $os == macos ]]; then
  bundle="$stage/TwinKey.app/Contents"
  mkdir -p "$bundle/MacOS" "$bundle/Resources" "$RUNNER_TEMP/TwinKey.iconset"
  cp target/release/twinkey "$bundle/MacOS/TwinKey"
  cp "$RUNNER_TEMP/THIRD-PARTY-NOTICES.txt" "$bundle/Resources/"
  for size in 16 32 128 256 512; do
    for scale in 1 2; do
      suffix=""; if (( scale == 2 )); then suffix="@2x"; fi
      sips -z $((size*scale)) $((size*scale)) assets/twinkey.png --out "$RUNNER_TEMP/TwinKey.iconset/icon_${size}x${size}${suffix}.png" >/dev/null
    done
  done
  iconutil -c icns "$RUNNER_TEMP/TwinKey.iconset" -o "$bundle/Resources/TwinKey.icns"
  python3 - "$bundle/Info.plist" "$version" <<'PY'
import plistlib, sys
with open(sys.argv[1], 'wb') as output:
    plistlib.dump(dict(CFBundlePackageType='APPL', CFBundleName='TwinKey',
        CFBundleIdentifier='io.github.hunlongyu.twinkey', CFBundleExecutable='TwinKey',
        CFBundleIconFile='TwinKey.icns', CFBundleShortVersionString=sys.argv[2],
        CFBundleVersion=sys.argv[2], LSMinimumSystemVersion='14.0',
        NSHighResolutionCapable=True), output)
PY
  codesign --force --sign - "$stage/TwinKey.app"
  codesign --verify --strict "$stage/TwinKey.app"
  "$bundle/MacOS/TwinKey" &
  pid=$!
  sleep 4
  kill -0 "$pid"
  kill "$pid"
  ln -s /Applications "$stage/Applications"
  hdiutil create -quiet -volname TwinKey -srcfolder "$stage" -format UDZO "dist/TwinKey-macos-$arch.dmg"
  hdiutil verify "dist/TwinKey-macos-$arch.dmg"
else
  debarch=$(dpkg --print-architecture)
  bin="$stage/usr/bin"
  icons="$stage/usr/share/icons/hicolor/256x256/apps"
  apps="$stage/usr/share/applications"
  docs="$stage/usr/share/doc/twinkey"
  mkdir -p "$stage/DEBIAN" "$bin" "$apps" "$icons" "$docs"
  install -m755 target/release/twinkey "$bin/"
  cp "$RUNNER_TEMP/THIRD-PARTY-NOTICES.txt" "$docs/copyright"
  cp assets/twinkey.png "$icons/twinkey.png"
  cat >"$apps/io.github.hunlongyu.twinkey.desktop" <<'DESKTOP'
[Desktop Entry]
Type=Application
Name=TwinKey
Comment=Offline TOTP authenticator
Exec=twinkey
Icon=twinkey
Categories=Utility;Security;
Terminal=false
DESKTOP
  mkdir "$stage/debian"
  printf '%s\n' 'Source: twinkey' '' 'Package: twinkey' 'Architecture: any' > "$stage/debian/control"
  depends=$(cd "$stage" && dpkg-shlibdeps -O -eusr/bin/twinkey | sed 's/^shlibs:Depends=//')
  cat >"$stage/DEBIAN/control" <<EOF
Package: twinkey
Version: $version
Architecture: $debarch
Maintainer: TwinKey <noreply@github.com>
Depends: $depends, default-dbus-session-bus | dbus-session-bus, gnome-keyring | org.freedesktop.secrets
Recommends: xdg-desktop-portal-gtk | xdg-desktop-portal-backend
Description: Offline TOTP authenticator with encrypted backups
EOF
  rm "$stage/debian/control"
  rmdir "$stage/debian"
  dpkg-deb --root-owner-group --build "$stage" "dist/TwinKey-linux-$arch.deb"
  sudo dpkg -i "dist/TwinKey-linux-$arch.deb"
  dbus-run-session -- xvfb-run -a bash -ec 'twinkey & pid=$!; sleep 4; kill -0 "$pid"; kill "$pid"'
fi
