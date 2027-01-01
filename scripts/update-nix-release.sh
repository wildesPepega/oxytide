#!/usr/bin/env bash
# Puts the version and checksums of the latest published release into nix/release.json, so the
# flake installs its binaries.
set -euo pipefail
cd "$(dirname "$0")/.."

repo=https://github.com/wildesPepega/oxytide/releases
latest=$(curl -fsSL -o /dev/null -w '%{url_effective}' "$repo/latest")
version=${latest##*/v}
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "no version in $latest" >&2; exit 1; }
sums=$(curl -fsSL "$repo/download/v$version/SHA256SUMS")

lines=()
for asset in oxytide-jam-server-linux-aarch64 oxytide-jam-server-linux-x86_64 \
             oxytide-linux-x86_64 oxytide-macos-universal.zip; do
  sum=$(awk -v name="$asset" '$2 == name { print $1 }' <<<"$sums")
  [[ $sum =~ ^[0-9a-f]{64}$ ]] || { echo "v$version has no checksum for $asset" >&2; exit 1; }
  lines+=("    \"$asset\": \"$sum\"")
done

{
  printf '{\n  "version": "%s",\n  "sha256": {\n' "$version"
  printf '%s,\n' "${lines[@]:0:${#lines[@]}-1}"
  printf '%s\n  }\n}\n' "${lines[${#lines[@]}-1]}"
} >nix/release.json
echo "nix/release.json: $version"
