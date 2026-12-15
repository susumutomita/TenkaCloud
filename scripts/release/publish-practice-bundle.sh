#!/usr/bin/env bash
set -Eeuo pipefail

repository=susumutomita/TenkaCloud
[[ ${GITHUB_REPOSITORY:-} == "$repository" && ${GITHUB_REF:-} == refs/heads/main ]]
[[ ${GITHUB_EVENT_NAME:-} == push && ${GITHUB_SHA:-} =~ ^[0-9a-f]{40}$ ]]
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
input=${1:?Verified package directory required}
request=${2:?Reviewed release request required}
digest=$(jq -er '.expected.sha256 | select(type == "string")' "$request")
bytes=$(jq -er '.expected.bytes | select(type == "number")' "$request")
[[ $digest =~ ^[0-9a-f]{64}$ && $bytes =~ ^[0-9]{1,9}$ && $bytes -gt 0 && $bytes -le 367001600 ]]
tag=keep-it-cold-practice-$digest
name=keep-it-cold-practice-inputs-$digest.tar.gz
asset=$input/$name
[[ -f $asset && ! -L $asset && $(stat -c %s "$asset") == "$bytes" ]]
printf '%s  %s\n' "$digest" "$asset" | sha256sum --check

# The tagged-release endpoint is public-only. List with the authorized
# publisher instead so incomplete drafts are also visible. Failed reads are
# never treated as absence.
release_lookup() {
  gh api --paginate "repos/$repository/releases?per_page=100" --jq '.[]' >"$work/releases.json" || return 1
  jq -esc --arg tag "$tag" '[.[] | select(.tag_name == $tag)]' "$work/releases.json" >"$work/matches.json" || return 1
  case $(jq -er 'length' "$work/matches.json") in
    0) return 44 ;;
    1) jq -e '.[0]' "$work/matches.json" >"$work/release.json" ;;
    *) return 1 ;;
  esac
}

# A release with the right tag but wrong bytes or extra attachments is a
# collision, never something to overwrite. A draft with exactly these
# reviewed bytes can be resumed after an interrupted publication.
assert_asset() {
  jq -e --arg asset "$name" --arg digest "sha256:$digest" --argjson bytes "$bytes" '
    (.assets | length) == 1 and
    (.assets[0] | .name == $asset and .digest == $digest and .size == $bytes and .state == "uploaded")
  ' "$work/release.json" >/dev/null
}

if release_lookup; then
  assert_asset
  if jq -e '.draft == true' "$work/release.json" >/dev/null; then
    jq -e --arg commit "$GITHUB_SHA" '.target_commitish == $commit' "$work/release.json" >/dev/null
    gh release edit "$tag" --repo "$repository" --draft=false --latest=false
  fi
else
  [[ $? == 44 ]]
  gh release create "$tag" "$asset" --repo "$repository" --draft --latest=false \
    --target "$GITHUB_SHA" --title "Keep It Cold practice assets (${digest:0:12})" \
    --notes "CI-built browser practice archive with its corresponding sources. SHA-256: $digest"
  release_lookup
  assert_asset
  gh release edit "$tag" --repo "$repository" --draft=false --latest=false
fi

release_lookup
jq -e '.draft == false' "$work/release.json" >/dev/null
assert_asset
url=https://github.com/$repository/releases/download/$tag/$name
curl -qfsSL --proto '=https' --proto-redir '=https' --max-redirs 5 --connect-timeout 15 \
  --max-time 240 --retry 3 --retry-max-time 240 --max-filesize "$bytes" --output "$work/public.tar.gz" "$url"
[[ $(stat -c %s "$work/public.tar.gz") == "$bytes" ]]
printf '%s  %s\n' "$digest" "$work/public.tar.gz" | sha256sum --check
printf 'Verified public Pages input: %s\n' "$url"
