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
change=$(git diff --name-only "$base" HEAD -- "$receipt" "$selector")
has() {
  grep -Fxq -- "$1" <<<"$change"
}
if has "$receipt"; then
  if has "$selector"; then
    echo "Publish the archive on main before changing the Pages selector in a separate PR." >&2
    exit 1
  fi
  if [[ "$event" == pull_request ]]; then
    python3 scripts/release/practice-bundle.py "$receipt" "${RUNNER_TEMP:?}/practice-candidate"
    {
      echo '### Keep It Cold practice archive receipt'
      echo '```json'
      cat "$RUNNER_TEMP/practice-candidate/receipt.json"
      echo '```'
    } >> "${GITHUB_STEP_SUMMARY:?}"
  else
    jq -e '.expected != null' "$receipt" >/dev/null
    printf 'request=true\n' >> "$GITHUB_OUTPUT"
  fi
elif has "$selector"; then
  # PRs verify the normal Pages entry point with the actual public bytes.
  # On a push, the existing Cloudflare integration runs the same script.
  if [[ "$event" == pull_request ]]; then
    bash "$selector"
  fi
fi
