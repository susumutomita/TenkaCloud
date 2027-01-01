#!/bin/sh
# Run against a clean snapshot without changing either working tree or the host lockfile.
set -eu
repo=$(git -C "${1:?supply a local TenkaCloudSimulator checkout}" rev-parse --show-toplevel)
cd "$(dirname "$0")"
revision=875d4807fb7fb17ae7ad064dfe0e865cf36a2a03
mkdir ../.simulator-source
trap 'rm -rf ../.simulator-source' EXIT
git -C "$repo" archive -o "$PWD/../.simulator-source/snapshot.tar" "$revision"
tar -xf ../.simulator-source/snapshot.tar -C ../.simulator-source
cargo fmt --all --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo deny --locked --config ../../deny.toml check sources
