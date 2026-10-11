#!/usr/bin/env bash
# 家庭时光屏，真的玩一遍：子女端在浏览器，设备在 QEMU 窗口里。
#
#   apps/family/play.sh            # 要先有镜像：image/docker/build.sh（Mac）
#
# 起来之后：
#   浏览器开 http://127.0.0.1:8768/   子女端：加提醒、传照片、看回传
#   QEMU 窗口                          设备的屏，鼠标点就是触摸；长按家进设置 → 屏幕，换版面
#   这个终端                           串口：打字说话，/a /b /c 三个键，/quit 关机
# 设备每五分钟同步一次；想立刻看，串口里说「同步一下」。
set -euo pipefail
cd "$(dirname "$0")/../.."
[ -f image/out/vmlinuz ] || { echo "先出镜像：image/docker/build.sh" >&2; exit 1; }
pkill -f 'family/server/server.py 8768' 2>/dev/null || true
python3 apps/family/server/server.py 8768 & WEB=$!
trap 'kill $WEB 2>/dev/null' EXIT
sleep 0.5
echo "子女端：http://127.0.0.1:8768/"
case "$(uname)" in Darwin) D=cocoa ;; *) D=gtk ;; esac
QING_CAP_ENV="QING_FAMILY_SERVER=http://10.0.2.2:8768" QING_DISPLAY=${QING_DISPLAY:-$D} image/run.sh
