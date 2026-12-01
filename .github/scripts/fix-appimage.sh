#!/usr/bin/env bash
# Makes dx's AppImage start on distros other than Ubuntu.
#
# dx bundles libwebkit2gtk but not the helper programs it spawns (WebKitNetworkProcess,
# WebKitWebProcess), and the library looks for them at Ubuntu's absolute
# /usr/lib/x86_64-linux-gnu/webkit2gtk-4.1. This copies the helpers into the AppImage,
# rewrites that path to a same-length relative one, and adds an AppRun that cds to usr/
# so the relative path resolves and the helpers load the bundled libraries.
#
# Usage: [APPIMAGETOOL=…] [APPIMAGE_RUNTIME=…] fix-appimage.sh <file.AppImage> [webkit helper dir]
set -euo pipefail

appimage=$(realpath "$1")
helpers=${2:-/usr/lib/x86_64-linux-gnu/webkit2gtk-4.1}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

cd "$work"
"$appimage" --appimage-extract >/dev/null
root=$work/squashfs-root

mkdir -p "$root/usr/lib/x86_64-linux-gnu"
cp -a "$helpers" "$root/usr/lib/x86_64-linux-gnu/webkit2gtk-4.1"
rm -f "$root/usr/lib/x86_64-linux-gnu/webkit2gtk-4.1/MiniBrowser"

# "/usr" and "././" are both 4 bytes, so the string table keeps its layout.
lib=$root/usr/lib/libwebkit2gtk-4.1.so.0
from=/usr/lib/x86_64-linux-gnu/webkit2gtk-4.1
to=././/lib/x86_64-linux-gnu/webkit2gtk-4.1
grep -qaF "$from" "$lib" || { echo "WebKit helper path not found in $lib" >&2; exit 1; }
sed -i "s|$from|$to|g" "$lib"

rm "$root/AppRun"
cat > "$root/AppRun" <<'SH'
#!/bin/sh
here=$(dirname "$(readlink -f "$0")")
export LD_LIBRARY_PATH="$here/usr/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
# WebKit finds its helpers relative to the working directory (see fix-appimage.sh).
cd "$here/usr"
exec "$here/usr/bin/nidoran" "$@"
SH
chmod +x "$root/AppRun"

# Other users run the AppImage too; newer appimagetool refuses folders only we can read.
chmod -R a+rX "$root"

tool=${APPIMAGETOOL:-appimagetool}
# APPIMAGE_RUNTIME: a pre-downloaded runtime, so appimagetool doesn't fetch it itself.
runtime=()
if [ -n "${APPIMAGE_RUNTIME:-}" ]; then runtime=(--runtime-file "$APPIMAGE_RUNTIME"); fi
ARCH=x86_64 "$tool" --no-appstream "${runtime[@]}" "$root" "$appimage" >/dev/null
echo "patched $appimage"
