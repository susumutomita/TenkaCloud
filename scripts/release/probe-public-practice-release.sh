#!/usr/bin/env bash
# A read-only probe. Exit 44 exclusively for a definitive public 404.
set -Eeuo pipefail

request=${1:?Reviewed release request required}
digest=$(jq -er '.expected.sha256 | select(type == "string")' "$request")
bytes=$(jq -er '.expected.bytes | select(type == "number")' "$request")
[[ $digest =~ ^[0-9a-f]{64}$ && $bytes =~ ^[0-9]{1,9}$ && $bytes -gt 0 && $bytes -le 367001600 ]]
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
repo=susumutomita/TenkaCloud
tag=keep-it-cold-practice-$digest
name=keep-it-cold-practice-inputs-$digest.tar.gz
url=https://github.com/$repo/releases/download/$tag/$name
curl_options=(-q --silent --show-error --proto '=https' --proto-redir '=https'
  --connect-timeout 10 --max-time 25 --retry 2 --retry-max-time 35 --write-out '%{http_code}')

# Hosted runners share the anonymous REST limit of their IP address, so metadata uses the
# job's read-only token when there is one. A tag lookup never returns a draft. The asset
# request below stays anonymous: it is what proves that the archive is public.
auth=()
if [[ -n "${GH_TOKEN:-}" ]]; then
  printf 'Authorization: Bearer %s\n' "$GH_TOKEN" >"$work/auth"
  auth=(--header "@$work/auth")
fi
# No persisted curl config. REST metadata is bounded and the asset request uses HEAD,
# never a body download.
status=$(curl "${curl_options[@]}" "${auth[@]}" --max-filesize 524288 --output "$work/info.json" \
  "https://api.github.com/repos/$repo/releases/tags/$tag") || exit 1
case "$status" in
  404) exit 44 ;;
  200) ;;
  *) printf 'Public release metadata returned HTTP %s\n' "$status" >&2; exit 1 ;;
esac
jq -e --arg tag "$tag" --arg name "$name" --arg digest "sha256:$digest" --argjson bytes "$bytes" \
  --arg url "$url" '
  .tag_name == $tag and .draft == false and
  ((has("immutable") | not) or .immutable == true) and
  (.assets | type == "array" and length == 1) and
  (.assets[0] | .name == $name and .digest == $digest and .size == $bytes and
    .state == "uploaded" and .browser_download_url == $url)
' "$work/info.json" >/dev/null || { echo 'Public release metadata does not match the reviewed archive.' >&2; exit 1; }

status=$(curl "${curl_options[@]}" --head --location --max-redirs 5 --output /dev/null "$url") || exit 1
case "$status" in
  404) exit 44 ;;
  200) ;;
  *) printf 'Public release asset HEAD returned HTTP %s\n' "$status" >&2; exit 1 ;;
esac
