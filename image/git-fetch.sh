#!/usr/bin/env bash
# 取别的仓库里的 app（[[image.git]]）：钉住的提交取到 image/out/src/<name>，检出。取过就不再连网。
# image/build.sh 编之前调它。image/docker/build.sh 在进容器之前也调一次：
# 私有仓库（小黄鸭的 second-state/vibeduck）要用开发机上的 git 账号取，容器里没有。
#
#   image/git-fetch.sh <qing.toml>...     # 机型的，再加产品的
# 只用 bash 和 awk：Mac 自带的 python3 可能没有 tomllib。
set -euo pipefail
cd "$(dirname "$0")/.."
awk '
  /^\[\[image\.git\]\]/ { if (n) print n, r, v; n = r = v = ""; on = 1; next }
  /^\[/                 { if (n) print n, r, v; n = r = v = ""; on = 0; next }
  on && /^name *=/      { split($0, a, "\""); n = a[2] }
  on && /^repo *=/      { split($0, a, "\""); r = a[2] }
  on && /^rev *=/       { split($0, a, "\""); v = a[2] }
  END                   { if (n) print n, r, v }
' "$@" | while read -r a repo rev; do
  [[ "$rev" =~ ^[0-9a-f]{40}$ ]] || { echo "[[image.git]] $a 的 rev 要写 40 位的提交号：$rev" >&2; exit 1; }
  src=image/out/src/$a
  [ -d "$src/.git" ] || git clone -q --no-checkout "$repo" "$src"
  git -C "$src" remote set-url origin "$repo"
  git -C "$src" cat-file -e "$rev^{commit}" 2>/dev/null || git -C "$src" fetch -q origin "$rev"
  git -C "$src" checkout -q --force --detach "$rev"
done
