#!/usr/bin/env bash
# 码客龙 Long Mini 上装 QingOS 的产品：Mac 上一条命令（ADR 0059）。出厂系统（Bianbu）留着。
#
#   curl -fsSL <发布地址>/install.sh | bash             装最新的稳定版
#   curl -fsSL <发布地址>/install.sh | bash -s factory  以后开机开出厂系统
#   curl -fsSL <发布地址>/install.sh | bash -s qing     以后开机开 QingOS
#   curl -fsSL <发布地址>/install.sh | bash -s status   看现在是哪样
#
# 要的：板子开着出厂系统，USB-C 接到 Mac；Mac 上有 adb（brew install android-platform-tools）和 python3。
# 做的事：从发布地址取签过名的清单，验签名，下文件，验 sha256；经 adb 放进出厂系统的 /boot/qing/a/，
# 加一个启动的钩子（原来的 env_k1-x.txt 备份在旁边），重启。写的只有 /boot/qing/ 和 /boot/env_k1-x.txt。
# QingOS 的数据（设置、记忆、Wi-Fi、模型 key）在 /boot/qing-log/，重装不动它。
# 回出厂系统：按住机身的返回键上电（这一次）；或者在 QingOS 的串口上 /factory（以后都开出厂系统）。
#
# 下面四个由产品的 release.sh 填（这个文件在 qingos 里是模板）。
URL="@URL@"
MACHINE="@MACHINE@"
PUBKEY="@PUBKEY@"
SCR_B64="@SCR@"
CHANNEL=${CHANNEL:-stable}
set -euo pipefail

say() { printf '%s\n' "$*"; }
die() { printf '装不了：%s\n' "$*" >&2; exit 1; }
B=/boot; Q=/boot/qing; ENV=/boot/env_k1-x.txt
FILES="Image initramfs.cpio.gz k1-musepi-pro.dtb"
HOOK='qing_hook=if load mmc ${boot_devnum}:${bootfs_part} ${scriptaddr} qing/qing.scr; then source ${scriptaddr}; fi
bootcmd=run qing_hook; run autoboot'

command -v adb >/dev/null || die "Mac 上没有 adb：先 brew install android-platform-tools"
command -v python3 >/dev/null || die "Mac 上没有 python3：先 xcode-select --install"
case "$URL$PUBKEY" in *@*) die "这是 qingos 里的模板，要用产品发布的 install.sh";; esac

# 在出厂系统里跑一段 shell。adb 不带回退出码：后面打一个标记，拆出来当返回值。
dev() {
  local o
  o=$(adb exec-out "( $1
); echo QING_RC=\$?") || return 1
  [[ $o == *QING_RC=* ]] || die "adb 没跑完：$1"
  printf '%s' "${o%QING_RC=*}"
  return "${o##*QING_RC=}"
}
need_device() {
  local n; n=$(adb devices | grep -c 'device$' || true)
  [ "$n" = 1 ] || die "要看到正好一台板子（现在 $n 台）。板子开着出厂系统、USB-C 接到 Mac 了吗？"
  adb root >/dev/null 2>&1 || true; adb wait-for-device
  [ "$(dev "tr -d '\\0' < /proc/device-tree/model")" = "spacemit k1-x MUSE-Pi-Pro board" ] ||
    die "这不是码客龙的出厂系统（板名不对）。开着 QingOS 时没有 adb：按住返回键上电，进出厂系统再装"
  dev "grep -q ' /boot ' /proc/mounts && test -f $ENV" || die "出厂系统里没有 $ENV"
}
# 先写到旁边再改名：断电时不会留下半个文件。
put() { adb push "$1" /tmp/qing-put >/dev/null; dev "cp /tmp/qing-put $2.new && sync && mv $2.new $2 && sync && rm /tmp/qing-put"; }
put_text() { dev "printf '%s' '$1' > $2.new && sync && mv $2.new $2 && sync"; }
sha() { shasum -a 256 "$1" | cut -d' ' -f1; }
ask() { local a; printf '%s [y/N] ' "$1"; read -r a </dev/tty || a=; [ "$a" = y ] || [ "$a" = Y ]; }

status() {
  need_device
  dev "grep -q '^qing_hook=' $ENV" && say "钩子：有" || say "钩子：没有"
  dev "echo \"装的槽：\$(cd $Q 2>/dev/null && ls -d a b 2>/dev/null | tr '\\n' ' ')\"; echo \"好的槽：\$(cat $Q/good 2>/dev/null || echo 没有)\"; echo \"开机：\$(cat $Q/mode 2>/dev/null || echo 没有)（1 开 QingOS，别的开出厂系统）\"; df -m /boot | tail -1"
}
set_mode() {
  need_device
  dev "test -f $Q/qing.scr" || die "还没装"
  put_text "$1" "$Q/mode"
}

# 验清单的签名：Ed25519（RFC 8032），纯 Python，不靠别的库。参数：公钥（base64）、清单、签名（base64）。
VERIFY='
import base64, hashlib, sys
p = 2**255 - 19; q = 2**252 + 27742317777372353535851937790883648493
inv = lambda x: pow(x, p - 2, p)
d = -121665 * inv(121666) % p; I = pow(2, (p - 1) // 4, p)
def xrec(y, s):
    xx = (y * y - 1) * inv(d * y * y + 1) % p; x = pow(xx, (p + 3) // 8, p)
    if (x * x - xx) % p: x = x * I % p
    if (x * x - xx) % p: raise ValueError
    return p - x if x & 1 != s else x
def dec(b):
    y = int.from_bytes(b, "little"); s = y >> 255; y &= (1 << 255) - 1
    if y >= p: raise ValueError
    x = xrec(y, s); return (x, y, 1, x * y % p)
def add(P, Q):
    A = (P[1] - P[0]) * (Q[1] - Q[0]) % p; B = (P[1] + P[0]) * (Q[1] + Q[0]) % p
    C = 2 * P[3] * Q[3] * d % p; D = 2 * P[2] * Q[2] % p; E, F, G, H = B - A, D - C, D + C, B + A
    return (E * F % p, G * H % p, F * G % p, E * H % p)
def mul(s, P):
    R = (0, 1, 1, 0)
    while s:
        if s & 1: R = add(R, P)
        P = add(P, P); s >>= 1
    return R
def enc(P):
    zi = inv(P[2]); x, y = P[0] * zi % p, P[1] * zi % p
    return (y | (x & 1) << 255).to_bytes(32, "little")
By = 4 * inv(5) % p; Bp = (xrec(By, 0), By, 1, xrec(By, 0) * By % p)
key, msg, sig = base64.b64decode(sys.argv[1]), open(sys.argv[2], "rb").read(), base64.b64decode(open(sys.argv[3]).read().strip())
try:
    A = dec(key); R = sig[:32]; S = int.from_bytes(sig[32:], "little")
    if len(sig) != 64 or S >= q: raise ValueError
    h = int.from_bytes(hashlib.sha512(R + key + msg).digest(), "little") % q
    ok = enc(mul(S, Bp)) == enc(add(dec(R), mul(h, A)))
except ValueError:
    ok = False
sys.exit(0 if ok else 1)
'

install() {
  need_device
  t=$(mktemp -d); trap 'rm -rf "$t"' EXIT
  say "取 $CHANNEL 版的清单"
  curl -fsSL "$URL/$MACHINE/$CHANNEL.json" -o "$t/m.json" || die "取不到 $URL/$MACHINE/$CHANNEL.json"
  curl -fsSL "$URL/$MACHINE/$CHANNEL.json.sig" -o "$t/m.sig" || die "取不到清单的签名"
  python3 -I -c "$VERIFY" "$PUBKEY" "$t/m.json" "$t/m.sig" || die "清单的签名不对：不是我们签的，或者被改过"
  # 清单里的文件：名字、路径、sha256、大小，一行一个。
  python3 -I -c '
import json, sys
m = json.load(open(sys.argv[1]))
assert m["machine"] == sys.argv[2], "清单不是给这个机型的"
print(m["product"], m["version"])
for f in m["files"]:
    assert "/" not in f["name"] and f["name"] not in ("", ".", "..")
    print(f["name"], f["path"], f["sha256"], f["size"])
' "$t/m.json" "$MACHINE" > "$t/list" || die "清单读不懂"
  local product version; read -r product version < "$t/list"
  say "要装 $product $version"
  local name path want size
  while read -r name path want size; do
    say "  下 ${name}（$((size / 1048576)) MiB）"
    curl -fsSL "$URL/$path" -o "$t/$name" || die "下不了 $name"
    [ "$(sha "$t/$name")" = "$want" ] || die "$name 校验不对"
  done < <(tail -n +2 "$t/list")
  local f; for f in $FILES; do [ -f "$t/$f" ] || die "清单里没有 $f"; done
  printf '%s' "$SCR_B64" | base64 -d > "$t/qing.scr"

  if dev "test -d $Q/a -o -d $Q/b -o -f $Q/Image"; then
    ask "板子上已经装过 QingOS。重装只换系统，数据（设置、记忆、Wi-Fi、模型 key）留着。重装吗？" || die "没重装"
  fi
  # 空间：新文件加 16 MiB 余量。
  local need=16 free
  while read -r name path want size; do need=$((need + size / 1048576 + 1)); done < <(tail -n +2 "$t/list")
  dev "rm -rf $Q/a $Q/b $Q/next $Q/Image $Q/initramfs.cpio.gz $Q/k1-musepi-pro.dtb"
  free=$(dev "df -m $B | tail -1 | tr -s ' ' | cut -d' ' -f4")
  [ "$free" -ge "$need" ] || die "/boot 只剩 $free MiB，要 $need MiB"
  dev "mkdir -p $Q/a"
  # 清单里的都放进槽：内核、initramfs、设备树，还有数据盘（字体，qing-data.squashfs）。
  while read -r name path want size; do
    say "  写 $name"
    put "$t/$name" "$Q/a/$name"
    [ "$(dev "sha256sum $Q/a/$name | cut -d' ' -f1")" = "$want" ] || die "$Q/a/$name 写进去的和下的不一样"
  done < <(tail -n +2 "$t/list")
  put "$t/qing.scr" "$Q/qing.scr"
  put_text a "$Q/good"
  # 钩子最后加：文件都在了才让 U-Boot 看到。
  if ! dev "grep -q '^qing_hook=' $ENV"; then
    dev "cat $ENV" > "$t/env.factory"
    [ -s "$t/env.factory" ] || die "读不到 $ENV"
    mkdir -p "$HOME/.qing" && cp "$t/env.factory" "$HOME/.qing/env_k1-x.txt.factory"
    dev "test -f $ENV.qing-orig || cp $ENV $ENV.qing-orig"
    { cat "$t/env.factory"; [ -z "$(tail -c1 "$t/env.factory")" ] || echo; printf '%s\n' "$HOOK"; } > "$t/env.hook"
    put "$t/env.hook" "$ENV"
    dev "chmod 644 $ENV"
    cmp -s <(dev "cat $ENV") "$t/env.hook" || die "钩子写进去的和要写的不一样"
  fi
  put_text 1 "$Q/mode"
  say "装好了：$product ${version}。现在重启进 QingOS"
  adb reboot
  say "屏上没配 Wi-Fi 时会开配网热点：手机连上它，照屏上写的打开网页，设 Wi-Fi，再在设置里填模型的 key。"
}

case "${1:-install}" in
  install) install ;;
  qing) set_mode 1; say "以后开机开 QingOS。现在重启：adb reboot" ;;
  factory) set_mode 0; say "以后开机开出厂系统" ;;
  status) status ;;
  *) sed -n '2,16p' "$0" 2>/dev/null | sed 's/^# \{0,1\}//'; exit 1 ;;
esac
