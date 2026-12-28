#!/usr/bin/env bash
# Usage: APPSTORE_PROVISIONING_PROFILE=/path/to/profile scripts/package-appstore.sh
# Produces a signed package only. Validate it with altool before uploading.
set -euo pipefail
cd "$(dirname "$0")/.."
[[ "$(uname -sm)" == "Darwin arm64" ]] || { echo "Requires Apple silicon macOS" >&2; exit 1; }
: "${APPSTORE_PROVISIONING_PROFILE:?Set the Mac App Store provisioning profile path}"
team=EC83H6Z7DX
id=com.auraxlabs.auraterm
out="$PWD/native/target/appstore"
build=${APPSTORE_BUILD_NUMBER:-$(date +%Y%m%d%H%M)}
version=$(python3 -c 'import tomllib;print(tomllib.load(open("native/Cargo.toml","rb"))["package"]["version"])')
pkg="$out/AuraTerm_${version}_${build}.pkg"
[[ "$build" =~ ^[0-9]+$ && ! -e "$pkg" ]] || { echo "Invalid or reused build number" >&2; exit 1; }
identity() {
  security find-identity -v | sed -n "s/.*\"\($1: .*($team)\)\"/\1/p" | head -1
}
signer="${APPSTORE_APP_IDENTITY:-$(identity '3rd Party Mac Developer Application')}"
installer="${APPSTORE_INSTALLER_IDENTITY:-$(identity '3rd Party Mac Developer Installer')}"
[[ -n "$signer" && -n "$installer" ]] || { echo "Missing distribution signing identities" >&2; exit 1; }
security cms -D -i "$APPSTORE_PROVISIONING_PROFILE" | python3 -c '
import datetime, plistlib, sys
p = plistlib.loads(sys.stdin.buffer.read())
if p["Entitlements"]["com.apple.application-identifier"] != sys.argv[1] or p["ExpirationDate"] <= datetime.datetime.now(datetime.timezone.utc).replace(tzinfo=None):
    sys.exit("Wrong or expired distribution profile")
' "$team.$id"

python3 scripts/appstore/build.py
mkdir "$out/$build"  # A previous build may still be running, even after a failed export.
app="$out/$build/AuraTerm.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$out/auraterm-native" "$app/Contents/MacOS/AuraTerm"
cp native/icons/icon.icns LICENSE "$app/Contents/Resources/"
cp "$APPSTORE_PROVISIONING_PROFILE" "$app/Contents/embedded.provisionprofile"
python3 - "$app" "$version" "$build" "$id" <<'PY'
from pathlib import Path
import plistlib, sys
app, version, build, identifier = sys.argv[1:]
info = dict(CFBundleIdentifier=identifier, CFBundleDisplayName="AuraTerm", CFBundleName="AuraTerm",
            CFBundleExecutable="AuraTerm", CFBundleIconFile="icon.icns", CFBundlePackageType="APPL",
            CFBundleVersion=build, CFBundleShortVersionString=version, CFBundleInfoDictionaryVersion="6.0",
            CFBundleDevelopmentRegion="en", CFBundleLocalizations=["en", "zh_CN"], NSHighResolutionCapable=True, LSMinimumSystemVersion="13.0",
            NSHumanReadableCopyright="Copyright © 2026 Aura-X-Labs", ITSAppUsesNonExemptEncryption=False,
            LSApplicationCategoryType="public.app-category.developer-tools")
(Path(app) / "Contents/Info.plist").write_bytes(plistlib.dumps(info))
PY
codesign --force --sign "$signer" --entitlements scripts/appstore/appstore.entitlements "$app"
codesign --verify --strict --deep --verbose=2 "$app"
codesign -d --entitlements - --xml "$app" | python3 -c '
import plistlib, sys
if plistlib.loads(sys.stdin.buffer.read()) != plistlib.load(open("scripts/appstore/appstore.entitlements","rb")):
    sys.exit("Entitlement mismatch")
'
productbuild --sign "$installer" --component "$app" /Applications "$pkg"
pkgutil --check-signature "$pkg"
echo "Package: $pkg"
