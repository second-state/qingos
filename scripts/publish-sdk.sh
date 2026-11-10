#!/usr/bin/env bash
# 把公开的几个库拷进 qingos-sdk 仓库（ADR 0034）：qtypes、qapp、qingos-host，加上 scripts/sdk/ 下的工作区、说明、许可证、ABI。
# 源码在这里，那边是拷贝：只往那边拷，不从那边拷回来。拷完在那边提交，提交信息记着这边的提交号。
#
#   scripts/publish-sdk.sh                  # 拷到 ../qingos-sdk（和本仓库同一级），提交，不推送
#   scripts/publish-sdk.sh <目录>           # 拷到别的地方
#   PUSH=1 scripts/publish-sdk.sh           # 提交以后推送
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
SRC=$PWD
# worktree 里跑：同一级指的是主仓库的同一级。
MAIN=$(cd "$(git rev-parse --git-common-dir)/.." && pwd)
DST=${1:-$(dirname "$MAIN")/qingos-sdk}
REV=$(git rev-parse --short HEAD)
[ -z "$(git status --porcelain -- crates/qtypes crates/qapp crates/qingos-host scripts/sdk)" ] || { echo "要拷的目录有没提交的改动，先提交" >&2; exit 1; }

mkdir -p "$DST"
[ -d "$DST/.git" ] || git -C "$DST" init -q -b main
# 那边除了 .git 全清掉再拷：这边删了的文件，那边也要没有。
find "$DST" -mindepth 1 -maxdepth 1 ! -name .git -exec rm -rf {} +
cp -R scripts/sdk/. "$DST/"
for c in qtypes qapp qingos-host; do
  mkdir -p "$DST/$c"
  # 只拷进了 git 的文件：不带 target、bin。测试 app block 只在这边用。
  git ls-files "crates/$c" | grep -v "^crates/qingos-host/block/" | while read -r f; do
    mkdir -p "$DST/$(dirname "${f#crates/}")"
    cp "$f" "$DST/${f#crates/}"
  done
done
# 工作区换了：这边依赖用 ../qtypes，那边一样，不用改。查一遍没有指到工作区外面的路径。
if grep -rn 'path = "\.\./\.\./' "$DST"/*/Cargo.toml; then echo "有依赖指到了工作区外面" >&2; exit 1; fi
(cd "$DST" && cargo test -q --workspace >/dev/null) || { echo "拷过去的那份测试不过，没提交" >&2; exit 1; }
cd "$DST"
git add -A
if git diff --cached --quiet; then
  echo "没有变化（qingos ${REV}）"
else
  git commit -qm "从 qingos $REV 拷来" && echo "提交了：从 qingos $REV 拷来（${DST}）"
fi
if [ "${PUSH:-}" = 1 ]; then git push -q origin main && echo "推送了"; fi
