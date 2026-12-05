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
# Cargo reports the active target directory even on a cached build.
cargo build --locked --release -p unplot-gui -p replot-gui --bins \
    --message-format=json-render-diagnostics > "$work/build.jsonl"

make_app() {
    local name=$1 package=$2 source=$3
    local app="$volume/$name.app" iconset="$work/$name.iconset" package_id
    mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" "$iconset"
    cp LICENSE "$app/Contents/Resources/LICENSE.txt"
    if [[ $name == Replot ]]; then
        cp replot/fonts/LICENSE "$app/Contents/Resources/Liberation-LICENSE.txt"
    fi
    package_id=$(cargo pkgid --locked -p "$package")
    python3 - "$work" "$app" "$package_id" "$name" <<'PYINFO'
import json
import plistlib
import shutil
import subprocess
import sys
from pathlib import Path

work, app = map(Path, sys.argv[1:3])
package_id, name = sys.argv[3:]
with (work / "build.jsonl").open() as log:
    messages = [m for line in log if (m := json.loads(line)).get("package_id") == package_id]
binary = next(m["executable"] for m in messages if m.get("executable"))
version = package_id.rsplit("#", 1)[-1].rsplit("@", 1)[-1]
# Read the linked deployment target for both modern and legacy Mach-O load commands.
build_info = subprocess.check_output(["xcrun", "vtool", "-show-build", binary], text=True)
minimum = next(line.split()[1] for line in build_info.splitlines()
               if line.strip().startswith(("minos ", "version ")))
installed = app / "Contents/MacOS" / name
shutil.copyfile(binary, installed)
installed.chmod(0o755)
with (app / "Contents/Info.plist").open("wb") as f:
    plistlib.dump({
        "CFBundleInfoDictionaryVersion": "6.0",
        "CFBundleIdentifier": f"io.github.gesriot.{name.lower()}",
        "CFBundleName": name,
        "CFBundleDisplayName": name,
        "CFBundleExecutable": name,
        "CFBundlePackageType": "APPL",
        "CFBundleShortVersionString": version,
        "CFBundleVersion": version,
        "CFBundleIconFile": f"{name}.icns",
        "LSMinimumSystemVersion": minimum,
        "CFBundleDevelopmentRegion": "ru",
        "CFBundleLocalizations": ["ru"],
        "NSHighResolutionCapable": True,
    }, f)
PYINFO

    for points in 16 32 128 256 512; do
        sips -z "$points" "$points" "$source" \
            --out "$iconset/icon_${points}x${points}.png" >/dev/null
        retina=$((points * 2))
        sips -z "$retina" "$retina" "$source" \
            --out "$iconset/icon_${points}x${points}@2x.png" >/dev/null
    done
    iconutil -c icns "$iconset" -o "$app/Contents/Resources/$name.icns"
    plutil -lint "$app/Contents/Info.plist"
    codesign --force --sign - --timestamp=none "$app"
    codesign --verify --strict "$app"
}

make_app Unplot unplot-gui assets/icon.png
make_app Replot replot-gui replot/assets/icon.png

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
published = []
backups = []
try:
    for name in ("Unplot.app", "Replot.app"):
        dest = output / name
        backup = work / name
        if os.path.lexists(dest):
            dest.rename(backup)
            backups.append((backup, dest))
        staged = work / "volume" / name
        staged.rename(dest)
        published.append((dest, staged))
    (work / "Unplot.dmg").replace(output / "Unplot.dmg")
except OSError:
    for source, dest in reversed(published):
        source.rename(dest)
    for source, dest in backups:
        source.rename(dest)
    raise
PUBLISH
printf 'Приложение: %s\n' "$output/Unplot.app" "$output/Replot.app"
printf 'Образ: %s\n' "$output/Unplot.dmg"
