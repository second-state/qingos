#!/usr/bin/env bash
# Mac 上出 x86_64 镜像：在 qing-build 容器里跑 image/build.sh。产物在 image/out，QEMU 在 Mac 上跑（brew install qemu）。
#
#   image/docker/build.sh
#
# 内核在容器里交叉编译（ARCH=x86_64），源码和编译结果留在 image/out/linux，第二次只增量。
set -euo pipefail
cd "$(dirname "$0")/../.."
docker image inspect qing-build >/dev/null 2>&1 || docker build -t qing-build image/docker
docker run --rm -v "$PWD:/work" -w /work qing-build bash -c '
  set -e
  git config --global --add safe.directory /work
  echo "== 内核（x86_64，交叉）"
  ARCH=x86_64 CROSS_COMPILE=x86_64-linux-gnu- image/get-kernel.sh image/out
  echo "== 镜像"
  image/build.sh
'
