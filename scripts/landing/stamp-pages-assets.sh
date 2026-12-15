#!/usr/bin/env bash
set -euo pipefail

readonly archive_url=https://github.com/susumutomita/TenkaCloud/releases/download/keep-it-cold-practice-3420d7e/keep-it-cold-practice-inputs-3420d7e.tar.gz
readonly archive_sha256=506283518ac265f3840d8eee85700252b7901be868829303b32961503b4c962a
readonly archive_bytes=242761605
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT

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
  tar -xzOf - -- runtime-source/simulator-3420d7e.tar.gz >"$work/simulator-console-source.tar.gz"
# Use the checksum-verified Go toolchain via the Go distribution. The build
# itself is offline and has no third-party modules.
guest_go=$(cd examples/keep-it-cold/practice/guest && GO111MODULE=on GOTOOLCHAIN=go1.26.3 go env GOROOT)
GO="$guest_go/bin/go" bash examples/keep-it-cold/practice/bundle-console.sh --source-archive \
  "$work/simulator-console-source.tar.gz" "$work/console-workspace"
KEEP_IT_COLD_PAGES_INPUT="$work" bun run stamp:landing-assets
