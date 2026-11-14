#!/usr/bin/env bash
# 开发机上把所有 app 编成 wasm，再编成本机码放到各自的 bin/ 里。之后 cargo run --bin qing、demo-day.sh、talk.sh 起的就是它们。
#
#   scripts/build-apps.sh                 # 本机（Mac 或 Linux）
#   scripts/build-apps.sh <目标>          # 给别的机器编，比如 x86_64-unknown-linux-musl
#   scripts/build-apps.sh apps/list [目标] # 只编一个 app（写 app 时用，快）
#   scripts/build-apps.sh <别的仓库>/app [目标]  # 不在这个工作区里的 app（小黄鸭的在 vibeduck 仓库）：用它自己的 Cargo.lock
set -euo pipefail
# 别的仓库里的 app：先认绝对路径，再 cd。
if [ -n "${1:-}" ] && [ -f "${1%/}/app.toml" ] && [ -f "${1%/}/Cargo.toml" ]; then
  EXT=$(cd "${1%/}" && pwd)
  case "$EXT" in "$(cd "$(dirname "$0")/.." && pwd)"/*) EXT="" ;; esac
fi
cd "$(dirname "$0")/.."
TDIR=${CARGO_TARGET_DIR:-target}
if [ -n "${EXT:-}" ]; then
  shift
  grep -q '\.cwasm' "$EXT/app.toml" || { echo "$EXT/app.toml 的 command 不是 .cwasm" >&2; exit 1; }
  pkg=$(sed -n 's/^name *= *"\(.*\)"/\1/p' "$EXT/Cargo.toml" | head -1)
  out=$(sed -n 's/^command *= *"\([^"]*\)".*/\1/p' "$EXT/app.toml")
  # target 放在这边，和它仓库里的不混。.cwasm 要用这边的 qwasm-compile 编（qmcp::wasm::config()）。
  cargo build --release --quiet --target wasm32-unknown-unknown --manifest-path "$EXT/Cargo.toml" --target-dir "$TDIR/ext"
  cargo build --release --quiet -p qmcp --features wasm-compile --bin qwasm-compile
  mkdir -p "$(dirname "$EXT/$out")"
  cp "$TDIR/ext/wasm32-unknown-unknown/release/${pkg//-/_}.wasm" "$EXT/${out%.cwasm}.wasm"
  "$TDIR/release/qwasm-compile" "$EXT/${out%.cwasm}.wasm" "$EXT/$out" ${1:-}
  exit 0
fi
ONLY=""
if [ -n "${1:-}" ] && [ -f "${1%/}/app.toml" ]; then
  ONLY=$(basename "${1%/}")
  shift
fi
TARGET=${1:-}
# 每个有 Cargo.toml 且清单里是 .cwasm 的 app，加上七个样板共用的 qcaps。只编一个时就是它。
PKGS=""
APPS=""
if [ -z "$ONLY" ] || [ "$ONLY" = qcaps ]; then PKGS="qcaps"; fi
# 样板在 apps/samples/ 下。
for d in apps/*/ apps/samples/*/; do
  d=${d%/}
  [ -z "$ONLY" ] || [ "$(basename "$d")" = "$ONLY" ] || continue
  [ "$(basename "$d")" = qcaps ] && continue
  if [ -f "$d/Cargo.toml" ] && [ -f "$d/app.toml" ] && grep -q '\.cwasm' "$d/app.toml"; then
    PKGS="$PKGS $(sed -n 's/^name *= *"\(.*\)"/\1/p' "$d/Cargo.toml" | head -1)"
    APPS="$APPS $d"
  fi
done
[ -n "$PKGS" ] || { echo "没找到要编的 app：$ONLY（要有 Cargo.toml，清单 command 是 .cwasm）" >&2; exit 1; }
PFLAGS=""
for p in $PKGS; do PFLAGS="$PFLAGS -p $p"; done
cargo build --release --quiet --target wasm32-unknown-unknown $PFLAGS
cargo build --release --quiet -p qmcp --features wasm-compile --bin qwasm-compile
COMPILE="$TDIR/release/qwasm-compile"
W="$TDIR/wasm32-unknown-unknown/release"
# .wasm 也放在旁边：它才是 app 的本体，.cwasm 是按 wasmtime 版本编出来的本机码（longzhi/qingos#3）。
if [ -z "$ONLY" ] || [ "$ONLY" = qcaps ]; then
  mkdir -p apps/samples/qcaps/bin
  cp "$W/qcaps.wasm" apps/samples/qcaps/bin/qcaps.wasm
  "$COMPILE" "$W/qcaps.wasm" apps/samples/qcaps/bin/qcaps.cwasm $TARGET
fi
for d in $APPS; do
  pkg=$(sed -n 's/^name *= *"\(.*\)"/\1/p' "$d/Cargo.toml" | head -1)
  out=$(sed -n 's/^command *= *"\([^"]*\)".*/\1/p' "$d/app.toml")
  mkdir -p "$(dirname "$d/$out")"
  cp "$W/${pkg//-/_}.wasm" "$d/${out%.cwasm}.wasm"
  "$COMPILE" "$W/${pkg//-/_}.wasm" "$d/$out" $TARGET
done
