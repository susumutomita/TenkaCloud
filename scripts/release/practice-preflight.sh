#!/usr/bin/env bash
set -Eeuo pipefail
event=${1:?GitHub event kind required}
base=${2:-}
receipt=scripts/release/practice-release-request.json
selector=scripts/landing/stamp-pages-assets.sh
case "$event" in
  pull_request|push) ;;
  *) exit 0 ;;
esac
[[ "$base" =~ ^[0-9a-f]{40}$ ]]
if [[ "$base" == 0000000000000000000000000000000000000000 ]]; then
  # No prior ref means no normal reviewed intent to release.
  exit 0
fi
git cat-file -e "$base^{commit}"
# A newer main push may replace a pending workflow run. Reconcile the
# committed request on any later push, not only the push that introduced it.
if [[ "$event" == push && -f "$receipt" ]]; then
  if bash scripts/release/probe-public-practice-release.sh "$receipt"; then
    echo 'The reviewed archive is already public; no release job is needed.'
  else
    status=$?
    [[ "$status" == 44 ]] || exit "$status"
    revision=$(git log -1 --first-parent --full-history --format=%H HEAD -- "$receipt")
    [[ "$revision" =~ ^[0-9a-f]{40}$ ]]
    git show "$revision:$receipt" | cmp -s "$receipt" -
    printf 'revision=%s\n' "$revision" >> "${GITHUB_OUTPUT:?}"
  fi
fi
change=$(git diff --name-only "$base" HEAD -- "$receipt" "$selector")
if [[ -n $(git diff --name-only "$base" HEAD -- scripts/release "$selector" .github/workflows/ci.yml) ]]; then
  printf 'tests=true\n' >> "${GITHUB_OUTPUT:?}"
fi
has() {
  grep -Fxq -- "$1" <<<"$change"
}
if has "$receipt"; then
  if has "$selector"; then
    echo "Publish the archive on main before changing the Pages selector in a separate PR." >&2
    exit 1
  fi
  if [[ "$event" == pull_request ]]; then
    if git cat-file -e "$base:$receipt" 2>/dev/null; then
      prior=$(mktemp)
      trap 'rm -f -- "$prior"' EXIT
      git show "$base:$receipt" >"$prior"
      # Never take an unpublished request out of the reconciliation queue.
      bash scripts/release/verify-public-practice-asset.sh "$prior"
    fi
    python3 scripts/release/practice-bundle.py --check-active-pins "$base"
    python3 scripts/release/practice-bundle.py "$receipt" "${RUNNER_TEMP:?}/practice-candidate"
    {
      echo '### Keep It Cold practice archive receipt'
      echo '```json'
      cat "$RUNNER_TEMP/practice-candidate/receipt.json"
      echo '```'
    } >> "${GITHUB_STEP_SUMMARY:?}"
    if ! jq -e '.expected != null' "$receipt" >/dev/null; then
      echo "Pin the proposed archive receipt before merging this request." >&2
      exit 1
    fi
  fi
elif has "$selector"; then
  # PRs verify the normal Pages entry point with the actual public bytes.
  # On a push, the existing Cloudflare integration runs the same script.
  if [[ "$event" == pull_request ]]; then
    bash "$selector"
  fi
fi
