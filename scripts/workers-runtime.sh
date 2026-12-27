#!/usr/bin/env bash
# Puts the platform's own open source runtime and Turso's database server into a directory, for
# rehearsals on this machine. Both are pinned by their content. Linux on x64 only.
set -euo pipefail

output="${1:?Name the output directory.}"
workerd_version="1.20261217.1"
workerd_sha256="2fd184b4c58d85c1379668be2e3bd8531ef4ea37a455cc1c56e293974618169e"
sqld_image="ghcr.io/tursodatabase/libsql-server@sha256:df2fc3d8753aa096b0df0d1f2a16d6009442992f62b2bc6292d96b8a3f5f6de9"

if [[ "$(uname -s)/$(uname -m)" != "Linux/x86_64" ]]; then
  echo "This script knows the pinned executables for Linux on x64 only." >&2
  exit 1
fi
mkdir -p "$output"
work="$(mktemp -d "$output/.download.XXXXXX")"
trap 'rm -rf "$work"' EXIT

archive="workerd-linux-64-$workerd_version.tgz"
curl --fail --silent --show-error --location --max-time 300 --output "$work/$archive" \
  "https://registry.npmjs.org/@cloudflare/workerd-linux-64/-/$archive"
tar -xzf "$work/$archive" -C "$work" package/bin/workerd
echo "$workerd_sha256  $work/package/bin/workerd" | sha256sum --check --quiet
install -m 0755 "$work/package/bin/workerd" "$output/workerd"

container="$(docker create "$sqld_image")"
docker cp --quiet "$container:/bin/sqld" "$work/sqld"
docker rm "$container" >/dev/null
install -m 0755 "$work/sqld" "$output/sqld"
