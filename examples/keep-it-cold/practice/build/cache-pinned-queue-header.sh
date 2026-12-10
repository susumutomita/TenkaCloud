#!/bin/sh
# NetBSD moved the source endpoint; preserve Buildroot's pinned input bytes.
# Upstream Buildroot fix: ebcccdfbd625b2773de705f4519454c131561f17.
set -eu
cache="${1:?Buildroot download cache directory required}/musl-compat-headers"
mkdir -p "$cache"
part=$(mktemp "$cache/.queue-header.XXXXXX")
trap 'rm -f "$part"' EXIT
curl --fail --location --max-time 60 --silent --show-error \
  'https://raw.githubusercontent.com/NetBSD/src/03be82a6b173b3c62116b7a186067fed3004dd44/sys/sys/queue.h' \
  >"$part"
printf '%s  %s\n' c13407edd0e33be73cae72514cb234f8612e1c0e54401c9448daffd3a240158b "$part" | sha256sum -c
mv "$part" "$cache/queue.h?rev=1.70"
