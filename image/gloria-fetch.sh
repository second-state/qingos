#!/usr/bin/env bash
# 取浏览器进程引的 Gloria（ADR 0079）：主干上最新的提交，取到 image/out/src/gloria。
# crates/qbrowser/Cargo.toml 里写的是跟主干，不钉提交（dragon 12-11 定）。所以同一份 QingOS，不同时候出的镜像里 Gloria 可能不一样：
# 这里把用的提交号打出来，发版前照旧跑 image/weblogin-test.sh。
# 发版时设 GLORIA_REV=<提交>：用验收验过的那个提交，主干后来动了也不跟。
# Gloria 现在是私有仓库：要用开发机上的 git 账号取，容器里没有。image/docker/build.sh 进容器之前调它，
# image/build.sh 编 qbrowser 时把依赖指到这份上。连不上网时用上次取的。
set -euo pipefail
cd "$(dirname "$0")/.."
line=$(grep -m1 '^gloria *=' crates/qbrowser/Cargo.toml)
repo=$(sed -n 's/.*git *= *"\([^"]*\)".*/\1/p' <<< "$line")
branch=$(sed -n 's/.*branch *= *"\([^"]*\)".*/\1/p' <<< "$line")
[ -n "$repo" ] && [ -n "$branch" ] || { echo "crates/qbrowser/Cargo.toml 里 gloria 要写 git 和 branch" >&2; exit 1; }
src=image/out/src/gloria
[ -d "$src/.git" ] || git clone -q --no-checkout "$repo" "$src"
git -C "$src" remote set-url origin "$repo"
if [ -n "${GLORIA_REV:-}" ]; then
  git -C "$src" fetch -q origin "$branch" || true
  git -C "$src" checkout -q --force --detach "$GLORIA_REV" || { echo "Gloria 里没有提交 $GLORIA_REV" >&2; exit 1; }
elif git -C "$src" fetch -q origin "$branch"; then
  git -C "$src" checkout -q --force --detach FETCH_HEAD
else
  git -C "$src" rev-parse -q --verify HEAD >/dev/null || { echo "取不到 Gloria，以前也没取过" >&2; exit 1; }
  echo "   连不上 Gloria 的仓库：用上次取的" >&2
fi
echo "   Gloria $(git -C "$src" log -1 --format='%h %s')"
