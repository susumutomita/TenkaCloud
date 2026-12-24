#!/usr/bin/env bash
# Collect the signed Debian and upstream sources for the exact build that was
# just played, and measure them. The result stays in this runner's scratch.
set -euo pipefail
[[ $# == 4 ]] || { echo 'usage: measure-sources.sh WORKSPACE BASE_DIR PAYLOAD_BYTES PAYLOAD_SHA256' >&2; exit 2; }
workspace=$(realpath -- "$1")
base=$(realpath -- "$2")
here=$(dirname -- "$(realpath -- "$0")")
readonly workspace base here
[[ $(dpkg --print-architecture) == arm64 ]]
grep -qx 'VERSION_ID="22.04"' /etc/os-release
python3 -I -B -c 'import sys; assert sys.version_info[:2] == (3, 10)'

python3 -I -B "$here/derive-source-kit.py" \
  "$workspace/source-kit/scripts/release/arm64-debian-source-verification" "$base/source-kit" "$3" "$4"
kit="$base/source-kit/ci-debian"
fetch() { curl -q -fsSL --proto '=https' --proto-redir '=https' --connect-timeout 15 --retry 2 "$@"; }
probe=$(mktemp -d "$RUNNER_TEMP/cold-jammy-gpgv.XXXXXX")
fetch --max-time 60 --max-filesize 133778 -o "$probe/gpgv.deb" \
  https://ports.ubuntu.com/ubuntu-ports/pool/main/g/gnupg2/gpgv_2.2.27-3ubuntu2.5_arm64.deb
printf '%s  %s\n' ea4ec4e469d0c4e437f36b758b783d646c2a437e9c8713cebcd7e5f6ee97d5f4 "$probe/gpgv.deb" | sha256sum -c -
dpkg-deb --fsys-tarfile "$probe/gpgv.deb" | tar -xOf - ./usr/bin/gpgv >"$probe/gpgv"
chmod 0700 "$probe/gpgv"
verifier=e8bad70745029fb1e2dc7edfa98cfd68bd6b551e14b1920fbb3d5efeffc01722
printf '%s  %s\n' "$verifier" "$probe/gpgv" | sha256sum -c -
fetch --max-time 120 --max-filesize 140421 -o "$probe/InRelease" \
  https://snapshot.debian.org/archive/debian/20261116T000000Z/dists/trixie/InRelease
printf '%s  %s\n' 0584fba32e13e0ab8285fb16c27adea1ec03a73669c18702821094fd6ca86675 "$probe/InRelease" | sha256sum -c -
python3 -I -B "$kit/verify_debian_release_gpgv.py" --jammy \
  --gpgv "$probe/gpgv" --gpgv-sha256 "$verifier" --inrelease "$probe/InRelease" \
  --keyring-dir "$base/selected-guest/usr/share/keyrings" |
  jq -e '.payloadSha256 == "8604eb6fba4e103b48f029f4d945e8c96d07a418b663de8386617d0b78bd3bcf" and
         (.primaryFingerprints | length) == 3 and .releaseReady == false'
bash "$kit/measure-ubuntu-source-only.sh" "$base/debian-qa" "$base/site/keep-it-cold" \
  "$base/site/keep-it-cold/practice/arm64-e2e-proof" "$base/input" "$workspace/product" \
  "$(git -C "$workspace/product" rev-parse HEAD)" "$(git -C "$workspace/product" rev-parse 'HEAD^{tree}')" \
  "$workspace/simulator" --jammy-gpgv "$probe/gpgv"
