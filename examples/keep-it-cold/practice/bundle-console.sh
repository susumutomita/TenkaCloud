#!/usr/bin/env sh
# Build only from the exact upstream console source exercised in this practice.
set -eu
src=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
expected=4e8a2242512cc4292d927cb8e06b6930b6a3a6c1
archive_tree=
tmp=
cleanup() {
  if [ -n "$tmp" ]; then rm -rf -- "$tmp"; fi
  if [ -n "$archive_tree" ]; then rm -rf -- "$archive_tree"; fi
}
trap cleanup EXIT
if [ "$#" -eq 3 ] && [ "$1" = --source-archive ]; then
  # The outer practice release and this inner source object must both be pinned.
  source_hash=778bfcf4154f04b059fe351bcb7920d57e3b9fe6aab9b1850cfa0e6f59980da7
  printf '%s  %s\n' "$source_hash" "$2" | sha256sum --check
  archive_tree=$(mktemp -d)
  tar -xzf "$2" -C "$archive_tree" --no-same-owner --no-same-permissions -- \
    simulator/tools/console/src simulator/tools/console/package.json \
    simulator/tools/console/package-lock.json
  root="$archive_tree/simulator"
  (cd "$root/tools/console" && npm ci --ignore-scripts --no-audit --no-fund)
  out=$3
elif [ "$#" -eq 2 ]; then
  root=$(CDPATH='' cd -- "$1" && pwd)
  if [ "$(git -C "$root" rev-parse HEAD)" != "$expected" ] ||
    ! git -C "$root" diff --quiet HEAD -- tools/console; then
    printf '%s\n' 'Simulator console source does not match the practice pin.' >&2
    exit 1
  fi
  out=$2
else
  printf '%s\n' 'usage: bundle-console.sh SIMULATOR_REPO OUTPUT_DIR | --source-archive TAR OUTPUT_DIR' >&2
  exit 2
fi
mkdir -p "$out"
out=$(CDPATH='' cd -- "$out" && pwd)
cd "$root/tools/console"
tmp=$(mktemp -d ./.practice-console.XXXXXX)

# Leave the pinned checkout untouched. The copied graph only adds integration
# options for the canonical Home, inline Lambda editor, read-only Logs, the event history and the S3 exercise workspace.
cp -R src "$tmp/src"
mkdir "$tmp/entry"
cp "$src/console-entry.jsx" "$src/console-contract.mjs" "$src/console-mailbox.mjs" "$src/console-workspace.css" "$tmp/entry/"
(cd "$tmp" && patch -s -F 0 -p1 < "$src/build/embedded-console.patch" &&
  patch -s -F 0 -p1 < "$src/build/embedded-logs.patch" &&
  patch -s -F 0 -p1 < "$src/build/embedded-reference.patch" &&
  patch -s -F 0 -p1 < "$src/build/embedded-trail.patch")
./node_modules/.bin/esbuild "$tmp/entry/console-entry.jsx" --bundle --format=esm --target=es2022 --minify \
  --legal-comments=external --loader:.woff2=file --outfile="$out/console-ui.js"

# The UI and browser mailbox must consume the same typed operations as the
# guest. Rebuild only the two first-party tools; never replace the Simulator,
# keyboard path, BIOS, kernel, or any other upstream binary.
sh "$src/build/build-guest-tools.sh" "$tmp/tools"
(cd "$tmp/tools" && sha256sum --check "$src/build/logging-guest.sha256")
cp "$tmp/tools/guest-seed" "$tmp/tools/console-op-386" "$tmp/tools/starter-controller.py" "$src/console-contract.mjs" "$out/"

# The unchanged base archive contains the pinned upstream source and dependency lock.
tar --sort=name --mtime=@0 --owner=0 --group=0 --numeric-owner -czf \
  "$out/console-integration-source.tar.gz" -C "$src" -- \
  README.md bundle-console.sh console-entry.jsx console-workspace.css \
  console-contract.mjs console-mailbox.mjs build/embedded-console.patch build/embedded-logs.patch build/embedded-reference.patch build/embedded-trail.patch \
  build/build-guest-tools.sh build/logging-guest.sha256 \
  guest/go.mod guest/main.go guest/mailbox.go guest/recovery.go guest/defense_readback.go guest/access_key_readback.go guest/iam_access.go guest/storage.go guest/evidence.go \
  guest/seed/main.go guest/seed/controller.py guest/health/main.go guest/internal/exerciselogs/logs.go guest/internal/exerciselogs/trail.go \
  guest/internal/incidentevidence/evidence.go \
  guest/internal/consolesession/bootstrap.go guest/internal/consolesession/participant_policy.go \
  guest/internal/consolesession/session.go guest/internal/consolesession/storage.go \
  guest/internal/consolesession/iam.go guest/internal/consolesession/lambda.go guest/internal/consolesession/trail.go
