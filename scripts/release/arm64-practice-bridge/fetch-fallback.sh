#!/usr/bin/env bash
# Bridge-only mirror of the existing fallback download and preparation.
# The browser preparation gate checks for exact drift before running this code.
set -euo pipefail

if [[ $# != 1 || "$1" != /* || ! -d "$1" || -L "$1" ]]; then
  echo "Expected one fresh absolute Keep It Cold fallback work directory" >&2
  exit 1
fi
work=$(cd -- "$1" && pwd -P)
readonly work
unset GLOBIGNORE
shopt -s dotglob nullglob
entries=("$work"/*)
if (( ${#entries[@]} != 0 )); then
  echo "Expected an empty Keep It Cold fallback work directory" >&2
  exit 1
fi
readonly archive_url=https://github.com/susumutomita/TenkaCloud/releases/download/keep-it-cold-practice-eef606196e17ed5e9d3e68e3fd123c733e496f578c3d2508872c4f6a8fbe3364/keep-it-cold-practice-inputs-eef606196e17ed5e9d3e68e3fd123c733e496f578c3d2508872c4f6a8fbe3364.tar.gz
readonly archive_sha256=eef606196e17ed5e9d3e68e3fd123c733e496f578c3d2508872c4f6a8fbe3364
readonly archive_bytes=241647576

echo "Downloading Keep It Cold practice assets"
if ! curl -q --fail --silent --show-error --location --proto '=https' --proto-redir '=https' \
  --max-redirs 5 --connect-timeout 15 --max-time 240 --retry 3 --retry-max-time 240 \
  --max-filesize "$archive_bytes" --output "$work/practice.tar.gz" "$archive_url"; then
  printf 'Could not fetch the pinned Keep It Cold practice archive. Check the GitHub release asset:\n%s\n' \
    "$archive_url" >&2
  exit 1
fi
if [[ $(wc -c <"$work/practice.tar.gz") -ne $archive_bytes ]]; then
  echo "Keep It Cold practice archive has an unexpected size" >&2
  exit 1
fi
printf '%s  %s\n' "$archive_sha256" "$work/practice.tar.gz" | sha256sum --check
tar --extract --gzip --file "$work/practice.tar.gz" --directory "$work" \
  --no-same-owner --no-same-permissions -- release release-sources

# Preserve the verified upstream VM. Build and hash-check the matching
# first-party mailbox tools, and publish their source with the embedded UI.
cat "$work/release-sources"/corresponding-sources.part-* |
  tar -xzOf - -- runtime-source/simulator-4e8a224.tar.gz >"$work/simulator-console-source.tar.gz"
# Use the checksum-verified Go toolchain via the Go distribution. The build
# itself is offline and has no third-party modules.
guest_go=$(cd examples/keep-it-cold/practice/guest && GO111MODULE=on GOTOOLCHAIN=go1.26.3 go env GOROOT)
GO="$guest_go/bin/go" bash examples/keep-it-cold/practice/bundle-console.sh --source-archive \
  "$work/simulator-console-source.tar.gz" "$work/console-workspace"
