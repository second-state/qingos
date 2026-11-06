#!/usr/bin/env bash
# 小黄鸭仿真要的外部文件，都是 Apache-2.0，不进仓库，拉到 image/out/vibeduck：
#   xgoduck_rl：XGO-Duck 的模型文件（MJCF、网格）、舵机参数、BAM（舵机模型的 Python 库）
#   xgoduck_runtime_arduino：训练好的策略（ONNX）
# 钉在一个提交上。换提交要重跑 duck.py --check。
#
#   sim/vibeduck/get.sh
set -euo pipefail
D=$(cd "$(dirname "$0")/../.." && pwd)/image/out/vibeduck
mkdir -p "$D"
get() { # 目录 仓库 提交
  [ "$(git -C "$D/$1" rev-parse HEAD 2>/dev/null)" = "$3" ] && return
  echo "   拉 $2@${3:0:7}"
  rm -rf "$D/$1"
  git init -q "$D/$1"
  git -C "$D/$1" fetch -q --depth 1 "https://github.com/$2" "$3"
  git -C "$D/$1" checkout -q FETCH_HEAD
}
get xgoduck_rl LuwuDynamics/xgoduck_rl fa621fc77ad9a05d69da13270e86118bdd3603fe
get xgoduck_runtime_arduino LuwuDynamics/xgoduck_runtime_arduino b401d85d20bb5bfd0237242a8a5ab6847fc962a2
# 鸭子 app 跟着装的策略（ADR 0028）：拷到 app 目录的 assets/ 下，镜像和开发机上的运行时都从那读。
A=$(cd "$(dirname "$0")/../.." && pwd)/apps/duck/assets
mkdir -p "$A"
cp "$D"/xgoduck_runtime_arduino/python/xgoduck_*.onnx "$A/"
echo "   好了：${D}；策略拷到了 ${A}"
