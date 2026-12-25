#!/usr/bin/env bash
set -Eeuo pipefail

event=${1:?GitHub event kind required}
base=${2:-}
receipt=scripts/release/arm64-practice-release-request.json
selectors=(scripts/landing/stamp-pages-assets.sh scripts/landing/keep-it-cold-arm64-pin.json
  scripts/landing/fetch-arm64-pages-release.py scripts/landing/stamp-asset-versions.ts)
publisher=scripts/release/arm64-practice-release.py
[[ ${GITHUB_REPOSITORY:-} == susumutomita/TenkaCloud ]] || exit 0
case "$event" in
  pull_request) [[ ${GITHUB_BASE_REF:-} == main ]] || exit 0 ;;
  push) [[ ${GITHUB_REF:-} == refs/heads/main ]] || exit 0 ;;
  *) exit 0 ;;
esac
[[ "$base" =~ ^[0-9a-f]{40}$ ]]
[[ "$base" != 0000000000000000000000000000000000000000 ]] || exit 0
git cat-file -e "$base^{commit}"
if git diff --quiet "$base" HEAD -- ':(glob)scripts/release/arm64-practice*' "${selectors[@]}" \
  ':(glob)scripts/release/arm64-base-recipes/**' scripts/release/arm64-base-recipes-test.py \
  scripts/release/stage-arm64-base-recipes.py scripts/landing/test_arm64_pages_pin.py \
  scripts/landing/stage-arm64-pages-release.mjs scripts/landing/prepare-arm64-pages-release.py \
  ':(glob)scripts/release/arm64-practice-bridge/**' ':(glob)scripts/release/arm64-practice-qualification/**' .github/workflows/arm64-practice-candidate-inputs.yml \
  ':(glob)scripts/release/arm64-practice-materials-inputs/**' .github/workflows/arm64-practice-materials.yml .github/workflows/actions.lock \
  scripts/release/stage-arm64-qualified-public-raw.py scripts/release/stage-arm64-qualified-public-raw-test.py \
  scripts/release/arm64-qualified-public-raw.md .github/workflows/arm64-practice-qualified-inputs.yml \
  examples/keep-it-cold/practice/arm64-practice-payload.mjs .github/workflows/ci.yml; then
  :
else
  status=$?
  [[ "$status" == 1 ]] || exit "$status"
  printf 'tests=true\n' >> "${GITHUB_OUTPUT:?}"
fi

# Read-only checks exercise the same checkout and approved archive as the
# writer. Keep the future activation selector independent of receipt changes.
change=$(git diff --name-only "$base" HEAD -- "$receipt" "${selectors[@]}")
if grep -Fxq -- "$receipt" <<<"$change"; then
  for selector in "${selectors[@]}"; do
    if grep -Fxq -- "$selector" <<<"$change"; then
      echo "Publish the reviewed ARM64 archive before changing the Pages selector in a separate PR." >&2
      exit 1
    fi
  done
  if git cat-file -e "$base:$receipt" 2>/dev/null; then
    prior=$(mktemp)
    trap 'rm -f -- "$prior"' EXIT
    git show "$base:$receipt" > "$prior"
    # Do not replace or drop an unpublished request.
    python3 -I -B "$publisher" probe "$prior"
  fi
  if [[ "$event" == pull_request && -f "$receipt" ]]; then
    python3 -I -B "$publisher" verify "$receipt"
  fi
fi

[[ "$event" == push && -f "$receipt" ]] || exit 0
if python3 -I -B "$publisher" probe "$receipt"; then
  echo "The reviewed ARM64 archive is already public."
else
  status=$?
  [[ "$status" == 44 ]] || exit "$status"
  # Reconcile even if the push that introduced the request was superseded.
  revision=$(git log -1 --first-parent --full-history --format=%H HEAD -- "$receipt")
  [[ "$revision" =~ ^[0-9a-f]{40}$ ]]
  git show "$revision:$receipt" | cmp -s "$receipt" -
  printf 'revision=%s\n' "$revision" >> "${GITHUB_OUTPUT:?}"
fi
