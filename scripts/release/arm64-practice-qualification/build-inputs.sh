#!/usr/bin/env bash
# Build the Simulator, the guest programs and the stock console from the exact
# checkouts, and fetch the pinned third-party runtime files. No credentials.
set -euo pipefail
[[ $# == 2 ]] || { echo 'usage: build-inputs.sh WORKSPACE NEW_BASE_DIR' >&2; exit 2; }
workspace=$(realpath -- "$1")
base=$(realpath -m -- "$2")
readonly workspace base
[[ $(uname -s) == Linux && ! -e $base ]]
for checkout in product simulator; do
  [[ -z $(git -C "$workspace/$checkout" status --porcelain) ]]
  # Go names the main module after the nearest tag, so tags change the binary.
  [[ -z $(git -C "$workspace/$checkout" tag) ]]
done
mkdir -p "$base/input" "$base/vendor"

export CGO_ENABLED=0 GOOS=linux GOARCH=arm64
make -C "$workspace/simulator" build
cp "$workspace/simulator/dist/tenkacloud-simulator" "$base/input/simulator"
(
  cd "$workspace/simulator/tools/console"
  npm ci --ignore-scripts --no-audit --no-fund
  node build.mjs --embedded-out "$base/console"
)
cp -r "$base/console/." "$base/vendor/"
(
  cd "$workspace/product/examples/keep-it-cold/practice/guest"
  go build -trimpath -o "$base/input/console-op" .
  go build -trimpath -o "$base/input/guest-seed" ./seed
)

cd "$base"
npm install --no-audit --no-fund --ignore-scripts --save-exact unkernel@0.3.0-261211-8c60aa6 \
  playwright@1.62.0 @xterm/xterm@6.0.0 @xterm/addon-fit@0.11.0 wrangler@4.173.1
node --input-type=module -e 'import {fetchDistro} from "unkernel"; import {copyFile} from "node:fs/promises"; await copyFile(await fetchDistro("debian"), "debian.erofs");'
printf '%s  debian.erofs\n' 15c80aff5089bf6cbcd82964bcecafa1bea5086aa526170bcbd4974b947cdf78 | sha256sum --check
cp -r node_modules/unkernel/dist vendor/sdk
cp node_modules/unkernel/THIRD-PARTY.md vendor/THIRD-PARTY-NOTICES.txt
cp node_modules/unkernel/LICENSE node_modules/unkernel/LICENSE-MIT vendor/
cp node_modules/@xterm/xterm/{lib/xterm.mjs,css/xterm.css} node_modules/@xterm/addon-fit/lib/addon-fit.mjs vendor/
cp node_modules/@xterm/xterm/LICENSE vendor/xterm.LICENSE.txt
cp node_modules/@xterm/addon-fit/LICENSE vendor/addon-fit.LICENSE.txt

fetch() { curl -q --proto '=https' --proto-redir '=https' -fsSL --connect-timeout 15 --retry 2 "$@"; }
practice=eef606196e17ed5e9d3e68e3fd123c733e496f578c3d2508872c4f6a8fbe3364
fetch --max-time 180 --max-filesize 241647576 -o grader-inputs.tar.gz \
  "https://github.com/susumutomita/TenkaCloud/releases/download/keep-it-cold-practice-$practice/keep-it-cold-practice-inputs-$practice.tar.gz"
printf '%s  grader-inputs.tar.gz\n' "$practice" | sha256sum --check
tar --extract --gzip --file grader-inputs.tar.gz --no-same-owner --no-same-permissions -- \
  release/python.wasm.gz release/python-files.json.gz release/PYTHON-NOTICES.txt release/package
cp -r release/. vendor/
fetch --max-time 60 -o zip.deb 'https://deb.debian.org/debian/pool/main/z/zip/zip_3.0-15+deb13u1_arm64.deb'
printf '%s  zip.deb\n' 0cc7c9eaa48a761918e2e419693f4d1baf56ea5f6166c06c7e0c63ad551c87c0 | sha256sum --check
dpkg-deb -x zip.deb zip-arm64
cp zip-arm64/usr/bin/zip input/zip-arm64
cp zip-arm64/usr/share/doc/zip/copyright vendor/INFO-ZIP-COPYRIGHT.txt
fetch --max-time 360 --retry-max-time 600 --max-filesize 51211944 -o zig.tar.xz \
  https://ziglang.org/download/0.16.0/zig-aarch64-linux-0.16.0.tar.xz
printf '%s  zig.tar.xz\n' ea4b09bfb22ec6f6c6ceac57ab63efb6b46e17ab08d21f69f3a48b38e1534f17 | sha256sum --check
tar -xJf zig.tar.xz --no-same-owner --no-same-permissions
