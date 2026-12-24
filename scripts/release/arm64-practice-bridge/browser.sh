#!/usr/bin/env bash
set -euo pipefail
umask 077

if [[ $# != 2 ]]; then exit 1; fi
readonly stage=$1
readonly work=$2
host=$(uname -m)
readonly host
[[ "$(uname -s)" == Linux ]]
case "$host:${RUNNER_ARCH:-}" in
  aarch64:ARM64)
    chromium_pin=chromiumTreeSha256
    chromium_path=chrome-linux/headless_shell
    ;;
  x86_64:X64)
    chromium_pin=chromiumX64TreeSha256
    chromium_path=chrome-headless-shell-linux64/chrome-headless-shell
    ;;
  *) echo "Unexpected host architecture for the Chromium proof." >&2; exit 1 ;;
esac
readonly chromium_pin chromium_path
root=$(git rev-parse --show-toplevel)
readonly root scripts="$root/scripts/release/arm64-practice-bridge" tools="$work/proof-tools"
[[ "$work" == "$RUNNER_TEMP"/arm64-public-material-bridge && "$(realpath -- "$work")" == "$work" ]]
[[ -z ${GH_TOKEN:-}${GITHUB_TOKEN:-}${AWS_ACCESS_KEY_ID:-}${AWS_SESSION_TOKEN:-}${CLOUDFLARE_API_TOKEN:-}${ACTIONS_RUNTIME_TOKEN:-} ]]
anchor="$work-approval"
readonly anchor
[[ ${ARM64_CANDIDATE_INPUTS_APPROVAL_SHA256:-} =~ ^[a-f0-9]{64}$ && -d "$anchor" && ! -L "$anchor" ]]
[[ ! -w "$anchor" && ! -w "$anchor/plan.json" && ! -L "$anchor/plan.json" ]]
printf '%s  %s\n' "$ARM64_CANDIDATE_INPUTS_APPROVAL_SHA256" "$anchor/plan.json" | sha256sum --check --status

if [[ "$stage" == prepare ]]; then
  # Both package sets use exact locked source with install hooks disabled. The
  # downloaded tool lock is independently pinned and schema-checked by intake.
  mkdir -m 700 "$tools" "$work/fallback" "$work/worker"
  cp "$work/browser-package-lock.json" "$tools/package-lock.json"
  node --input-type=module - "$tools" <<'JS'
import {readFileSync,writeFileSync} from "node:fs";
import {join} from "node:path";
const dir=process.argv[2];
const lock=JSON.parse(readFileSync(join(dir,"package-lock.json")));
const {name,version,dependencies}=lock.packages[""];
writeFileSync(join(dir,"package.json"),JSON.stringify({name,version,private:true,dependencies})+"\n",{flag:"wx"});
JS
  if ! ( cd "$tools"; npm ci --ignore-scripts --no-audit --no-fund \
       --registry=https://registry.npmjs.org/ --userconfig=/dev/null --globalconfig=/dev/null \
       --cache "$work/npm-cache" ) >"$work/tools-install.log" 2>&1; then
    echo "Could not install independently locked browser proof tools." >&2
    exit 1
  fi
  cmp -s "$work/browser-package-lock.json" "$tools/package-lock.json"
  export PLAYWRIGHT_BROWSERS_PATH="$work/browser-cache"
  if ! node "$tools/node_modules/playwright/cli.js" install chromium --only-shell --with-deps >"$work/browser-install.log" 2>&1; then
    echo "Could not install the locked native Playwright Chromium shell and signed system libraries." >&2
    exit 1
  fi
  # Exact Playwright 1.62.0 registry paths for Jammy, bound to each native host.
  shopt -s nullglob
  shells=("$PLAYWRIGHT_BROWSERS_PATH"/chromium_headless_shell-*/"$chromium_path")
  [[ ${#shells[@]} == 1 ]]
  exe=${shells[0]}
  [[ -x "$exe" && ! -L "$exe" ]]
  browser_root=$(dirname -- "$(dirname -- "$exe")")
  expected_browser=$(jq -er --arg field "$chromium_pin" '.[$field]' "$anchor/plan.json")
  test "$(python3 -I -B "$root/scripts/release/arm64-practice-bridge.py" browser-tree "$browser_root")" = "$expected_browser"
  printf '%s\n' "$exe" >"$work/browser-executable"
  python3 -I -B "$root/scripts/release/arm64-practice-bridge.py" verify-fallback-recipe
  bash "$scripts/fetch-fallback.sh" "$work/fallback" >"$work/fallback-build.log" 2>&1 || {
    echo "Could not verify and stage the unchanged production fallback." >&2
    exit 1
  }
  bun "$scripts/stage.ts" "$work/cold" "$work/fallback" "$work/site" "$(jq -er .expected.manifestSha256 "$anchor/plan.json")" \
    >"$work/staging.log" 2>&1 || {
    echo "Production Pages storage or fallback staging failed." >&2
    exit 1
  }
  # Isolate workerd's own files and bind its exact tracked function and imports.
  # No downloaded or staged file supplies executable Pages function code.
  git --no-replace-objects archive HEAD -- functions examples/keep-it-cold/practice wrangler.toml |
    tar --extract --file - --directory "$work/worker" --no-same-owner --no-same-permissions
  cp "$scripts"/{browser-flow,https-proxy,participant-cli,routed-proof}.mjs "$tools/"
  exit 0
fi

[[ "$stage" == isolated && "$(id -u)" != 0 && "$HOME" == "$work/browser-home" ]]
# A private network namespace is brought up by CI. Process route filtering
# alone is not substituted for this kernel check.
[[ "$(ip -o link show | wc -l)" -eq 1 && "$(ip -o link show | cut -d: -f2 | tr -d ' ')" == lo ]]
tls="$work/ephemeral-tls"
mkdir -m 700 "$tls"
openssl req -x509 -newkey rsa:2048 -nodes -days 1 -subj '/CN=ARM64 candidate ephemeral issuer' \
  -addext 'basicConstraints=critical,CA:TRUE' -addext 'keyUsage=critical,keyCertSign,cRLSign' \
  -keyout "$tls/issuer-key.pem" -out "$tls/issuer.pem" >"$tls/openssl.log" 2>&1
openssl req -new -newkey rsa:2048 -nodes -subj '/CN=127.0.0.1' -keyout "$tls/server-key.pem" -out "$tls/server.csr" \
  >>"$tls/openssl.log" 2>&1
printf '%s\n' 'basicConstraints=critical,CA:FALSE' 'extendedKeyUsage=serverAuth' 'subjectAltName=IP:127.0.0.1' >"$tls/server.ext"
openssl x509 -req -in "$tls/server.csr" -CA "$tls/issuer.pem" -CAkey "$tls/issuer-key.pem" -CAcreateserial -days 1 \
  -sha256 -extfile "$tls/server.ext" -out "$tls/server.pem" >>"$tls/openssl.log" 2>&1
openssl verify -CAfile "$tls/issuer.pem" -verify_ip 127.0.0.1 "$tls/server.pem" >/dev/null
rm -- "$tls/issuer-key.pem"
for db in "$HOME/.pki/nssdb" "$XDG_DATA_HOME/pki/nssdb"; do
  mkdir -p "$db"
  certutil -N --empty-password -d "sql:$db"
  certutil -A -d "sql:$db" -n candidate-proof -t 'C,,' -i "$tls/issuer.pem"
done

( cd "$work/worker"; exec node "$tools/node_modules/wrangler/bin/wrangler.js" \
    pages dev "$work/site" --ip 127.0.0.1 --port 8789 --persist-to "$work/workerd-state" ) >"$work/workerd.log" 2>&1 &
worker=$!
trap 'kill "$worker" 2>/dev/null || true; wait "$worker" 2>/dev/null || true' EXIT
ready=0
for ((i=0; i<45; i++)); do
  if curl -q --noproxy '*' -fsS --connect-timeout 2 --max-time 4 \
      'http://127.0.0.1:8789/keep-it-cold/practice-config.js' | grep -q arm64-practice; then
    ready=1
    break
  fi
  kill -0 "$worker" 2>/dev/null || break
  sleep 1
done
if [[ "$ready" != 1 ]]; then echo "Workerd did not start in the isolated runner." >&2; exit 1; fi
NODE_EXTRA_CA_CERTS="$tls/issuer.pem" node "$tools/browser-flow.mjs" "$work" "$tls" "$(cat "$work/browser-executable")" "$anchor/plan.json" "$host"
