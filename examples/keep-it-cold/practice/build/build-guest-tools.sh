#!/bin/sh
set -eu
out="${1:?asset output directory required}"
here="$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)"
export GOOS=linux GOARCH=386 CGO_ENABLED=0 GOTOOLCHAIN=local GO111MODULE=on GOWORK=off GOPROXY=off
go="${GO:-go}"
case "$("$go" version)" in
  "go version go1.26.3 "*) ;;
  *) echo 'Go 1.26.3 is required' >&2; exit 1;;
esac
mkdir -p "$out"
out="$(CDPATH='' cd -- "$out" && pwd)"
(cd "$here/guest/seed" && "$go" build -buildvcs=false -trimpath -o "$out/guest-seed" .)
"$go" build -buildvcs=false -trimpath -o "$out/guest-health" "$here/guest/health/main.go"
(cd "$here/guest" && "$go" build -buildvcs=false -trimpath -o "$out/console-op-386" .)
cp "$here/guest/seed/controller.py" "$out/starter-controller.py"
