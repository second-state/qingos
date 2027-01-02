#!/bin/bash
# 在真机上检查 VibePlay 的断电睡。在 Mac 上跑，Mac 和掌机连同一个 Wi-Fi：
#   bash power-off-sleep-check.sh 掌机的IP
# 地址不写就用环境变量 QING_HOST，也没有就问你。
# 先让掌机自己睡醒 3 次（不断电），过了再真断电一次，这次要你按电源键。
# 过了会问要不要打开「合盖 30 分钟后断电睡」。要 VibePlay 1.0.42 或更新，开发者模式开着。
# 开头和结尾各存一次掌机的日志，在 ~/vibeplay-sleep/ 下带时间的目录里。
set -u
HOST=${1:-${QING_HOST:-}}
if [ -z "$HOST" ]; then
  printf '掌机的 IP（控制台的地址里有）：'
  IFS= read -r HOST || HOST=''
  [ -n "$HOST" ] || { echo; echo "没有地址，停下。"; exit 2; }
fi
case $HOST in http://*) BASE=${HOST%/} ;; *) BASE=http://$HOST ;; esac
EVERY=${EVERY:-3}            # 隔几秒看一次
TEST_WAIT=${TEST_WAIT:-600}  # 自己睡醒 3 次最多等多久
ON_WAIT=${ON_WAIT:-900}      # 真断电最多等多久
CODE='' BODY='' HTTP='' BOOT='' OLD=''
LOGS=$HOME/vibeplay-sleep/$(date +%Y%m%d-%H%M%S)
DAYS="$(date -u -v-1d +%Y-%m-%d) $(date -u +%Y-%m-%d)"  # 掌机按 UTC 分天：昨天和今天

# 口令从标准输入给 curl：不出现在进程的参数里。
call() { # 方法 路径 [内容]
  BODY=$(printf 'header = "X-Qing-Code: %s"\n' "$CODE" |
    curl -sS -K - -m 10 -w '\n%{http_code}' -X "$1" -H 'Content-Type: application/json' ${3:+-d "$3"} "${BASE}$2" 2>/dev/null) || { HTTP=000; BODY=''; return 1; }
  HTTP=${BODY##*$'\n'}
  BODY=${BODY%$'\n'*}
  [ "$HTTP" = 200 ]
}

# 取一样东西，没有是空的。field check state 取 check 里的 state。
field() {
  printf '%s' "$BODY" | /usr/bin/osascript -l JavaScript -e '
    ObjC.import("Foundation");
    function run(argv) {
      const d = $.NSFileHandle.fileHandleWithStandardInput.readDataToEndOfFile;
      let v;
      try { v = JSON.parse(ObjC.unwrap($.NSString.alloc.initWithDataEncoding(d, $.NSUTF8StringEncoding))); } catch (e) { return ""; }
      for (const k of argv) v = v === null || v === undefined ? undefined : v[k];
      return v === null || v === undefined ? "" : String(v);
    }' "$@"
}

# 存掌机的日志，取不到不影响检查。万一日志里有口令，存以前盖掉。
save_logs() { # before 或 after
  local dir=$LOGS/$1 day got=0
  call GET /api/state || { echo "没取到掌机的日志（现在连不上），不影响检查。"; return 0; }
  (umask 077 && mkdir -p "$dir") 2>/dev/null || { echo "建不了 ${dir}，没存日志。"; return 0; }
  for day in $DAYS; do save_log "day=$day" "$dir/$day.log" && got=$((got + 1)); done
  # 按天的日志一分钟才写一次，最后这一分钟和内核的话在这份里。
  save_log format=text "$dir/now.log" && got=$((got + 1))
  if [ $got = 0 ]; then
    echo "没取到掌机的日志，不影响检查。"
  else
    echo "掌机的日志存在 ${dir}（${got} 份）"
  fi
}

save_log() ( # 查询 文件。n=0 是全部，不分页
  umask 077
  set -o pipefail
  printf 'header = "X-Qing-Code: %s"\n' "$CODE" |
    curl -fsS -K - --connect-timeout 5 -m 60 "${BASE}/api/syslog?$1&n=0" 2>/dev/null |
    LC_ALL=C sed -f <(printf 's/%s/******/g\n' "$CODE") >"$2" || { rm -f "$2"; return 1; }
  # 那一天没有日志时，掌机回一句 (no log for …)。
  ! head -c 12 "$2" | grep -q '^(no log for ' || { rm -f "$2"; return 1; }
)

ask_code() {
  local n
  for n in 1 2 3; do
    printf '%s' "$1"
    IFS= read -r -s CODE || { echo; echo "没有输入，停下。"; exit 1; }
    echo
    CODE=$(printf '%s' "$CODE" | tr -cd '0-9')
    call GET /api/state && return 0
    case $HTTP in
      401) echo "口令不对。" ;;
      000) echo "连不上 ${BASE}。掌机醒着吗？和 Mac 在同一个 Wi-Fi 吗？"; exit 1 ;;
      *) echo "掌机回了 ${HTTP}，停下。"; exit 1 ;;
    esac
  done
  echo "错了三次，停下。"
  exit 1
}

fail() {
  echo
  echo "没过：$1"
  [ -z "$BODY" ] || { echo "把下面这几行发给 Claude："; echo "$BODY"; }
  echo "这次没有打开断电睡。"
  exit 1
}

# 等这一轮有结果。掌机睡着时连不上，是正常的。
wait_result() { # 模式 次数 最多等几秒
  local mode=$1 times=$2 end=$((SECONDS + $3)) state n last=0 told=0
  while [ $SECONDS -lt $end ]; do
    sleep "$EVERY"
    if ! call GET /api/debug/suspend; then
      if [ "$HTTP" = 401 ]; then
        echo
        ask_code "掌机重启过，口令变了。输掌机屏上的新口令："
        call GET /api/debug/suspend || true
        fail "没醒过来，掌机重新开了机。停在 $(field last_step)"
      fi
      [ "$HTTP" = 000 ] || fail "掌机回了 ${HTTP}"
      OLD=''
      if [ "$mode" = on ] && [ $told = 0 ]; then
        told=1
        echo
        echo ">>> 掌机去睡了。屏黑、灯灭以后，等 1 分钟，再按一下电源键。别长按。"
        echo ">>> 按了没反应，等 20 秒再看：醒不过来时它会自己重启。"
      fi
      continue
    fi
    [ "$(field boot)" = "$BOOT" ] || fail "没醒过来，掌机重新开了机。停在 $(field last_step)"
    # 上一次检查留下的结果不算。
    [ "$BODY" != "$OLD" ] || continue
    OLD=''
    [ "$(field check boot)" = "$BOOT" ] && [ "$(field check mode)" = "$mode" ] || continue
    state=$(field check state) n=$(field check n)
    case $state in
      asleep) ;;
      ok)
        [ "$n" != "$last" ] || continue
        last=$n
        [ "$(field check last_sleep)" = power-off ] || fail "走的是平常那种睡，没有试到断电的路"
        [ "$(field check bad_pages)" = 0 ] && [ "$(field check mib)" -gt 0 ] || fail "内存没有对上"
        echo "  第 ${n} 次过了：内存 $(field check mib) MB 一点没变，睡了 $(field check secs) 秒"
        [ "$n" -lt "$times" ] || return 0 ;;
      memory_changed) fail "醒来以后内存坏了 $(field check bad_pages) 页" ;;
      stayed_on) fail "没断成电，走的是平常那种睡" ;;
      refused) fail "固件没答应：$(field check error)" ;;
      suspend_failed) fail "内核没睡下去" ;;
      *) fail "掌机回了不认得的结果：${state}" ;;
    esac
  done
  BODY=''
  fail "等太久了。看掌机的屏：黑着就按一下电源键；还是没反应，长按 10 秒关机，再开机"
}

start() { # 内容
  call GET /api/debug/suspend || fail "读不到检查的结果（${HTTP}）"
  BOOT=$(field boot)
  OLD=$BODY
  call POST /api/debug/suspend "$1" || fail "掌机没收下（${HTTP}）"
  [ "$(field ok)" = true ] || fail "$(field error)"
}

ask_code "掌机屏上的控制台口令（输的时候不显示）："
echo "连上了：VibePlay $(field product_version)"
DEV=$(field dev)
save_logs before
# 过没过都存结尾那次；退出码不变。
trap 'rc=$?; trap - EXIT; echo; save_logs after; exit $rc' EXIT
trap 'exit 130' INT TERM
[ "$DEV" = true ] || {
  echo "开发者模式没开。先在浏览器里打开 ${BASE} ，输开发者口令，再在掌机屏上按「开启」。掌机重启以后再跑一次。"
  exit 1
}
call GET /api/debug/suspend || {
  echo "这一版没有断电睡的检查（${HTTP}）。先升到 VibePlay 1.0.42。"
  exit 1
}
why=$(field not_ready)
[ -z "$why" ] || {
  case $why in
    *unsupported*) fail "开机固件还是旧的。刚升级的话：充着电，连上能升级的网（家里不行就用手机热点），开着盖等 10 分钟，再重启一次。固件在新版本确认以后才写，没写就重启没有用" ;;
    *) fail "现在不能断电睡：${why}（刚升级的话，重启一次掌机再来）" ;;
  esac
}

echo
echo "开始以前：退出游戏，拔掉充电线，盖子一直开着。"
printf '好了按回车：'
read -r _ || exit 1

echo
echo "第一步：掌机自己睡、自己醒，3 次。屏会黑，不用碰它。大约 3 分钟。"
start '{"power_off":"test","times":3,"awake":20}'
wait_result test 3 "$TEST_WAIT"

echo
echo "第二步：真断电。等一下屏会黑。"
start '{"power_off":"on"}'
wait_result on 1 "$ON_WAIT"

echo
echo "都过了。再看一眼掌机：画面、声音、按键、Wi-Fi 正常吗？"
echo "打开以后，合盖 30 分钟内开盖就醒；再久要按一下电源键才醒。"
printf '都正常，要打开「合盖 30 分钟后断电睡」吗？输 y 打开，别的不打开：'
read -r yes || yes=''
case $yes in
  y | Y)
    call POST /api/debug/suspend '{"lid_power_off":30}' && [ "$(field ok)" = true ] || fail "没打开成"
    call GET /api/debug/suspend && [ "$(field after_minutes)" = 30 ] || fail "写了，但读回来不对"
    echo "打开了。" ;;
  *) echo "没打开。以后想开，再跑一次。" ;;
esac
