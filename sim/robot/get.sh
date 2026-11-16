#!/usr/bin/env bash
# 取仿真用的四足模型：MuJoCo 官方模型库里的 Unitree Go2（BSD-3，见它的 LICENSE）。只取这一个目录，钉一个提交。
# 再取走路的策略：Helpforce-AI/policy-crosscheck 的 helpforce_go2_v2.onnx（Apache-2.0，ADR 0052）。钉提交，对 sha256。
set -euo pipefail
cd "$(dirname "$0")"
REV=370c43965323c0944b433b202aac5058b5f907a9
DIR=out/mujoco_menagerie
if ! { [ -f "$DIR/unitree_go2/scene.xml" ] && [ "$(git -C "$DIR" rev-parse HEAD)" = "$REV" ]; }; then
  rm -rf "$DIR"
  mkdir -p out
  git clone -q --filter=blob:none --no-checkout https://github.com/google-deepmind/mujoco_menagerie "$DIR"
  git -C "$DIR" sparse-checkout set unitree_go2
  git -C "$DIR" checkout -q "$REV"
  echo "模型在 sim/robot/$DIR/unitree_go2"
fi
PREV=a2e2546552ddaa8ebb94f51d8a373e88d2f48e49
PSUM=c895c8f1f37ff568bfe7a14c010ef4980dccf02f75d08a8ce3ade95e3dd92dfb
P=out/policy/go2_walk.onnx
if ! { [ -f "$P" ] && echo "$PSUM  $P" | sha256sum -c --quiet - 2>/dev/null; }; then
  rm -rf out/policy-src && mkdir -p out/policy
  git clone -q --filter=blob:none --no-checkout https://github.com/Helpforce-AI/policy-crosscheck out/policy-src
  git -C out/policy-src sparse-checkout set --no-cone /policies/helpforce_go2_v2.onnx /LICENSE
  git -C out/policy-src checkout -q "$PREV"
  cp out/policy-src/policies/helpforce_go2_v2.onnx "$P"
  cp out/policy-src/LICENSE out/policy/LICENSE
  rm -rf out/policy-src
  echo "$PSUM  $P" | sha256sum -c --quiet - || { echo "策略文件的 sha256 不对" >&2; exit 1; }
  echo "策略在 sim/robot/$P"
fi
