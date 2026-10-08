#!/usr/bin/env bash
# 开发机上把所有 app 编成 wasm，再编成本机码放到各自的 bin/ 里。之后 cargo run --bin qing、demo-day.sh、talk.sh 起的就是它们。
#
#   scripts/build-apps.sh            # 本机（Mac 或 Linux）
#   scripts/build-apps.sh <目标>     # 给别的机器编，比如 x86_64-unknown-linux-gnu
set -euo pipefail
cd "$(dirname "$0")/.."
TARGET=${1:-}
TDIR=${CARGO_TARGET_DIR:-target}
# 每个有 Cargo.toml 且清单里是 .cwasm 的 app，加上七个样板共用的 qing-caps。
PKGS="qing-caps"
APPS=""
for d in apps/*/; do
  a=$(basename "$d")
  if [ -f "$d/Cargo.toml" ] && [ -f "$d/app.toml" ] && grep -q '\.cwasm' "$d/app.toml"; then
    PKGS="$PKGS -p $(sed -n 's/^name *= *"\(.*\)"/\1/p' "$d/Cargo.toml" | head -1)"
    APPS="$APPS $a"
  fi
done
cargo build --release --quiet --target wasm32-unknown-unknown -p $PKGS
cargo build --release --quiet -p qing-mcp --features wasm-compile --bin qing-wasm-compile
COMPILE="$TDIR/release/qing-wasm-compile"
W="$TDIR/wasm32-unknown-unknown/release"
# .wasm 也放在旁边：它才是 app 的本体，.cwasm 是按 wasmtime 版本编出来的本机码（longzhi/qing#3）。
mkdir -p apps/qing-caps/bin
cp "$W/qing_caps.wasm" apps/qing-caps/bin/qing-caps.wasm
"$COMPILE" "$W/qing_caps.wasm" apps/qing-caps/bin/qing-caps.cwasm $TARGET
for a in $APPS; do
  pkg=$(sed -n 's/^name *= *"\(.*\)"/\1/p' "apps/$a/Cargo.toml" | head -1)
  out=$(sed -n 's/^command *= *"\([^"]*\)".*/\1/p' "apps/$a/app.toml")
  mkdir -p "$(dirname "apps/$a/$out")"
  cp "$W/${pkg//-/_}.wasm" "apps/$a/${out%.cwasm}.wasm"
  "$COMPILE" "$W/${pkg//-/_}.wasm" "apps/$a/$out" $TARGET
done
