#!/usr/bin/env bash
set -Eeuo pipefail

repository=susumutomita/TenkaCloud
[[ ${GITHUB_REPOSITORY:-} == "$repository" && ${GITHUB_REF:-} == refs/heads/main ]]
[[ ${GITHUB_EVENT_NAME:-} == push && ${GITHUB_SHA:-} =~ ^[0-9a-f]{40}$ ]]
source=${3:-$GITHUB_SHA}
[[ $source =~ ^[0-9a-f]{40}$ ]]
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
title="Keep It Cold practice assets (${digest:0:12})"
notes="CI-built browser practice archive with its corresponding sources. SHA-256: $digest"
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

verify_local_asset() {
  [[ -f $asset && ! -L $asset && $(stat -c %s "$asset") == "$bytes" ]]
  printf '%s  %s\n' "$digest" "$asset" | sha256sum --check
}

assert_draft_target() {
  jq -e --arg commit "$source" '.draft == true and .target_commitish == $commit' "$work/release.json" >/dev/null
}

if release_lookup; then
  if jq -e '.draft == false' "$work/release.json" >/dev/null; then
    jq -e '(has("immutable") | not) or .immutable == true' "$work/release.json" >/dev/null
    assert_asset
    bash "$(dirname -- "${BASH_SOURCE[0]}")/verify-public-practice-asset.sh" "$request" || exit 1
    exit 0
  fi
  assert_draft_target
  if jq -e '(.assets | type == "array" and length == 0)' "$work/release.json" >/dev/null; then
    # GH CLI creates a draft before uploading its first asset. Only complete
    # the empty draft owned by this workflow, never overwrite an attachment.
    jq -e --arg title "$title" --arg notes "$notes" '
      .author.login == "github-actions[bot]" and .name == $title and .body == $notes
    ' "$work/release.json" >/dev/null
    [[ $input != --probe ]] || exit 44
    verify_local_asset
    gh release upload "$tag" "$asset" --repo "$repository"
    release_lookup
    assert_draft_target
  fi
  assert_asset
  [[ $input != --probe ]] || exit 44
  gh release edit "$tag" --repo "$repository" --draft=false --latest=false
else
  [[ $? == 44 ]]
  [[ $input != --probe ]] || exit 44
  verify_local_asset
  gh release create "$tag" "$asset" --repo "$repository" --draft --latest=false \
    --target "$source" --title "$title" --notes "$notes"
  release_lookup
  assert_draft_target
  assert_asset
  gh release edit "$tag" --repo "$repository" --draft=false --latest=false
fi

release_lookup
jq -e '.draft == false and ((has("immutable") | not) or .immutable == true)' "$work/release.json" >/dev/null
assert_asset
bash "$(dirname -- "${BASH_SOURCE[0]}")/verify-public-practice-asset.sh" "$request"
