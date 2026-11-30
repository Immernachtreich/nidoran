#!/usr/bin/env bash
# Puts Nidoran's launcher icon into the Android APK.
#
# dx 0.7 ignores `bundle.icon` on Android: it always writes its template icon (the green
# Android robot) into the Gradle project it generates under target/dx. This renders our
# icons from icons/ into that project, re-runs the same Gradle task dx ran, and replaces
# the APK in <out-dir> with the rebuilt one.
#   - mipmap-<dpi>/ic_launcher.png: the full icon, for Android 7 (48dp).
#   - mipmap-<dpi>/ic_launcher_{foreground,background}.png + mipmap-anydpi-v26/ic_launcher.xml:
#     the adaptive icon for Android 8+ (108dp layers, masked by the launcher).
#
# Needs rsvg-convert (librsvg2-bin). Run from the repo root after `dx bundle`.
# Usage: android-icons.sh <out-dir>
set -euo pipefail

out=$1
icons=icons

mapfile -t found < <(find target/dx -type d -path '*/release/android/app/app/src/main/res')
if [ "${#found[@]}" -ne 1 ]; then
  echo "::error::expected one generated Android res dir under target/dx, found ${#found[@]}: ${found[*]}"
  exit 1
fi
res=${found[0]}
root=${res%/app/src/main/res}
echo "Gradle project: $root"

# Legacy icon size in px per density; the adaptive layers are 108dp, i.e. 2.25x that.
declare -A legacy=([mdpi]=48 [hdpi]=72 [xhdpi]=96 [xxhdpi]=144 [xxxhdpi]=192)
for dpi in "${!legacy[@]}"; do
  dir=$res/mipmap-$dpi
  mkdir -p "$dir"
  # dx's template icons; a .png of the same name next to them would be a duplicate resource.
  rm -f "$dir"/ic_launcher.webp "$dir"/ic_launcher_round.webp
  n=${legacy[$dpi]}
  layer=$((n * 9 / 4))
  rsvg-convert -w "$n" -h "$n" "$icons/icon.svg" -o "$dir/ic_launcher.png"
  rsvg-convert -w "$layer" -h "$layer" "$icons/android/foreground.svg" -o "$dir/ic_launcher_foreground.png"
  rsvg-convert -w "$layer" -h "$layer" "$icons/android/background.svg" -o "$dir/ic_launcher_background.png"
done
mkdir -p "$res/mipmap-anydpi-v26"
cp "$icons/android/ic_launcher.xml" "$res/mipmap-anydpi-v26/ic_launcher.xml"

# dx runs assembleRelease when a signing config is set, else assembleDebug; match it.
# Take the newer APK, since the build cache can restore an old one of the other kind.
apks=$root/app/build/outputs/apk
apk=$( (ls -t "$apks/release/app-release.apk" "$apks/debug/app-debug.apk" 2>/dev/null || true) | head -n1)
case $apk in
  */app-release.apk) task=assembleRelease ;;
  */app-debug.apk) task=assembleDebug ;;
  *) echo "::error::no APK from dx under $apks"; exit 1 ;;
esac
(cd "$root" && ./gradlew --no-daemon "$task")

rm -f "$out"/*.apk
cp "$apk" "$out/"
echo "Rebuilt $apk with the Nidoran icon"
