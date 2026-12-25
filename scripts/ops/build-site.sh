#!/usr/bin/env bash
# Builds what the web site takes from this repository into a new directory: the demos of both
# portals and the Keep It Cold exercise. The site itself is another repository.
set -euo pipefail
target=${1:?usage: bun run build:site <new directory>}
mkdir "$target"
target=$(cd "$target" && pwd)
cd "$(dirname "$0")/../.."

bun run catalog download "${CATALOG_SOURCES:-catalog-sources.json}"
bun run catalog prepare
bun run --filter @TenkaCloud/participant-portal build:pages
cp -r apps/participant-portal/dist "$target/portal-demo"
bun run scripts/ops/participant-portal-runtime-config.ts --cloud-mode mock \
  --event-title 'TenkaCloud Battle Demo' --out "$target/portal-demo/runtime-config.json"
bun run --filter @TenkaCloud/application-admin-console build:pages
cp -r apps/application-admin-console/dist "$target/admin-demo"

bash scripts/landing/stamp-pages-assets.sh
cp -r landing/keep-it-cold landing/_routes.json "$target/"
if [[ -e landing/_headers ]]; then cp landing/_headers "$target/"; fi
