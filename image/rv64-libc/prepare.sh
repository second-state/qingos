#!/usr/bin/env bash
# riscv64 的 musl 镜像要一份打过补丁的 libc（README.md 说为什么）。这个脚本照 Cargo.lock 的版本下载、对散列、打补丁。
#
#   image/rv64-libc/prepare.sh <放源码的目录>    # 打印补好的 libc 目录
#
# image/build.sh 在 ARCH=riscv64 时调它，再用 cargo 的 --config 把 libc 换成这一份。别的架构不用它。
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
DIR=$(realpath -m "${1:?放源码的目录}")
read -r VER SUM < <(python3 -I - "$HERE/../../Cargo.lock" <<'PY'
import sys, tomllib
for p in tomllib.load(open(sys.argv[1], "rb"))["package"]:
    if p["name"] == "libc" and p.get("source", "").startswith("registry+"):
        print(p["version"], p["checksum"]); break
PY
)
[ -n "${VER:-}" ] || { echo "Cargo.lock 里没有 crates.io 的 libc" >&2; exit 1; }
OUT=$DIR/libc-$VER
if [ ! -f "$OUT/.qing-patched" ]; then
  mkdir -p "$DIR"
  CRATE=$DIR/libc-$VER.crate
  [ -s "$CRATE" ] || curl -fsSL --retry 3 -o "$CRATE" "https://static.crates.io/crates/libc/libc-$VER.crate"
  echo "$SUM  $CRATE" | sha256sum -c --quiet >&2 || { echo "libc-$VER.crate 的散列不对" >&2; exit 1; }
  rm -rf "$OUT"; tar -xzf "$CRATE" -C "$DIR"
  patch -d "$OUT" -p1 --batch --forward --quiet < "$HERE/musl-riscv64-reg.patch" >&2 || { echo "补丁打不上 libc-$VER：版本换了，看 README.md" >&2; exit 1; }
  touch "$OUT/.qing-patched"
fi
echo "$OUT"
