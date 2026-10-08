#!/usr/bin/env bash
# 开发机上演示：QEMU 开一个窗口，8 寸屏 1280×800 显示在里面，鼠标点就是触摸。
# 这个终端就是串口：打字是说话，/a /b /c 是三个键，/quit 关机。
#
#   image/demo.sh                 # 要先有镜像：image/docker/build.sh（Mac）或 image/build.sh（Linux）
#   QING_SCREEN=800x1280 image/demo.sh   # 竖屏
#
# 控制台在浏览器：http://127.0.0.1:8080/（口令在屏上和串口上）。
set -euo pipefail
cd "$(dirname "$0")/.."
case "$(uname)" in Darwin) D=cocoa ;; *) D=gtk ;; esac
[ -f image/out/vmlinuz ] || { echo "先出镜像：image/docker/build.sh" >&2; exit 1; }
echo "窗口里是屏，这里是串口。打字说话，/a /b /c 按键，/quit 关机。"
QING_DISPLAY=${QING_DISPLAY:-$D} exec image/run.sh
