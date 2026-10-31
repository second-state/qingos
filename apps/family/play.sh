#!/usr/bin/env bash
# 家庭时光屏，真的玩一遍：子女端在浏览器，设备在 QEMU 窗口里。
#
#   apps/family/play.sh            # 要先有时光屏的镜像：PRODUCT=family-display image/docker/build.sh（Mac）
#
# 起来之后：
#   浏览器开 http://127.0.0.1:8768/   子女端（用打出来的邀请码加入）：加提醒、传照片、看回传；iOS 端一样
#   QEMU 窗口                          设备的屏，鼠标点就是触摸；长按家进设置 → 屏幕，换版面
#   这个终端                           串口：打字说话，/a /b /c 三个键，/quit 关机
# 设备每五分钟同步一次；想立刻看，串口里说「同步一下」。
set -euo pipefail
cd "$(dirname "$0")/../.."
[ -f image/out/vmlinuz ] || { echo "先出镜像：PRODUCT=family-display image/docker/build.sh" >&2; exit 1; }
PORT=8768
DATA=image/out/family-server
mkdir -p "$DATA"
SERVER_LOG=/dev/stderr
. apps/family/with-server.sh
trap 'kill $WEB 2>/dev/null' EXIT
INVITE=$(kidget /api/state | python3 -c 'import json,sys;print(json.load(sys.stdin)["family"]["invite_code"])')
echo "子女端：浏览器开 $SRV/ 用邀请码 $INVITE 加入；iOS 模拟器里服务端填 $SRV"
echo "设备第一次同步时用配对码 $PAIR 配对"
case "$(uname)" in Darwin) D=cocoa ;; *) D=gtk ;; esac
QING_CAP_ENV="QING_FAMILY_SERVER=http://10.0.2.2:8768 QING_FAMILY_CODE=$PAIR" QING_DISPLAY=${QING_DISPLAY:-$D} image/run.sh
