#!/bin/sh
# 在 QEMU 里用和厂商同版本的 U-Boot（2018.07）跑 boot.cmd 选槽的几种情况。板子没到也能验（ADR 0060）。
#   image/board/cubiea7z/boot-test/run-tests.sh            # 第一次先在容器里编 U-Boot，约五分钟
# 槽里是假文件，booti 必然失败、reset：每开一次就用掉一次，正好验次数和换槽。
# 有 image/out/cubiea7z/qing-cubiea7z.img 时，最后再开一次真的卡镜像（起到内核为止，A733 的内核在 QEMU 里跑不起来）。
set -u
HERE=$(cd "$(dirname "$0")" && pwd); cd "$HERE"
CMD=$HERE/../boot.cmd; D=$HERE/out/t.img; N=0; fail=
for size in "" 0x20000; do
  [ -s "out$size/u-boot.bin" ] && continue
  echo "== 编 U-Boot 2018.07（环境 ${size:-0x10000}）"
  docker build -q -t qing-uboot2018 . >/dev/null || exit 1
  docker run --rm -e ENV_SIZE=$size -v "$HERE:/w" qing-uboot2018 sh /w/build-uboot.sh || exit 1
done
mkdir -p out/logs
boot() {
  N=$((N + 1)); ./boot1.sh "$D" "$UB" "out/logs/$N.txt"
  said=$(tr -d '\r' < "out/logs/$N.txt" | grep -E '^qing:' | tr '\n' '|')
  env=$(python3 -I envtool.py get "$D")
  echo "  开 $N：$said"
  echo "        $env"
}
check() { if echo "$said" | grep -q -- "$1"; then echo "  ok   $2"; else echo "  FAIL $2"; fail=1; fi; }
for UB in out/u-boot.bin out0x20000/u-boot.bin; do
  echo "== $UB"
  echo "-- 新卡：两份都没有"
  sh mkdisk.sh "$D" "$CMD"
  boot; check "两份环境都读不出来" "新卡用默认值"; check "起槽 a（BOOT_ORDER=a b a 剩 2 b 剩 3）" "第一次起 a"
  boot; check "起槽 a（BOOT_ORDER=a b a 剩 1 b 剩 3）" "第二次读到了上一次写的"
  boot; check "a 剩 0 b 剩 3" "第三次"
  boot; check "起槽 b（BOOT_ORDER=a b a 剩 0 b 剩 2）" "a 用完了换 b"
  boot; boot; boot; check "两个槽的次数都用完了" "都用完了重置"
  echo "-- 新写的那份坏了（写到一半断电）：用旧的那份"
  sh mkdisk.sh "$D" "$CMD"; boot; boot          # A 是 seq 0（a 剩 2），B 是 seq 1（a 剩 1）
  python3 -I envtool.py bad "$D" b; boot; check "a 剩 1 b 剩 3" "B 坏了用 A，接着从 a 剩 2 减"
  echo "-- 两份都坏了"
  python3 -I envtool.py bad "$D" a; python3 -I envtool.py bad "$D" b; boot; check "两份环境都读不出来" "用默认值"
  echo "-- qbootenv 那样写：B 的 seq 比 A 大一，BOOT_ORDER=b a，a 剩 0，b 剩 3"
  python3 -I envtool.py put "$D" a "BOOT_ORDER=a b" BOOT_a_LEFT=2 BOOT_b_LEFT=3 FDT_FILE=qing-cubie-a7z.dtb QING_SEQ=2
  python3 -I envtool.py put "$D" b "BOOT_ORDER=b a" BOOT_a_LEFT=0 BOOT_b_LEFT=3 FDT_FILE=qing-cubie-a7z.dtb QING_SEQ=0
  boot; check "起槽 b（BOOT_ORDER=b a a 剩 0 b 剩 2）" "2 到 0 也认得 B 是新的"
  echo "-- A 比 B 新（seq 1 和 0）：用 A"
  python3 -I envtool.py put "$D" a "BOOT_ORDER=a b" BOOT_a_LEFT=3 BOOT_b_LEFT=1 FDT_FILE=x.dtb QING_SEQ=1
  python3 -I envtool.py put "$D" b "BOOT_ORDER=b a" BOOT_a_LEFT=0 BOOT_b_LEFT=3 FDT_FILE=x.dtb QING_SEQ=0
  boot; check "起槽 a（BOOT_ORDER=a b a 剩 2 b 剩 1）" "A 新用 A"
  python3 -I envtool.py get "$D" | grep -q "b: 0x[0-9a-f]* {.*'FDT_FILE': 'x.dtb'.*'QING_SEQ': '2'" && echo "  ok   写进了 B，FDT_FILE 留着，seq 是 2" || { echo "  FAIL 写的不是 B"; fail=1; }
done
REAL=$HERE/../../../out/cubiea7z/qing-cubiea7z.img
if [ -f "$REAL" ]; then
  echo "== 真的卡镜像（mk-sd.sh 出的）：boot.scr 找得到、读得到槽 a 的三个文件、写出 A 份"
  cp "$REAL" "$D"; UB=out/u-boot.bin
  N=$((N + 1)); ./boot1.sh "$D" "$UB" "out/logs/$N.txt"
  said=$(tr -d '\r' < "out/logs/$N.txt" | grep -E '^qing:|Starting kernel' | tr '\n' '|')
  echo "  开 $N：$said"
  check "Starting kernel" "起到了内核"
  python3 -I envtool.py get "$D" | grep -q "a: 0x[0-9a-f]* {.*'FDT_FILE': 'qing-cubie-a7z.dtb'" && echo "  ok   A 份写对了" || { echo "  FAIL A 份没写对"; fail=1; }
  rm -f "$D"
fi
[ -z "$fail" ] && echo "== boot.cmd 都对" || { echo "== 有没过的，日志在 out/logs"; exit 1; }
