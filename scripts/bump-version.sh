#!/usr/bin/env bash
# Set the app version in every crate (ui, desktop, mobile) and Cargo.lock.
#
#   scripts/bump-version.sh 0.9.0           # or v0.9.0
#   scripts/bump-version.sh 0.9.0 --commit  # also commit "feat: bump version to 0.9.0"
#
# The release workflow tags v<version> from packages/ui/Cargo.toml, and the in-app
# updater compares release tags with it, so all three crates must agree.
set -euo pipefail

usage() {
  echo "usage: $0 <version> [--commit]   e.g. $0 0.9.0" >&2
  exit 2
}

version=""
commit=false
for arg in "$@"; do
  case "$arg" in
    --commit) commit=true ;;
    -h | --help) usage ;;
    -*) echo "unknown option: $arg" >&2; usage ;;
    *) [[ -z "$version" ]] || usage; version="${arg#v}" ;;
  esac
done
[[ -n "$version" ]] || usage

# MAJOR.MINOR.PATCH, optionally -prerelease (what Cargo accepts, minus build metadata).
if ! [[ "$version" =~ ^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(-[0-9A-Za-z.-]+)?$ ]]; then
  echo "error: \"$version\" isn't a version like 1.2.3 or 1.2.3-beta.1" >&2
  exit 1
fi

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$root"
manifests=(packages/ui/Cargo.toml packages/desktop/Cargo.toml packages/mobile/Cargo.toml)

current="$(grep -m1 '^version = ' packages/ui/Cargo.toml | cut -d'"' -f2)"
if [[ "$current" == "$version" ]]; then
  echo "Already at $version; nothing to do."
  exit 0
fi

for m in "${manifests[@]}"; do
  [[ -f "$m" ]] || { echo "error: $m not found" >&2; exit 1; }
  # Only the [package] version: the first top-level `version = "…"` line, which comes
  # before any dependency table.
  awk -v v="$version" '
    !done && /^version = "/ { print "version = \"" v "\""; done = 1; next }
    { print }
    END { if (!done) exit 1 }
  ' "$m" > "$m.tmp" || { rm -f "$m.tmp"; echo "error: no version line in $m" >&2; exit 1; }
  mv "$m.tmp" "$m"
done

# Refresh the workspace crates' entries in Cargo.lock without upgrading dependencies.
cargo update --workspace --offline --quiet 2>/dev/null || cargo update --workspace --quiet

echo "Version: $current -> $version"
git --no-pager diff --stat -- "${manifests[@]}" Cargo.lock

if $commit; then
  git add -- "${manifests[@]}" Cargo.lock
  git commit -q -m "feat: bump version to $version"
  echo "Committed: $(git log -1 --format='%h %s')"
fi
