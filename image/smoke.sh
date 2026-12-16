#!/usr/bin/env bash
# 开机验收：在 QEMU 里开机，串口上走一遍四件事，检查输出。
#
#   image/smoke.sh            # 跑并检查，失败退出码非零
#   KEEP=1 image/smoke.sh     # 把串口记录留在 image/out/boot.log
#
# 没有 KVM 也能跑（TCG 慢一点，开机大约 10 秒）。

set -uo pipefail
cd "$(dirname "$0")/.."
# Mac 上：brew install coreutils e2fsprogs。GNU 工具带 g 前缀，mkfs.ext4 不在 PATH 里。
if [ "$(uname -s)" = Darwin ]; then
  export PATH="/opt/homebrew/opt/e2fsprogs/sbin:$PATH"
  timeout() { gtimeout "$@"; }
  stdbuf() { gstdbuf "$@"; }
fi
if [ "${ARCH:-}" = arm64 ] || [ "${ARCH:-}" = aarch64 ]; then
  OUT=image/out/unoq
  [ -f "$OUT/Image" ] && [ -f "$OUT/initramfs.cpio.gz" ] || { echo "先跑 ARCH=arm64 image/build.sh" >&2; exit 2; }
elif [ "${ARCH:-}" = riscv64 ]; then
  OUT=${QING_OUT:-image/out/musepipro}
  [ -f "$OUT/Image" ] && [ -f "$OUT/initramfs.cpio.gz" ] || { echo "先跑 ARCH=riscv64 image/build.sh" >&2; exit 2; }
elif [ "${ARCH:-}" = armv7 ]; then
  OUT=${QING_OUT:-image/out/armv7}
  [ -f "$OUT/zImage" ] && [ -f "$OUT/initramfs.cpio.gz" ] || { echo "先跑 ARCH=armv7 image/build.sh" >&2; exit 2; }
else
  OUT=image/out
  [ -f "$OUT/vmlinuz" ] && [ -f "$OUT/initramfs.cpio.gz" ] || { echo "先跑 image/build.sh" >&2; exit 2; }
fi
LOG=$OUT/boot.log

# 宿主机上起一个假外网（image/fakeweb.py），虚拟机里通过 10.0.2.2 访问：证明 DHCP、路由、TCP、HTTP 全通，
# 天气和消息两个真能力也打到它上面（内核命令行 qing.cap_env 把接口地址指过去）。
TOKEN="hello-from-host-$$-$(date +%s)"
MSG_LOG=$OUT/messages.log
rm -f "$MSG_LOG"
TOKEN=$TOKEN MSG_LOG=$MSG_LOG OTA_DIR=$OUT/ota python3 image/fakeweb.py 8765 &
HTTP_PID=$!
trap 'kill $HTTP_PID $MCU_PID 2>/dev/null' EXIT
sleep 1
export QING_CAP_ENV="QING_WEATHER_URL=http://10.0.2.2:8765/weather QING_GEOCODE_URL=http://10.0.2.2:8765/geo QING_MESSAGE_URL=http://10.0.2.2:8765/message QING_MESSAGE_KIND=bark QING_CALENDAR_URL=http://10.0.2.2:8765/calendar.ics"

# 模拟 MCU：连到 QEMU 第二个串口的 socket。两次确认都从它那头按键，不走终端的 /a /b；
# 最后拨一下静音开关、报一次“有人走近”。
cargo build --quiet --bin qmcu-sim
MCU_SIM=target/debug/qmcu-sim
MCU_LOG=$OUT/mcu.log
rm -f "$OUT/mcu.sock"
mcu() {
  # 等 QEMU 把 socket 建出来
  for _ in $(seq 100); do [ -S "$OUT/mcu.sock" ] && break; sleep 0.2; done
  "$MCU_SIM" --socket "$OUT/mcu.sock" --script \
    "wait idle;wait needsyou;press B;wait idle;wait needsyou;sleep 3000;press A;wait idle;mute 1;sleep 800;mute 0;sleep 500;dist 42;sleep 500;dist 300;wait needsyou;press B;wait idle;wait needsyou;press B;wait idle;wait needsyou;sleep 1000;press A;sleep 60000" \
    2> "$MCU_LOG"
}
mcu &
MCU_PID=$!

# 等开机，然后一句一句喂进串口。
feed() {
  sleep "${BOOT_WAIT:-25}"
  printf '/net\n';              sleep 1
  printf '/resolve github.com\n'; sleep 3
  printf '/fetch http://10.0.2.2:8765/hello.txt\n'; sleep 4
  if [ -n "${SMOKE_TLS:-}" ]; then
    printf '/fetch https://api.github.com/zen\n'; sleep 8
  fi
  printf '/ps\n';               sleep 2
  if [ -n "$DEV" ]; then
    # 开发者模式：串口进 shell，跑两条，exit 回来。后面的话照常说，说明运行时没被打断。
    printf '/sh\n';                         sleep 2
    printf 'echo qing-shell-$((40+2))\n';   sleep 1
    printf 'strace -V | head -1\n';         sleep 2
    printf 'exit\n';                        sleep 2
  fi
  printf '把灯调到 30%%\n';      sleep 3
  printf '明天去北京的航班\n';     sleep 5      # MCU 那头按 B
  printf '点一份咖啡外卖\n';      sleep 2
  printf '好\n';                sleep 4      # MCU 那头按 A
  sleep 2                                    # 原来说「撤销」的两秒（docs/adr/0023 去掉了）：MCU 那头的时间不动
  printf '你刚才做了什么\n';      sleep 4      # 这段时间 MCU 拨静音、报距离
  printf '今天有什么安排\n';      sleep 5      # 第一个 app（日程）：MCU 那头按 B
  printf '上海明天天气怎么样\n';   sleep 5      # 真能力：MCU 那头按 B
  printf '给小明发消息说我晚点到\n'; sleep 6    # 不可逆：MCU 那头按 A
  console_check                 # 宿主机上用 curl 走一遍控制台
  if [ -n "$DEV" ]; then
    # 全文记录（ADR 0013）：状态盘上有，里面有人说的话和模型的回答。
    printf '/sh\n';                         sleep 2
    printf 'grep -q "明天去北京的航班" /var/qing/transcripts/*.jsonl && grep -q "\\"type\\":\\"reply\\"" /var/qing/transcripts/*.jsonl && echo transcripts-$((1+1))-ok\n'; sleep 2
    printf 'exit\n';                        sleep 2
  fi
  printf '/quit\n';             sleep 6
}

# 控制台：口令从串口记录里抠出来，用它登录，说一句话、看守门人的日志。结果写到 $CON_LOG，最后一起检查。
CON_LOG=$OUT/console.log
CON=http://127.0.0.1:${QING_CONSOLE_PORT:-8080}
console_check() {
  {
    local code
    code=$(sed 's/\x1b\[[0-9;]*m//g' "$LOG" | grep -ao 'password [0-9]\{6\}' | head -1 | cut -d' ' -f2)
    echo "code=$code"
    curl -s -o /dev/null -w "nocode=%{http_code}\n" "$CON/api/state"
    curl -s -H "X-Qing-Code: $code" "$CON/api/state"; echo
    curl -s -H "X-Qing-Code: $code" -X POST -d '{"text":"把灯调到 50%"}' "$CON/api/say"; echo
    curl -s -H "X-Qing-Code: $code" -X POST -d '{"text":"清单加牛奶"}' "$CON/api/say"; echo   # 第二个 app：数据在状态盘 /var/qing/data/list
    sleep 2
    curl -s -H "X-Qing-Code: $code" "$CON/api/syslog?format=text&n=0" | grep '\[guard\]' | tail -5; echo   # 守门人放行一件写一行（docs/adr/0023）
    curl -s -H "X-Qing-Code: $code" "$CON/api/grants"; echo
    # 能力设置：能力声明的项控制台替它画；存一个、改一个密钥、拒一个没声明的
    curl -s -H "X-Qing-Code: $code" "$CON/api/settings"; echo
    curl -s -H "X-Qing-Code: $code" -X POST -d '{"process":"message","key":"QING_MESSAGE_TO","value":"小明的手机"}' "$CON/api/settings"; echo
    curl -s -H "X-Qing-Code: $code" -X POST -d '{"process":"message","key":"QING_MESSAGE_URL","value":"https://ntfy.sh/smoke-topic"}' "$CON/api/settings"; echo
    curl -s -H "X-Qing-Code: $code" -X POST -d '{"process":"message","key":"NOT_DECLARED","value":"x"}' "$CON/api/settings"; echo
    curl -s -H "X-Qing-Code: $code" "$CON/api/settings" | grep -o '"key":"QING_MESSAGE_TO"[^}]*' | head -1; echo
    # 所在地（docs/adr/0016）：配置里给的是北京；控制台换成杭州，写一行日志；经纬度不对的不收
    curl -s -H "X-Qing-Code: $code" "$CON/api/place"; echo
    curl -s -H "X-Qing-Code: $code" -X POST -d '{"name":"杭州","region":"浙江","country":"中国","lat":30.29,"lon":120.16}' "$CON/api/place"; echo
    curl -s -H "X-Qing-Code: $code" -X POST -d '{"name":"哪","lat":300,"lon":0}' "$CON/api/place"; echo
    # 摄像头和声卡（扩展坞上的 USB 设备，2026-10-26）：QEMU 里没有摄像头，接口照样答话；声卡写错的不收
    curl -s -H "X-Qing-Code: $code" "$CON/api/camera"; echo
    curl -s -H "X-Qing-Code: $code" -X POST -d '{"alsa":"hw:1"}' "$CON/api/audio"; echo
    # 触摸：问"允许吗"的时候点屏上的 A 键（QMP 往 virtio-tablet 发一下），算人在场
    curl -s -H "X-Qing-Code: $code" -X POST -d '{"text":"顺便看看我的航空里程"}' "$CON/api/say"; echo
    sleep 3
    python3 image/tap.py "$QING_QMP" 553 700      # 横屏 1280×800 上问话卡的 A 键（2026-10-12 量的）
    sleep 3
    curl -s "$CON/" | grep -c '<title>擎'
    # 真模型的路：控制台里换成 anthropic 后端、填 key（指到宿主机上假的 Claude），再说一句航班
    curl -s -H "X-Qing-Code: $code" -X POST \
      -d '{"backend":"anthropic","model":"claude-haiku-4-5-20251001","base_url":"http://10.0.2.2:8765/anthropic","key":"sk-smoke-test-key"}' \
      "$CON/api/model"; echo
    curl -s -H "X-Qing-Code: $code" -X POST -d '{"text":"后天去上海的航班"}' "$CON/api/say"; echo
    sleep 4
    # 模型的账：这次走的是 main（假的 Claude），出门了
    curl -s -H "X-Qing-Code: $code" "$CON/api/model/usage"; echo
    # 升级：从假外网拿包写进槽 b（有启动分区替身的时候）
    if [ -n "${QING_ESP:-}" ]; then
      curl -s -m 120 -H "X-Qing-Code: $code" -X POST -d '{"url":"http://10.0.2.2:8765/ota-tamper"}' "$CON/api/ota"; echo   # 清单被改过：不装
      curl -s -m 120 -H "X-Qing-Code: $code" -X POST -d '{"url":"http://10.0.2.2:8765/ota-old"}' "$CON/api/ota"; echo   # 旧版本：不在开发者模式下不装
      curl -s -m 120 -H "X-Qing-Code: $code" -X POST -d '{"url":"http://10.0.2.2:8765/ota"}' "$CON/api/ota"; echo
    fi
    curl -s -H "X-Qing-Code: $code" "$CON/api/syslog" | head -c 30000; echo
    # 调试用的只读快照和纯文字日志（scripts/board-log.sh 读的就是这两个）
    curl -s -H "X-Qing-Code: $code" "$CON/api/syslog?format=text&n=0" | head -c 3000; echo
    curl -s -H "X-Qing-Code: $code" "$CON/api/debug" | head -c 30000; echo
    # 小屏：截一张图，看不是黑的
    python3 image/monitor.py "$OUT/monitor.sock" "screendump $OUT/screen.ppm" >/dev/null 2>&1
    sleep 1
    python3 - "$OUT/screen.ppm" <<'PY'
import sys
try:
    d = open(sys.argv[1], 'rb').read()
    assert d[:2] == b'P6'
    parts = d.split(b'\n', 3)
    w, h = map(int, parts[1].split()); px = parts[3]
    # 纸色底，字是深灰：数深色像素，有几千个就是有字。
    lit = sum(1 for i in range(0, len(px), 3) if px[i] < 90 and px[i+1] < 90 and px[i+2] < 90)
    print(f"screen={w}x{h} lit={lit}")
except Exception as e:
    print(f"screen=none ({e})")
PY
  } > "$CON_LOG" 2>&1
}

# 状态盘：每次验收用一块新的，别碰 image/out/qing-state.img 里真正的数据。启动分区替身也拷一份。
# 数据盘（模型）放在状态盘里当文件，init 用 loop 挂——板子上就是这么放的。
export QING_STATE=$OUT/smoke-state.img
export QING_QMP=$OUT/smoke-qmp.sock
STATE_DIR=$(mktemp -d); [ -f "$OUT/qing-data.squashfs" ] && cp "$OUT/qing-data.squashfs" "$STATE_DIR/"
# 开发盘有就放进状态盘，第一次开机用开发者模式；第二次开机不开，/sh 进不去。
DEV=; [ -f "$OUT/qing-dev.squashfs" ] && cp "$OUT/qing-dev.squashfs" "$STATE_DIR/" && DEV=1
rm -f "$QING_STATE"; truncate -s 1200M "$QING_STATE"; mkfs.ext4 -q -F -L qing-state -d "$STATE_DIR" "$QING_STATE"; rm -rf "$STATE_DIR"
if [ -f "$OUT/qing-esp.img" ]; then export QING_ESP=$OUT/smoke-esp.img; cp "$OUT/qing-esp.img" "$QING_ESP"; fi

# 行缓冲：console_check 要在跑的当中从 $LOG 里读口令。
feed | QING_DEV=$DEV QING_SAID=$OUT/smoke-said.wav timeout "${TIMEOUT:-180}" image/run.sh 2>&1 | stdbuf -oL sed 's/\x1b\[[0-9;]*m//g' | stdbuf -oL tr -d '\r' > "$LOG"

# 再开一次机：状态盘上的数据还在不在（清单是第一次开机从控制台加的）。
LOG2=$OUT/boot2.log
feed2() {
  sleep "${BOOT_WAIT:-25}"
  printf '清单上有什么\n';  sleep 2
  # 按天的日志：第一次开机的话重启以后还在，控制台读得到。
  local code
  code=$(grep -ao 'password [0-9]\{6\}' "$LOG2" | head -1 | cut -d' ' -f2)
  { curl -s -m 5 -H "X-Qing-Code: $code" "$CON/api/syslog?days=1"; echo
    curl -s -m 5 -H "X-Qing-Code: $code" "$CON/api/syslog?day=$(date -u +%F)" | head -c 200000; } > "$DAY_LOG" 2>&1
  printf '/sh\n';      sleep 1
  printf '/reset yes\n'; sleep 6   # 恢复出厂：写标记、重启（QEMU 退出），第三次开机时清
}
DAY_LOG=$OUT/smoke-daylog.txt; : > "$DAY_LOG"
# 行缓冲：feed2 要在跑的当中从 $LOG2 里读口令。
feed2 | timeout "${TIMEOUT:-180}" image/run.sh 2>&1 | stdbuf -oL sed 's/\x1b\[[0-9;]*m//g' | stdbuf -oL tr -d '\r' > "$LOG2"

# 第三次开机：恢复出厂清过了，清单是空的，数据盘还在。最后从控制台要重启（不走串口）：运行时得自己退出来，
# qinit 说「the runtime asks to restart」（2026-10-21 板子上屏、控制台的重启卡在读串口的线程上，没生效）。
LOG3=$OUT/boot3.log
feed3() {
  sleep "${BOOT_WAIT:-25}"
  printf '清单上有什么\n';  sleep 2
  local code
  code=$(sed 's/\x1b\[[0-9;]*m//g' "$LOG3" | grep -ao 'password [0-9]\{6\}' | head -1 | cut -d' ' -f2)
  curl -s -m 5 -H "X-Qing-Code: $code" -X POST "$CON/api/reboot" >/dev/null; sleep 8
}
# 行缓冲：feed3 要在跑的当中从 $LOG3 里读口令。
feed3 | timeout "${TIMEOUT:-180}" image/run.sh 2>&1 | stdbuf -oL sed 's/\x1b\[[0-9;]*m//g' | stdbuf -oL tr -d '\r' > "$LOG3"

fail=0
expect() {
  if grep -qF -- "$1" "$LOG"; then
    echo "  ok   $1"
  else
    echo "  FAIL $1"; fail=1
  fi
}
# 同上，按正则找。
expect_re() {
  if grep -qE -- "$1" "$LOG"; then
    echo "  ok   $1"
  else
    echo "  FAIL $1"; fail=1
  fi
}

echo "== 开机"
expect "[init] qinit · PID 1"
expect "light on after"
expect "without a feed"           # 看门狗喂上了（停喂会不会真重启看 image/watchdog-test.sh）
if [ -f "$OUT/qing-data.squashfs" ]; then expect "data disk /var/qing/qing-data.squashfs (/dev/loop0) mounted on /usr/share/qing"; fi
echo "== 网络（纯 Rust：DHCP、DNS、HTTP）"
expect "online: eth0 10.0.2.15/24 gateway 10.0.2.2 DNS 10.0.2.3"
expect "github.com → "
expect "$TOKEN"
if [ -n "${SMOKE_TLS:-}" ]; then
  expect "https://api.github.com/zen → 200 OK"
fi
echo "== 整台机器只有我们的进程"
expect "/init"
expect "/bin/qing --config /etc/qing.toml"
# app 都是 wasm，装在运行时自己的进程里（2026-10-09）；独立进程只剩音频，有自己的 cgroup、没网。
expect "/bin/qaudio"
expect "/qing/audio"            # cgroup
echo "== 家庭时光屏连设计稿一起装上了（清单里的设计稿、图少一个，app 就起不来）"
expect "[family] tick 1"
echo "== 桥：MCU 在第二个串口上"
if [ "$OUT" = image/out ]; then expect "[bridge] /dev/ttyS1, 115200 baud"; else expect "[bridge] /dev/hvc0, 115200 baud"; fi
expect "MCU online v1, 8 LEDs, 3 buttons"
expect "mute switch on"
expect "a person came near"
if grep -q "等到了 ring=needsyou" "$MCU_LOG" && grep -q "按了 A" "$MCU_LOG"; then
  echo "  ok   MCU 看到了灯环状态、按了键"
else
  echo "  FAIL MCU 那头没对上（看 ${MCU_LOG}）"; fail=1
fi
echo "== 真能力：天气（Open-Meteo 的接口，这里是假服务器）、发消息（webhook）"
expect "要联网查日程，允许吗"
expect "产品周会"
expect "要联网查天气，允许吗"
expect "上海现在晴，二十三度；今天大致晴，十六到二十六度；明天小雨，十二到二十度，可能下雨。"
expect "给小明发消息：我晚点到，确认吗？按确认键。"
expect "发出去了。"
if grep -qF "小明：我晚点到" "$MSG_LOG" 2>/dev/null; then
  echo "  ok   宿主机收到了那条消息"
else
  echo "  FAIL 宿主机没收到消息"; fail=1
fi
echo "== 控制台（宿主机 curl 进虚拟机的 80）"
expect "[console] http://10.0.2.15/"
expect_con() {
  if grep -qF -- "$1" "$CON_LOG"; then echo "  ok   $1"; else echo "  FAIL $1"; fail=1; fi
}
expect_con "nocode=401"
expect_con '"device":"qing"'
expect_con '"name":"light"'
expect_con '[guard] light.set · 灯 → 50% · reversible · agent:qing for user:'
expect_con '"key":"QING_MESSAGE_URL","kind":"secret","label":"消息发到哪","set":true,"value":null'
expect_con '{"ok":true,"restart":true}'
expect_con '"error":"没有这个设置项"'
if [ -n "$DEV" ]; then expect_con '没有摄像头'; else expect_con '要开发者模式'; fi
expect_con '要写 card,dev'
expect_con '"key":"QING_MESSAGE_TO","kind":"text","label":"默认发给谁","set":true,"value":"小明的手机"'
# 板子的配置不写所在地：第一次开机是没设的；QEMU 的配置给了北京
# armv7 没有板子，用的是机型 qemu 的配置
if [ "$OUT" != image/out ] && [ "${ARCH:-}" != armv7 ]; then expect_con '{"place":null}'; else expect_con '"label":"北京"'; fi
expect_con '{"label":"杭州 · 浙江 · 中国","ok":true}'
expect_con '"error":"要地名和经纬度"'
expect "set the home place in the console: 杭州 · 浙江 · 中国"
expect_con '"capability":"flight.*"'
expect_con '"principal":"agent:qing"'
expect_con ' · qing@'
expect_con '"kind":"anthropic"'
expect "灯 → 50%"
expect "清单加了牛奶"
echo "== 触摸：屏上点 A 算人在场（virtio-tablet → evdev）"
# 触摸是 event0 还是 event1 看内核先认到键盘还是触摸：7.3 起 x86 上也是键盘在前（armv7 的 virt 一直是）。
# 小屏自己找有绝对坐标的那个设备，哪个编号都行。
expect_re "touch /dev/input/event[01]"
expect "要用你的航空账户查里程，允许吗"
expect "查了航空里程：23450"
echo "== 真模型的路：anthropic 后端，key 从控制台进状态盘，请求打到宿主机上假的 Claude"
expect_con '"model":"anthropic:claude-haiku-4-5-20251001"'
expect "（假的 Claude）查了后天去上海的航班，3 班。"
if grep -q "claude key=sk-smoke-test-key version=2023-06-01" "$MSG_LOG"; then
  echo "  ok   key 和版本头都传到了"
else
  echo "  FAIL 假 Claude 没收到 key（看 ${MSG_LOG}）"; fail=1
fi
echo "== 日志从控制台也看得到（板子上没串口就靠它）"
expect_con "[init] qinit · PID 1"
expect_con '"kernel":"<'            # 内核日志能读到（环满了之后开头那行会被顶掉）
expect_con "== runtime =="
expect_con "== remote processors =="
expect_con "== deferred drivers (devices_deferred) =="
expect_con "qaudio"                  # 进程表里有音频进程
echo "== 小屏（virtio-gpu，qui 画到 DRM 上）"
expect_re '\[screen\] .*, 1280×800'
if grep -q "lit=[1-9][0-9]\{3,\}" "$CON_LOG"; then
  echo "  ok   截图上有字（$(grep -o 'screen=[^ ]* lit=[0-9]*' "$CON_LOG")）"
else
  echo "  FAIL 截图是黑的或者没截到（$(grep -o 'screen=.*' "$CON_LOG")）"; fail=1
fi
echo "== 四件事（两次确认都是 MCU 按的键）"
expect "灯 → 30%"
expect "blink"
expect "允许吗？按确认键是这一次"
expect "最早一班C A 一三零二"
expect "确认吗？按确认键"
expect "这个得按键才算"
expect "下单了，咖啡"
expect "pressed the key · qing@"
echo "== 回顾：「最近做过」从全文记录里读（docs/adr/0023）"
expect "最近做了："
expect "点了咖啡，35 分钟到；"
echo "== 喇叭：系统的话合成了放出来（第一次开机 QEMU 录下的喇叭）"
# 假模型合成的是 440 Hz，一个字 60 毫秒；按 A 的叮一声是 880 Hz、0.12 秒。数 440 Hz 的有几秒。
# 只有 x86 的镜像验：arm64 的用板子的配置，音箱指着板载声卡，QEMU 里没有；speak 也没绑（板子上还没有合成后端）。
if [ "$OUT" != image/out ]; then echo "  跳过（arm64 用板子的配置，QEMU 里没有音箱）"
elif python3 -I - "$OUT/smoke-said.wav" <<'PY'
import sys, struct, array
# QEMU 被杀时头里的长度是 0，wave 打不开：声道、采样率从头里取，数据从第 44 字节读到底（family-moments 的 display/app/tour.sh 也这么读）
b = open(sys.argv[1], "rb").read()
ch, rate = struct.unpack("<HI", b[22:28])
d = b[44:]
a = array.array("h", d[:len(d) // 2 * 2])
mono = a[::ch]
win = rate // 50
secs = 0.0
for i in range(0, len(mono) - win, win):
    x = mono[i:i + win]
    rms = (sum(v * v for v in x) / win) ** 0.5 / 32768
    zc = sum(1 for j in range(1, win) if (x[j - 1] < 0) != (x[j] < 0)) * 50
    if rms > 0.02 and 700 < zc < 1100:
        secs += 0.02
print(f"  440 Hz 共 {secs:.1f} 秒")
sys.exit(0 if secs >= 2.0 else 1)
PY
then echo "  ok   系统的话有声音"; else echo "  FAIL 系统的话没有声音"; fail=1; fi
echo "== 关机"
expect "the runtime asks to power off"
expect "Power down"
if [ -n "${QING_ESP:-}" ]; then
echo "== 启动分区：这次启动算成功 + 升级写进另一个槽"
expect "boot partition /dev/vdc mounted on /boot/efi"
expect "this start is good: qing-a+2-1.conf → qing-a.conf"
expect_con "清单的签名不对"
[ -n "$DEV" ] || expect_con "包是 0.0.1，不比这台的"
expect_con "升级写好了：2 个文件进了槽 b"
  if ! command -v mdir >/dev/null; then
    echo "  跳过 启动分区里面没看（没有 mtools：brew install mtools）"
  elif mdir -i "$QING_ESP" ::/loader/entries 2>/dev/null | grep -q "qing-b+3.conf" \
     && mdir -i "$QING_ESP" ::/qing/b 2>/dev/null | grep -qi "initramfs" \
     && mtype -i "$QING_ESP" ::/loader/loader.conf 2>/dev/null | grep -q "default qing-\*" \
     && mtype -i "$QING_ESP" "::/loader/entries/qing-b+3.conf" 2>/dev/null | grep -q "^version *2"; then
    echo "  ok   启动分区上有了 qing-b+3.conf（version 2）、/qing/b/ 和 default qing-*"
  else
    echo "  FAIL 启动分区上没看到升级的东西"; mdir -i "$QING_ESP" ::/loader/entries 2>&1 | tail -5; fail=1
  fi
fi
if [ -n "$DEV" ]; then
echo "== 开发者模式：串口上的 shell"
expect "developer mode is on"
expect "developer disk /var/qing/qing-dev.squashfs"
expect "shell (/tools/bin/sh)"
expect "qing-shell-42"
expect "strace -- version"
expect "transcripts-2-ok"
expect "back in QingOS"
if grep -qF "the shell needs developer mode" "$LOG2" && grep -qF "closed the shell on the serial port" "$LOG"; then
  echo "  ok   第二次开机不是开发者模式，/sh 进不去；日志里记着上次进出 shell"
else
  echo "  FAIL 第二次开机 /sh 的回答或者日志不对（看 $LOG、$LOG2）"; fail=1
fi
fi
echo "== 状态盘：重启之后数据还在"
expect "state disk /dev/vdb mounted on /var/qing"
if grep -qF "清单上一样：牛奶" "$LOG2" && grep -qF "state disk /dev/vdb" "$LOG2"; then
  echo "  ok   第二次开机清单里还有第一次加的牛奶"
else
  echo "  FAIL 第二次开机清单没了（看 $LOG2）"; fail=1
fi

echo "== 恢复出厂：第三次开机清掉了人的数据，数据盘还在"
if grep -qF "factory reset: restarting now" "$LOG2" && grep -q "factory reset: removed .*qing.db" "$LOG3" \
   && grep -qF "清单是空的" "$LOG3" && grep -qF "data disk /var/qing/qing-data.squashfs" "$LOG3"; then
  echo "  ok   清单空了，数据盘照样挂上"
else
  echo "  FAIL 恢复出厂不对（看 $LOG2、$LOG3）"; fail=1
fi
echo "== 按天的日志：重启以后还在，恢复出厂清掉"
TODAY=$(date -u +%F)
if grep -qx "$TODAY" "$DAY_LOG" && grep -q "state disk /dev/vdb mounted on" "$DAY_LOG"; then
  echo "  ok   第二次开机控制台读得到 $TODAY 的日志，有第一次开机"
else
  echo "  FAIL 第二次开机没读到按天的日志（看 $DAY_LOG）"; fail=1
fi
# 守门人放行的那几行（docs/adr/0023）也在按天的日志里：第一次开机点的咖啡，重启以后查得到谁按的键。
if grep -q "\[guard\] order.place · 点了咖啡.* pressed the key" "$DAY_LOG"; then
  echo "  ok   按天的日志里有第一次开机守门人放行的咖啡，写着谁按的键"
else
  echo "  FAIL 按天的日志里没有守门人放行咖啡那一行（看 $DAY_LOG）"; fail=1
fi
# 恢复出厂删了日志目录：第三次开机关机前写的只有它自己。
n=$(debugfs -R "cat /log/$TODAY.log" "$QING_STATE" 2>/dev/null | grep -c "state disk /dev/vdb mounted on")
if [ "$n" = 1 ]; then
  echo "  ok   恢复出厂以后日志里只有第三次开机"
else
  echo "  FAIL 恢复出厂以后日志里有 $n 次开机（要 1 次）"; fail=1
fi
echo "== 控制台要重启：运行时自己退出来"
if grep -qF "the runtime asks to restart" "$LOG3"; then
  echo "  ok   qinit 收到了重启"
else
  echo "  FAIL 控制台要了重启，运行时没退出（看 $LOG3）"; fail=1
fi

if [ "$fail" = 0 ]; then
  echo "== 全部通过"
  [ -n "${KEEP:-}" ] || rm -f "$LOG" "$LOG2" "$LOG3" "$DAY_LOG" "$MCU_LOG" "$CON_LOG" "$MSG_LOG" "$QING_STATE" "${QING_ESP:-}"
else
  echo "== 有失败，串口记录在 $LOG" >&2
fi
exit $fail
