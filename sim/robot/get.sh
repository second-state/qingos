#!/usr/bin/env bash
# 取仿真用的四足模型：MuJoCo 官方模型库里的 Unitree Go2（BSD-3，见它的 LICENSE）。只取这一个目录，钉一个提交。
set -euo pipefail
cd "$(dirname "$0")"
REV=370c43965323c0944b433b202aac5058b5f907a9
DIR=out/mujoco_menagerie
if [ -f "$DIR/unitree_go2/scene.xml" ] && [ "$(git -C "$DIR" rev-parse HEAD)" = "$REV" ]; then exit 0; fi
rm -rf "$DIR"
mkdir -p out
git clone -q --filter=blob:none --no-checkout https://github.com/google-deepmind/mujoco_menagerie "$DIR"
git -C "$DIR" sparse-checkout set unitree_go2
git -C "$DIR" checkout -q "$REV"
echo "模型在 sim/robot/$DIR/unitree_go2"
