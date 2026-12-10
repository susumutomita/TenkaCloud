#!/usr/bin/env sh
# Build only from the exact upstream console source exercised in this practice.
set -eu
if [ "$#" -ne 2 ]; then
  printf '%s\n' 'usage: bundle-console.sh SIMULATOR_REPO OUTPUT_DIR' >&2
  exit 2
fi
src=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
root=$(CDPATH='' cd -- "$1" && pwd)
out=$2
mkdir -p "$out"
out=$(CDPATH='' cd -- "$out" && pwd)
expected=eb86ff8629f352e06e273dce88d31b0756870f5b
if [ "$(git -C "$root" rev-parse HEAD)" != "$expected" ] ||
  ! git -C "$root" diff --quiet HEAD -- tools/console; then
  printf '%s\n' 'Simulator console source does not match the practice pin.' >&2
  exit 1
fi
cd "$root/tools/console"
tmp=$(mktemp -d ./.practice-console.XXXXXX)
trap 'rm -rf -- "$tmp"' EXIT
cp "$src/console-entry.jsx" "$src/console-contract.mjs" "$src/console-mailbox.mjs" "$tmp/"
./node_modules/.bin/esbuild "$tmp/console-entry.jsx" --bundle --format=esm --target=es2022 --minify \
  --legal-comments=external --loader:.woff2=file --outfile="$out/console-ui.js"
