#!/usr/bin/env bash
# Serve the staged site with the real Pages Function and play it to the end in a
# sandboxed Chromium. The page may reach only this loopback fixture.
set -euo pipefail
[[ $# == 2 ]] || { echo 'usage: play.sh WORKSPACE BASE_DIR' >&2; exit 2; }
workspace=$(realpath -- "$1")
base=$(realpath -- "$2")
here=$(dirname -- "$(realpath -- "$0")")
readonly workspace base here scripts="$here/../arm64-practice-bridge" site=http://127.0.0.1:8789/keep-it-cold
cd "$base"
export PLAYWRIGHT_BROWSERS_PATH="$base/browser-cache" WRANGLER_SEND_METRICS=false
npx --no-install playwright install chromium --with-deps >browser-install.log 2>&1 || { tail -n 20 browser-install.log; exit 1; }
if ! command -v certutil >/dev/null; then
  sudo -n apt-get -qq install --no-install-recommends -y libnss3-tools >/dev/null
fi
(cd "$workspace/product"; exec "$base/node_modules/.bin/wrangler" pages dev "$base/site" --ip 127.0.0.1 --port 8789 \
  --persist-to "$base/workerd-state") >workerd.log 2>&1 &
worker=$!
trap 'kill "$worker" 2>/dev/null || true; tail -n 20 "$base/workerd.log"' EXIT
for ((i = 0; i < 45; i++)); do
  if curl -q -fsS "$site/practice-config.js" 2>/dev/null | grep -q arm64-practice; then break; fi
  sleep 1
done
curl -q -fsSI "$site/" | grep -i 'cross-origin-embedder-policy: require-corp'
curl -q -fsS -D range.headers -H 'Range: bytes=4194299-4194315' "$site/arm64-image" -o range.body
tr -d '\r' <range.headers | grep -Fxi "content-range: bytes 4194299-4194315/$(jq -er .bytes debian-qa/qa-disk.json)"
[[ $(stat -c %s range.body) == 17 ]]
dd if=debian-qa/debian-awscli.erofs bs=1 skip=4194299 count=17 status=none | cmp - range.body

export HOME="$base/browser-home"
export XDG_DATA_HOME="$HOME/.local/share" XDG_CONFIG_HOME="$HOME/.config" XDG_CACHE_HOME="$HOME/.cache"
mkdir -m 700 "$HOME" proof
bash "$scripts/loopback-tls.sh" "$base/ephemeral-tls"
# Beside node_modules, so the pinned Playwright is the one that is imported.
cp "$scripts"/{https-proxy,journey,participant-cli}.mjs "$here/play.mjs" proof/
node proof/play.mjs "$base/ephemeral-tls"
