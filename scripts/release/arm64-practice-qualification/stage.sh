#!/usr/bin/env bash
# Build the guest disk, take the package notices from that exact disk, and put
# the runtime and the disk behind the real Pages layout.
set -euo pipefail
[[ $# == 2 ]] || { echo 'usage: stage.sh WORKSPACE BASE_DIR' >&2; exit 2; }
workspace=$(realpath -- "$1")
base=$(realpath -- "$2")
here=$(dirname -- "$(realpath -- "$0")")
kit="$workspace/source-kit/scripts/release/arm64-debian-source-verification/ci-debian"
native="$base/debian-qa"
readonly workspace base here kit native
export ZIG="$base/zig-aarch64-linux-0.16.0/zig"
bash "$here/build-disk.sh" "$base/debian.erofs" "$workspace/unkernel-pinned" \
  "$kit/debian-awscli-2.23.6-1-arm64.lock.json" "$native"
cd "$base"
node "$workspace/product/scripts/landing/pack-arm64-disk.mjs" \
  "$native/debian-awscli.erofs" "$(jq -er .sha256 "$native/qa-disk.json")" split
"$native/tools/vendor/toolchain/erofs-utils/bin/fsck.erofs" --extract="$base/selected-guest" "$native/debian-awscli.erofs"
env -i PATH="$PATH" HOME="$base" LC_ALL=C TZ=UTC python3 -B "$kit/guest_notices.py" \
  --guest "$base/selected-guest" --before "$native/before-1.tsv" --after "$native/after-1.tsv" \
  --output "$base/selected-guest-notices"
install -m 0644 "$base/selected-guest-notices/DEBIAN-AWSCLI-NOTICE.txt" vendor/DEBIAN-AWSCLI-NOTICE.txt
node "$here/stage-runtime.mjs" "$workspace/product" vendor input split/keep-it-cold "$native/qa-disk.json" site
