#!/usr/bin/env bash
# 开发机上编清单的 wasm 版：wasm32 → 本机码 bin/list.cwasm。之后 ./talk.sh、demo-day 起的就是它（盖过 apps/list）。
# 删掉 bin/list.cwasm 就回到原生的那个。
set -euo pipefail
cd "$(dirname "$0")/../.."
cargo build --release --quiet --target wasm32-unknown-unknown -p list-wasm
cargo build --release --quiet -p qing-mcp --features wasm-compile --bin qing-wasm-compile
mkdir -p apps/list-wasm/bin
target/release/qing-wasm-compile target/wasm32-unknown-unknown/release/list_wasm.wasm apps/list-wasm/bin/list.cwasm
