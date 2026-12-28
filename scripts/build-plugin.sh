#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Builds the routing plugin as WebAssembly components (release,
# wasm32-wasip2) and copies them to <target dir>/plugins/, where the kit
# tests read them:
#   routing.wasm        the shipped component (no test commands)
#   routing-probe.wasm  the same plus the `test-probe` commands
# The target dir is $CARGO_TARGET_DIR, or ./target.
# Local runs: JOBS=2 dhruva-build scripts/build-plugin.sh
# Needs: rustup target add wasm32-wasip2
set -euo pipefail
cd "$(dirname "$0")/.."

target="${CARGO_TARGET_DIR:-target}"
mkdir -p "$target/plugins"

cargo build --release --target wasm32-wasip2 -p routing-plugin
cp "$target/wasm32-wasip2/release/routing_plugin.wasm" "$target/plugins/routing.wasm"

cargo build --release --target wasm32-wasip2 -p routing-plugin --features test-probe
cp "$target/wasm32-wasip2/release/routing_plugin.wasm" "$target/plugins/routing-probe.wasm"

echo "built $target/plugins/routing.wasm and routing-probe.wasm"
