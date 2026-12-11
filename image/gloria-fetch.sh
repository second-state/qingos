#!/usr/bin/env bash
# 取浏览器进程引的 Gloria（ADR 0079）：crates/qbrowser/Cargo.toml 钉的那个提交，取到 image/out/src/gloria。取过就不再连网。
# Gloria 现在是私有仓库：要用开发机上的 git 账号取，容器里没有。image/docker/build.sh 进容器之前调它，
# image/build.sh 编 qbrowser 时把依赖指到这份上。
set -euo pipefail
cd "$(dirname "$0")/.."
line=$(grep -m1 '^gloria *=' crates/qbrowser/Cargo.toml)
repo=$(sed -n 's/.*git *= *"\([^"]*\)".*/\1/p' <<< "$line")
rev=$(sed -n 's/.*rev *= *"\([^"]*\)".*/\1/p' <<< "$line")
[[ "$rev" =~ ^[0-9a-f]{40}$ ]] || { echo "crates/qbrowser/Cargo.toml 里 gloria 的 rev 要写 40 位的提交号：$rev" >&2; exit 1; }
src=image/out/src/gloria
[ -d "$src/.git" ] || git clone -q --no-checkout "$repo" "$src"
git -C "$src" remote set-url origin "$repo"
git -C "$src" cat-file -e "$rev^{commit}" 2>/dev/null || git -C "$src" fetch -q origin "$rev"
git -C "$src" checkout -q --force --detach "$rev"
