#!/usr/bin/env bash
# 工作区（ADR 0054）在 QEMU 里的验收。镜像的内核要带 Landlock 和 seccomp，产品配置要写了 [workspace]。三次开机：
#   一、开发者模式的 shell 里跑工作区的那组测试（和开发机、容器里的是同一组；这里是 root，隔离是真的）。
#   二、不开开发者模式：让假的 Claude 调 qing.run。用的是镜像自己的工具盘。看输出、守门人的日志、文件留在状态盘上。
#   三、内核命令行关掉 Landlock（lsm=lockdown）：隔离做不成，命令不跑。
#
#   PRODUCT=workspace ARCH=arm64 image/docker/build.sh   # 先出带工作区的镜像
#   image/workspace-test.sh                              # arm64，Mac 上约三分钟
#   ARCH=riscv64 image/workspace-test.sh                 # 先 PRODUCT=workspace ARCH=riscv64 image/docker/build.sh；纯模拟，慢
set -uo pipefail
cd "$(dirname "$0")/.."
[ "$(uname -s)" = Darwin ] && export PATH="/opt/homebrew/opt/e2fsprogs/sbin:$PATH"
ARCH=${ARCH:-arm64}
case "$ARCH" in
  arm64)   OUT=${QING_OUT:-image/out/unoq};      TARGET=aarch64-unknown-linux-musl;   SLOW=1 ;;
  riscv64) OUT=${QING_OUT:-image/out/musepipro}; TARGET=riscv64gc-unknown-linux-musl; SLOW=8 ;;
  *) echo "ARCH 写 arm64 或 riscv64" >&2; exit 2 ;;
esac
grep -q '^\[workspace\]' "$OUT/rootfs/etc/qing.toml" 2>/dev/null || { echo "$OUT 的镜像没有 [workspace]：先 PRODUCT=workspace ARCH=$ARCH image/docker/build.sh"; exit 2; }
[ -x "$OUT/rootfs/tools/bin/sh" ] || { echo "$OUT 的镜像里没有工具盘（/tools/bin/sh）"; exit 2; }
N=0   # 每次开机一份串口记录：workspace-1.log、-2、-3
LOG=$OUT/workspace-0.log
FIFO=$OUT/workspace.fifo
STATE=$OUT/workspace-state.img
PORT=8767
WEB=; Q=
trap 'kill $WEB $Q 2>/dev/null; rm -f "$FIFO" "$STATE"' EXIT

echo "== 编工作区的那组测试（${TARGET}，在容器里）"
TAG=qing-build:$(cat image/docker/Dockerfile image/docker/musl-cc.sh | shasum | cut -c1-12)
GITDIR=$(git rev-parse --path-format=absolute --git-common-dir)
BIN=$(docker run --rm -v "$PWD:$PWD" -v "$GITDIR:$GITDIR:ro" -w "$PWD" -e CARGO_TARGET_DIR="$PWD/target-linux" "$TAG" bash -c '
  git config --global --add safe.directory "*"
  cp Cargo.lock /tmp/Cargo.lock
  # riscv64 要打过补丁的 libc，和 image/build.sh 一样（image/rv64-libc/README.md）。
  X=(); [ '"$ARCH"' != riscv64 ] || X=(--config "patch.crates-io.libc.path=\"$(image/rv64-libc/prepare.sh image/out/rv64-libc)\"")
  cargo test --release --quiet -p qmcp --lib --no-run --target '"$TARGET"' "${X[@]}" --message-format=json 2>/dev/null \
    | python3 -c "import json,sys
for l in sys.stdin:
    try: m = json.loads(l)
    except ValueError: continue
    if m.get(\"executable\") and m.get(\"profile\", {}).get(\"test\"): print(m[\"executable\"])"
  cp /tmp/Cargo.lock Cargo.lock' | tail -1)
[ -f "$BIN" ] || { echo "测试没编出来"; exit 1; }

fail=
check() { local what=$1; shift; if "$@"; then echo "  ok   $what"; else echo "  FAIL $what"; fail=1; fi; }
clean() { sed 's/\x1b\[[0-9;]*m//g' "$LOG" 2>/dev/null | tr -d '\r'; }
wait_for() { for _ in $(seq $(($2 * SLOW))); do clean | grep -q -- "$1" && return 0; sleep 1; done; return 1; }
has() { clean | grep -q -- "$1"; }
state() {  # 新的状态盘，里面放上给的文件
  local d; d=$(mktemp -d); for f in "$@"; do cp "$f" "$d/"; done
  rm -f "$STATE"; truncate -s 300M "$STATE"; mkfs.ext4 -q -F -L qing-state -d "$d" "$STATE"; rm -rf "$d"
}
boot() {  # 开一次机，等到能说话。$1 是给 run.sh 的环境变量
  N=$((N + 1)); LOG=$OUT/workspace-$N.log
  rm -f "$FIFO" "$OUT/monitor.sock" "$OUT/qmp.sock"; mkfifo "$FIFO"
  ( env $1 QING_STATE=$STATE QING_CONSOLE_PORT=8081 ARCH=$ARCH image/run.sh < "$FIFO" > "$LOG" 2>&1 ) & Q=$!
  exec 3>"$FIFO"
  wait_for "type a sentence" 150
}
halt() { printf '/quit\n' >&3; sleep 3; kill $Q 2>/dev/null; wait $Q 2>/dev/null; exec 3>&-; }
CON=http://127.0.0.1:8081
api() { curl -s -m 20 -H "X-Qing-Code: $CODE" "$@"; }
claude() {  # 控制台里把模型换成宿主机上假的 Claude
  CODE=$(clean | grep -ao 'password [0-9]\{6\}' | head -1 | cut -d' ' -f2)
  api -X POST -d "{\"backend\":\"anthropic\",\"model\":\"claude-haiku-4-5-20251001\",\"base_url\":\"http://10.0.2.2:$PORT/anthropic\",\"key\":\"sk-workspace-test\"}" "$CON/api/model" >/dev/null
}
say() { api -X POST --data-binary "$(python3 -c 'import json,sys; print(json.dumps({"text": sys.argv[1]}))' "$1")" "$CON/api/say" >/dev/null; }

echo "== 一、同一组测试，在设备上跑"
# 开发盘只有 arm64 的。没有它，shell 用镜像自己的工具盘（也在 /tools）。
DEVDISK=$OUT/qing-dev.squashfs; [ -f "$DEVDISK" ] || DEVDISK=
state $DEVDISK "$BIN"
check "开机（开发者模式）" boot QING_DEV=1
printf '/sh\n' >&3; sleep 2
printf 'mkdir -p /var/qing/tmp; chmod 1777 /var/qing/tmp; cd /var/qing\n' >&3
printf 'QING_WS_TOOLS=/tools:/proc TMPDIR=/var/qing/tmp ./%s workspace:: --test-threads=1; echo ws-tests-exit-$?\n' "$(basename "$BIN")" >&3
check "测试跑完" wait_for "ws-tests-exit-[0-9]" 120
check "八个都过" has "test result: ok. 8 passed"
check "隔离的那个没有跳过" test -z "$(clean | grep '不是 root')"
printf 'exit\n' >&3
check "exit 回到擎" wait_for "back in QingOS" 10
halt

python3 image/fakeweb.py $PORT >/dev/null 2>&1 & WEB=$!

echo "== 二、镜像自己的工具盘：假的 Claude 调 qing.run"
state
check "开机（不开开发者模式）" boot ""
claude
# 一行输出四个数：文件里的 42、用户号、外面一个文件读到的字节数、外面一个目录列出的行数。后两个要是 0。
say '跑一下：echo $((6*7)) > a.txt; echo $(cat a.txt) $(id -u) $(cat /etc/qing.toml | wc -c) $(ls /var/qing | wc -l)'
check "命令跑了，输出交回模型" wait_for "输出 42 " 30
check "换了用户；外面的文件读不了，目录列不了" has "输出 42 1030 0 0。"
api "$CON/api/syslog?format=text&n=0" > "$OUT/workspace-syslog.txt"
check "守门人记了一行" grep -q '\[guard\].*qing.run' "$OUT/workspace-syslog.txt"
halt
check "文件留在状态盘的工作区里" test "$(debugfs -R 'cat /workspace/a.txt' "$STATE" 2>/dev/null)" = 42

echo "== 三、内核没有 Landlock：不跑"
state
check "开机（lsm=lockdown）" boot "QING_APPEND=lsm=lockdown"
claude
say '跑一下：echo ran > b.txt'
check "报内核没有 Landlock" wait_for "the kernel has no Landlock" 30
halt
check "命令没有跑" test -z "$(debugfs -R 'cat /workspace/b.txt' "$STATE" 2>/dev/null)"

if [ -z "$fail" ]; then echo "== 工作区在 $ARCH 的 QEMU 里验过了"; else echo "== 有一步没过，看 $OUT/workspace-*.log"; exit 1; fi
