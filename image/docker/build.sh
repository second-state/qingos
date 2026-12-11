#!/usr/bin/env bash
# Mac 上出镜像：在 qing-build 容器里跑 image/build.sh。产物在 image/out（板子：image/out/unoq），QEMU 在 Mac 上跑（brew install qemu）。
# QING_OUT=<目录> 换产物的目录：产品仓库的 build.sh 用它把镜像放在自己那边（ADR 0047）。
#
#   image/docker/build.sh                 # x86_64
#   ARCH=arm64 image/docker/build.sh      # 板子（Arduino UNO Q）
#   PRODUCT=../family-moments/display/product image/docker/build.sh   # 产品的镜像（docs/adr/0020、0047），两种 ARCH 都行
#   MACHINE=../vibeduck/machine PRODUCT=../vibeduck/product ARCH=arm64 image/docker/build.sh   # 机型和产品在产品自己的仓库里（小黄鸭，ADR 0047）
#   BOARD=rg34xxsp MACHINE=../vibeplay/machine PRODUCT=../vibeplay/product ARCH=arm64 image/docker/build.sh   # 游戏机的真板子：内核、U-Boot、SD 卡镜像在 image/out/rg34xxsp
#   BOARD=cubiea7z MACHINE=headless ARCH=arm64 image/docker/build.sh   # Radxa Cubie A7Z（全志 A733）：内核、设备树、SD 卡镜像在 image/out/cubiea7z
#   ARCH=armv7 image/docker/build.sh      # 32 位 ARM，只给 QEMU 的 virt：产物在 image/out/armv7
#   ARCH=riscv64 image/docker/build.sh    # 板子 MUSE Pi Pro（BOARD 默认 musepipro，机型默认 musepi）：内核、引导链、SD 卡镜像在 image/out/musepipro
#
# 内核在容器里编：x86 交叉（源码和结果在 image/out/linux），板子的在 Apple 芯片上是本机编译（image/out/linux-qcom）。第二次只增量。
# 容器只有 colima 给的核数：`colima start --cpu 8 --memory 8` 之后板子的内核约二十分钟。
set -euo pipefail
cd "$(dirname "$0")/../.."
ARCH=${ARCH:-x86_64}
# Dockerfile 或 musl-cc.sh 改了就重做容器镜像：标签带它们的散列。
TAG=qing-build:$(cat image/docker/Dockerfile image/docker/musl-cc.sh | shasum | cut -c1-12)
docker image inspect "$TAG" >/dev/null 2>&1 || docker build -t "$TAG" image/docker
# 别的仓库里的 app（[[image.git]]）先在这边取：私有仓库要用这台机器的 git 账号，容器里没有。
# MACHINE、PRODUCT 可以是别的仓库里的目录（ADR 0047）：换成绝对路径，把那个仓库照原路径只读挂进容器。
MOUNTS=()
dir_of() { case "$1" in */*) (cd "$1" && pwd) ;; *) echo "$PWD/image/$2/$1" ;; esac; }
M=$(dir_of "${MACHINE:-$(case "$ARCH" in arm64) echo desk ;; riscv64) echo musepi ;; *) echo qemu ;; esac)}" machine)
P=${PRODUCT:+$(dir_of "$PRODUCT" product)}
for d in "$M" ${P:+"$P"}; do
  case "$d" in "$PWD"/*) continue ;; esac
  r=$(git -C "$d" rev-parse --show-toplevel 2>/dev/null || echo "$d")
  # 机型和产品常在同一个仓库里：同一个目录只挂一次，挂两次 docker 报错。
  case " ${MOUNTS[*]-} " in *" $r:$r:ro "*) ;; *) MOUNTS+=(-v "$r:$r:ro") ;; esac
  # 那个仓库是 worktree 时 .git 指回主仓库：也照原路径挂上，容器里才取得到它的提交（[update] 的 build）。
  g=$(git -C "$d" rev-parse --path-format=absolute --git-common-dir 2>/dev/null || true)
  case "$g" in ""|"$r"/*) ;; *) case " ${MOUNTS[*]-} " in *" $g:$g:ro "*) ;; *) MOUNTS+=(-v "$g:$g:ro") ;; esac ;; esac
done
# QING_OUT：镜像放在哪（ADR 0047）。产品仓库给自己那边的目录：换成绝对路径，可写地挂进容器。
if [ -n "${QING_OUT:-}" ]; then
  mkdir -p "$QING_OUT" && QING_OUT=$(cd "$QING_OUT" && pwd)
  case "$QING_OUT" in "$PWD"/*) ;; *) MOUNTS+=(-v "$QING_OUT:$QING_OUT") ;; esac
fi
case "${MACHINE:-}" in */*) MACHINE=$M ;; esac
case "${PRODUCT:-}" in */*) PRODUCT=$P ;; esac
image/git-fetch.sh "$M/qing.toml" ${P:+"$P/qing.toml"}
# 浏览器进程引的 Gloria 也在这边取（私有仓库）。取不到不拦：配置没写 [browser] 的镜像用不到它。
image/gloria-fetch.sh || echo "   没取到 Gloria：配置写了 [browser] 的镜像编不出来" >&2
# 路径在容器里和外面一样：worktree 的 .git 是一个指回主仓库的文件，路径不同 git 就不认。
GITDIR=$(git rev-parse --path-format=absolute --git-common-dir)
# 真模型（image/build.sh 读）：QING_MODEL_KEY 等四个照环境里的传进容器。QING_LANGUAGE 也一样。`-e 名字` 不带值：key 不出现在命令行上，没设就不传。
# 本机一起改 qingos-sdk 时：QING_MOUNT="<放 .cargo/config.toml 的目录> <qingos-sdk 的目录>"，照原路径挂进容器，cargo 和本机一样走 patch。
for m in ${QING_MOUNT:-}; do MOUNTS+=(-v "$m:$m:ro"); done
docker run --rm -v "$PWD:$PWD" -v "$GITDIR:$GITDIR:ro" ${MOUNTS[@]+"${MOUNTS[@]}"} -w "$PWD" -e CARGO_TARGET_DIR="$PWD/target-linux" -e ARCH="$ARCH" -e PRODUCT="${PRODUCT:-}" -e MACHINE="${MACHINE:-}" -e BOARD="${BOARD:-}" -e PANEL="${PANEL:-}" -e DDR="${DDR:-}" -e QING_OUT="${QING_OUT:-}" -e QING_MARKET_URL="${QING_MARKET_URL:-}" -e QING_MODEL_KEY -e QING_MODEL_BACKEND -e QING_MODEL -e QING_MODEL_BASE_URL -e QING_LANGUAGE "$TAG" bash -c '
  set -e
  git config --global --add safe.directory "*"
  if [ "$ARCH" = riscv64 ]; then
    BOARD=${BOARD:-musepipro}
    echo "== 板子 $BOARD：内核、设备树、引导链"
    image/board/$BOARD/build.sh "${QING_OUT:-image/out/$BOARD}"
    echo "== 镜像（板子）"
    ARCH=riscv64 BOARD="$BOARD" image/build.sh
    echo "== SD 卡镜像"
    image/board/$BOARD/mk-sd.sh "${QING_OUT:-image/out/$BOARD}"
  elif [ "$ARCH" = arm64 ]; then
    if [ "$BOARD" = rg34xxsp ] || [ "$BOARD" = cubiea7z ]; then
      echo "== 板子 $BOARD：内核、设备树（rg34xxsp 还有 U-Boot）"
      image/board/$BOARD/build.sh "${QING_OUT:-image/out/$BOARD}"
    else
      echo "== 内核（arm64，$(uname -m) 上编）"
      ARCH=arm64 image/get-kernel.sh "${QING_OUT:-image/out/unoq}"
    fi
    echo "== 测试盘里的热点程序（验 Wi‑Fi 握手用）"
    image/get-hostapd.sh image/out/test
    echo "== 开发盘的工具（静态的 Toybox、mksh、strace）"
    image/get-devtools.sh image/out/dev
    echo "== 镜像（板子）"
    ARCH=arm64 BOARD="$BOARD" image/build.sh
    if [ "$BOARD" = rg34xxsp ] || [ "$BOARD" = cubiea7z ]; then
      echo "== SD 卡镜像"
      image/board/$BOARD/mk-sd.sh "${QING_OUT:-image/out/$BOARD}"
    fi
  elif [ "$ARCH" = armv7 ]; then
    echo "== 内核（armv7，QEMU 的 virt）"
    ARCH=armv7 image/get-kernel.sh "${QING_OUT:-image/out/armv7}"
    echo "== 镜像"
    ARCH=armv7 image/build.sh
  else
    echo "== 内核（x86_64，交叉）"
    ARCH=x86_64 CROSS_COMPILE=x86_64-linux-gnu- image/get-kernel.sh "${QING_OUT:-image/out}"
    echo "== 镜像"
    image/build.sh
  fi
'
