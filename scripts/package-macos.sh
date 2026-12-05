#!/bin/bash
set -euo pipefail

if [[ $# -gt 0 ]]; then
    echo "Запуск: ./scripts/package-macos.sh" >&2
    [[ $# -eq 1 && ( $1 == --help || $1 == -h ) ]] && exit 0
    exit 2
fi
if [[ $(uname -s) != Darwin ]]; then
    echo "Для сборки образа нужна macOS." >&2
    exit 1
fi

cd "$(dirname "$0")/.."
output="$PWD/dist/macos"
mkdir -p "$output"
work=$(mktemp -d "$output/.package.XXXXXXXX")
trap 'rm -rf "$work"' EXIT
volume="$work/volume"
app="$volume/Unplot.app"
iconset="$work/Unplot.iconset"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" "$iconset"

# Cargo reports the active target directory even on a cached build.
cargo build --locked --release -p unplot-gui --bin Unplot \
    --message-format=json-render-diagnostics > "$work/build.jsonl"
package_id=$(cargo pkgid --locked -p unplot-gui)
python3 - "$work" "$app" "$package_id" <<'PY'
import json
import plistlib
import shutil
import subprocess
import sys
from pathlib import Path

work, app = map(Path, sys.argv[1:3])
package_id = sys.argv[3]
with (work / "build.jsonl").open() as log:
    messages = [m for line in log if (m := json.loads(line)).get("package_id") == package_id]
binary = next(m["executable"] for m in messages if m.get("executable") and m["target"]["name"] == "Unplot")
version = package_id.rsplit("#", 1)[-1].rsplit("@", 1)[-1]
# Read the linked deployment target for both modern and legacy Mach-O load commands.
build_info = subprocess.check_output(["xcrun", "vtool", "-show-build", binary], text=True)
minimum = next(line.split()[1] for line in build_info.splitlines()
               if line.strip().startswith(("minos ", "version ")))
shutil.copyfile(binary, app / "Contents/MacOS/Unplot")
(app / "Contents/MacOS/Unplot").chmod(0o755)
with (app / "Contents/Info.plist").open("wb") as f:
    plistlib.dump({
        "CFBundleInfoDictionaryVersion": "6.0",
        "CFBundleIdentifier": "io.github.gesriot.unplot",
        "CFBundleName": "Unplot",
        "CFBundleDisplayName": "Unplot",
        "CFBundleExecutable": "Unplot",
        "CFBundlePackageType": "APPL",
        "CFBundleShortVersionString": version,
        "CFBundleVersion": version,
        "CFBundleIconFile": "Unplot.icns",
        "LSMinimumSystemVersion": minimum,
        "CFBundleDevelopmentRegion": "ru",
        "CFBundleLocalizations": ["ru"],
        "NSHighResolutionCapable": True,
    }, f)
PY

for points in 16 32 128 256 512; do
    sips -z "$points" "$points" "assets/icon.png" \
        --out "$iconset/icon_${points}x${points}.png" >/dev/null
    retina=$((points * 2))
    sips -z "$retina" "$retina" "assets/icon.png" \
        --out "$iconset/icon_${points}x${points}@2x.png" >/dev/null
done
iconutil -c icns "$iconset" -o "$app/Contents/Resources/Unplot.icns"
plutil -lint "$app/Contents/Info.plist"
codesign --force --sign - --timestamp=none "$app"
codesign --verify --strict "$app"

ln -s /Applications "$volume/Applications"
hdiutil create -volname Unplot -srcfolder "$volume" -fs HFS+ -format UDZO "$work/Unplot.dmg"
hdiutil verify "$work/Unplot.dmg"

# Serialize the final replacements so two builds cannot mix an app and image.
python3 - "$work" <<'PUBLISH'
import fcntl
import os
import sys
from pathlib import Path

work = Path(sys.argv[1])
output = work.parent
lock = os.open(output, os.O_RDONLY)
fcntl.flock(lock, fcntl.LOCK_EX)
app = output / "Unplot.app"
staged = work / "volume/Unplot.app"
previous = work / "previous.app"
if os.path.lexists(app):
    app.rename(previous)
try:
    staged.rename(app)
    (work / "Unplot.dmg").replace(output / "Unplot.dmg")
except OSError:
    if not staged.exists():
        app.rename(staged)
    if os.path.lexists(previous):
        previous.rename(app)
    raise
PUBLISH
printf 'Приложение: %s\nОбраз: %s\n' "$output/Unplot.app" "$output/Unplot.dmg"
