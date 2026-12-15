#!/usr/bin/env bash
set -Eeuo pipefail

request=${1:?Reviewed release request required}
digest=$(jq -er '.expected.sha256 | select(type == "string")' "$request")
bytes=$(jq -er '.expected.bytes | select(type == "number")' "$request")
[[ $digest =~ ^[0-9a-f]{64}$ && $bytes =~ ^[0-9]{1,9}$ && $bytes -gt 0 && $bytes -le 367001600 ]]
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
url=https://github.com/susumutomita/TenkaCloud/releases/download/keep-it-cold-practice-$digest/keep-it-cold-practice-inputs-$digest.tar.gz
curl -qfsSL --proto '=https' --proto-redir '=https' --max-redirs 5 --connect-timeout 15 \
  --max-time 240 --retry 3 --retry-max-time 240 --max-filesize "$bytes" --output "$work/public.tar.gz" "$url"
[[ $(stat -c %s "$work/public.tar.gz") == "$bytes" ]]
printf '%s  %s\n' "$digest" "$work/public.tar.gz" | sha256sum --check
printf 'Verified public Pages input: %s\n' "$url"
