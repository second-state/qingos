#!/usr/bin/env bash
# 做一个能开机的镜像：内核 + qinit + qing。不用通用发行版，没有 shell。
#
#   image/build.sh                 # x86_64，在 QEMU 里跑
#   ARCH=arm64 image/build.sh      # 板子（Arduino UNO Q）：要 rustup target add aarch64-unknown-linux-musl、
#                                  # gcc-aarch64-linux-gnu（链接）和 musl 的 C 编译器（见 image/docker/Dockerfile）；产物在 image/out/unoq/
#   PRODUCT=family-display image/build.sh   # 出一个产品的镜像：机型的配置后面接上 image/product/<产品>/qing.toml
#   MACHINE=vibeduck ARCH=arm64 image/build.sh   # 板子上的别的机型（小黄鸭，没屏）
#
# ARCH 选板子和机型（docs/adr/0020）：不写是机型 qemu，arm64 是 UNO Q 上的机型桌屏（desk）。MACHINE 换机型。
#
# 产物在 image/out/：vmlinuz、initramfs.cpio.gz（板子：Image、qrb2210-arduino-imola.dtb、initramfs.cpio.gz）

set -euo pipefail
cd "$(dirname "$0")/.."

if [ "${ARCH:-}" = arm64 ]; then
  TARGET=aarch64-unknown-linux-musl
  # BOARD 换板子（docs/adr/0020）：不写是 UNO Q；rg34xxsp 是游戏机（image/board/rg34xxsp）。
  OUT=image/out/${BOARD:-unoq}
  MACHINE=${MACHINE:-desk}
else
  TARGET=${TARGET:-x86_64-unknown-linux-musl}
  OUT=image/out
  MACHINE=${MACHINE:-qemu}
fi
CONFIG=image/machine/$MACHINE/qing.toml
PRODUCT=${PRODUCT:-}
if [ -n "$PRODUCT" ]; then
  [ -f "image/product/$PRODUCT/qing.toml" ] || { echo "没有这个产品：image/product/$PRODUCT/qing.toml" >&2; exit 1; }
fi
[ -f "$CONFIG" ] || { echo "没有这个机型：$CONFIG" >&2; exit 1; }
echo "== 机型 $MACHINE，产品 ${PRODUCT:-（不给，用机型的配置）}"
mkdir -p "$OUT"
ROOT=$OUT/rootfs
# 机型的配置，产品的接在后面，再读一遍：两边写了同一张表，tomllib 报错，镜像不出。
MERGED=$OUT/qing.toml
cp "$CONFIG" "$MERGED"
if [ -n "$PRODUCT" ]; then
  { echo; cat "image/product/$PRODUCT/qing.toml"; } >> "$MERGED"
fi
# 配置里的一项：cfg screen.enabled true（第二个是没写时的值）。
cfg() {
  python3 -c 'import sys, tomllib
c = tomllib.load(open(sys.argv[1], "rb"))
for k in sys.argv[2].split("."):
    c = c.get(k) if isinstance(c, dict) else None
print(str(sys.argv[3] if c is None else c).lower())' "$MERGED" "$1" "$2" \
    || { echo "产品 $PRODUCT 的配置和机型 $MACHINE 的冲突：产品只能写机型没写的表" >&2; exit 1; }
}
SCREEN=$(cfg screen.enabled true)       # 没屏的机型不编 qscreen（qui 跟着不在），数据盘不带字体
MCU=$(cfg bridge.mcu "")                # 走二进制帧的 MCU：要 MCU 的 app（清单 mcu = true）只装进有它的镜像
MCU_FW=$(cfg bridge.mcu_firmware "")    # 擎开机刷进 STM32 的固件，放数据盘
# 预装哪几个 app：[image] apps。不写就带 apps/ 下的全部（docs/adr/0020）。运行时不读这张表。
ONLY=$(python3 -c 'import sys, tomllib
a = tomllib.load(open(sys.argv[1], "rb")).get("image", {}).get("apps")
print(" ".join(a) if a is not None else "*")' "$MERGED")

# app：apps/<name>/ 和 apps/samples/<name>/ 里有 app.toml 的都是 app。APPS 记源目录，镜像里都放 /apps/<name>/。
# 都是 wasm：有自己 Cargo.toml 的各编一个模块，七个样板共用 qcaps。
APPS=$(for d in apps/*/ apps/samples/*/; do
  d=${d%/}
  [ -f "$d/app.toml" ] || continue
  if grep -q '^mcu *= *true' "$d/app.toml" && [ -z "$MCU" ]; then continue; fi
  [ "$ONLY" = "*" ] || [[ " $ONLY " == *" $(basename "$d") "* ]] || continue
  echo "$d"
done)
if [ "$ONLY" != "*" ]; then
  for a in $ONLY; do [ -f "apps/$a/app.toml" ] || [ -f "apps/samples/$a/app.toml" ] || { echo "[image] apps 里的 $a 不在 apps/ 下" >&2; exit 1; }; done
fi
# 七个样板共用 qcaps 一个模块：装了其中一个才编它。
QCAPS=
for d in $APPS; do if grep -q 'qcaps/bin/qcaps' "$d/app.toml"; then QCAPS=yes; fi; done
PKGS="-p qinit -p qaudio"

# 交叉编译时可以换个 target 目录（docker 里和开发机不混）。
TDIR=${CARGO_TARGET_DIR:-target}
# musl 的目标默认就是静态链接。
echo "== 编译（静态链接，$TARGET）"
cargo build --release --quiet --target "$TARGET" $PKGS
if [ "$SCREEN" = false ]; then
  cargo build --release --quiet --target "$TARGET" -p qdevice --no-default-features
else
  cargo build --release --quiet --target "$TARGET" -p qdevice
fi

echo "== 根文件系统"
rm -rf "$ROOT"
mkdir -p "$ROOT"/{bin,etc,dev,proc,sys,run,tmp,var/qing}
cp "$TDIR/$TARGET/release/qinit" "$ROOT/init"
cp "$TDIR/$TARGET/release/qing"      "$ROOT/bin/qing"
# 出厂的 app：/apps/<name>/{app.toml,bin/<name>.cwasm}。运行时开机扫这个目录（docs/APP.md）。
# 先编成 wasm32（和机器无关），再用 qwasm-compile 编成目标机的本机码（.cwasm）。
WASM_PKGS=${QCAPS:+-p qcaps}
for d in $APPS; do
  [ -f "$d/Cargo.toml" ] && grep -q '\.cwasm' "$d/app.toml" && WASM_PKGS="$WASM_PKGS -p $(sed -n 's/^name *= *"\(.*\)"/\1/p' "$d/Cargo.toml" | head -1)"
done
echo "== app（wasm）：$WASM_PKGS"
[ -z "$WASM_PKGS" ] || cargo build --release --quiet --target wasm32-unknown-unknown $WASM_PKGS
cargo build --release --quiet -p qmcp --features wasm-compile --bin qwasm-compile
COMPILE="$TDIR/release/qwasm-compile"
W="$TDIR/wasm32-unknown-unknown/release"
# .wasm 也放进去：app 的本体，以后换 wasmtime 版本能重编（longzhi/qingos#3）。
if [ -n "$QCAPS" ]; then
  mkdir -p "$ROOT/apps/qcaps/bin"
  cp "$W/qcaps.wasm" "$ROOT/apps/qcaps/bin/qcaps.wasm"
  "$COMPILE" "$W/qcaps.wasm" "$ROOT/apps/qcaps/bin/qcaps.cwasm" "$TARGET"
fi
for d in $APPS; do
  a=$(basename "$d")
  mkdir -p "$ROOT/apps/$a/bin"
  cp "$d/app.toml" "$ROOT/apps/$a/"
  # 设计稿和它用的图（docs/adr/0014）：清单里写着文件名，少了 app 起不来。切素材的脚本、样板照片不带。
  # 策略文件（.onnx，ADR 0028）也在 assets/ 下。
  for sub in layouts assets; do
    [ -d "$d/$sub" ] || continue
    mkdir -p "$ROOT/apps/$a/$sub"
    find "$d/$sub" -maxdepth 1 -type f \( -name '*.toml' -o -name '*.png' -o -name '*.jpg' -o -name '*.onnx' \) ! -name '*.compare.toml' ! -name 'sample-*' -exec cp {} "$ROOT/apps/$a/$sub/" \;
  done
  if [ -f "$d/Cargo.toml" ] && grep -q '\.cwasm' "$d/app.toml"; then
    PKG=$(sed -n 's/^name *= *"\(.*\)"/\1/p' "$d/Cargo.toml" | head -1)
    OUTW=$(sed -n 's/^command *= *"\([^"]*\)".*/\1/p' "$d/app.toml")
    cp "$W/${PKG//-/_}.wasm" "$ROOT/apps/$a/${OUTW%.cwasm}.wasm"
    "$COMPILE" "$W/${PKG//-/_}.wasm" "$ROOT/apps/$a/$OUTW" "$TARGET"
  fi
done
# 别的仓库里的 app：[[image.git]]，每项 name、repo、rev（钉住的提交，40 位）、dir（app 在仓库里的目录）。
# 取到 image/out/src/<name>，装成和 .vp 包一样的目录：清单、assets/、.wasm、编好的 .cwasm。换版本只改 rev。
GIT_APPS=$(python3 -c 'import sys, tomllib
for g in tomllib.load(open(sys.argv[1], "rb")).get("image", {}).get("git", []):
    print(g["name"], g["repo"], g["rev"], g["dir"])' "$MERGED")
while read -r a repo rev dir; do
  [ -n "$a" ] || continue
  [[ "$rev" =~ ^[0-9a-f]{40}$ ]] || { echo "[[image.git]] $a 的 rev 要写 40 位的提交号：$rev" >&2; exit 1; }
  src=image/out/src/$a
  [ -d "$src/.git" ] || git clone -q --no-checkout "$repo" "$src"
  git -C "$src" remote set-url origin "$repo"
  git -C "$src" cat-file -e "$rev^{commit}" 2>/dev/null || git -C "$src" fetch -q origin "$rev"
  git -C "$src" checkout -q --force --detach "$rev"
  d=$src/$dir
  [ -f "$d/app.toml" ] && [ -f "$d/Cargo.toml" ] || { echo "$repo 的 $rev 里，$dir 下没有 app.toml 和 Cargo.toml" >&2; exit 1; }
  grep -q "^name *= *\"$a\"" "$d/app.toml" || { echo "$repo 的 $dir/app.toml 不叫 $a" >&2; exit 1; }
  PKG=$(sed -n 's/^name *= *"\(.*\)"/\1/p' "$d/Cargo.toml" | head -1)
  OUTW=$(sed -n 's/^command *= *"\([^"]*\)".*/\1/p' "$d/app.toml")
  [[ "$OUTW" == *.cwasm ]] || { echo "$dir/app.toml 的 command 不是 .cwasm：$OUTW" >&2; exit 1; }
  # 用它自己的 Cargo.lock；target 目录放这边，和它仓库里的不混。
  cargo build --release --quiet --target wasm32-unknown-unknown --manifest-path "$d/Cargo.toml" --target-dir "$TDIR/git"
  mkdir -p "$ROOT/apps/$a/$(dirname "$OUTW")"
  cp "$d/app.toml" "$ROOT/apps/$a/"
  # 和 .vp 包带的一样：assets/ 下的都带（封面、声音），点开头的不带。
  [ ! -d "$d/assets" ] || tar -C "$d" --exclude='.*' -cf - assets | tar -C "$ROOT/apps/$a" -xf -
  cp "$TDIR/git/wasm32-unknown-unknown/release/${PKG//-/_}.wasm" "$ROOT/apps/$a/${OUTW%.cwasm}.wasm"
  "$COMPILE" "$TDIR/git/wasm32-unknown-unknown/release/${PKG//-/_}.wasm" "$ROOT/apps/$a/$OUTW" "$TARGET"
  echo "  装了 $a（$repo 的 ${rev:0:7}）"
done <<< "$GIT_APPS"
# 预装的 .vp 包（ADR 0034）：[image] vp。包里是清单、.wasm、给掌机编好的 .cwasm、封面，解开就是一个 app 目录。
VP=$(python3 -c 'import sys, tomllib
print(" ".join(tomllib.load(open(sys.argv[1], "rb")).get("image", {}).get("vp", [])))' "$MERGED")
VP_DIR=${VP_DIR:-image/packages}
for a in $VP; do
  f="$VP_DIR/$a.vp"
  [ -f "$f" ] || { echo "少了 $f：在 vibeplay-sdk 里跑 vibeplay pack examples/$a --out $PWD/$VP_DIR" >&2; exit 1; }
  mkdir -p "$ROOT/apps/$a"
  tar -xzf "$f" -C "$ROOT/apps/$a"
  grep -q "^name *= *\"$a\"" "$ROOT/apps/$a/app.toml" || { echo "$f 里的清单不叫 $a" >&2; exit 1; }
  echo "  装了 $f"
done
cp "$TDIR/$TARGET/release/qaudio" "$ROOT/bin/qaudio"
cp "$MERGED"                          "$ROOT/etc/qing.toml"
# 升级公钥：image/ota-keys/ 下的都带上（设备只装这几把私钥签过的升级包）。
# QEMU 的镜像再带一把测试用的：私钥在 image/out/ota-test.pem，只在出镜像的机器上，下面签 QEMU 的升级包用。
mkdir -p "$ROOT/etc/qing-ota"
cp image/ota-keys/*.pub "$ROOT/etc/qing-ota/" 2>/dev/null || true
if [ "${ARCH:-}" != arm64 ]; then
  [ -f image/out/ota-test.pem ] || openssl genpkey -algorithm ed25519 -out image/out/ota-test.pem
  openssl pkey -in image/out/ota-test.pem -pubout -outform DER | tail -c 32 | base64 > "$ROOT/etc/qing-ota/qemu-test.pub"
fi
# 集市（ADR 0037 第 16 条）：用哪个集市是产品定的。产品的 qing.toml 写 [market] url，公钥在 image/product/<产品>/market-keys/。
# 没写的产品没有集市。QING_MARKET_URL 只给 QEMU 测试用：换成 Mac 上的假集市（10.0.2.2），再带一把测试钥匙。
# 测试钥匙的私钥在 image/out/market-test.pem，只在出镜像的机器上，image/market-test.sh 用它签假列表。
mkdir -p "$ROOT/etc/qing-market"
[ -z "$PRODUCT" ] || cp image/product/"$PRODUCT"/market-keys/*.pub "$ROOT/etc/qing-market/" 2>/dev/null || true
if [ -n "${QING_MARKET_URL:-}" ]; then
  [[ "$QING_MARKET_URL" == http://10.0.2.2:* ]] || { echo "QING_MARKET_URL 只给 QEMU 测试用（http://10.0.2.2:端口）。正式的地址写在产品的 qing.toml" >&2; exit 1; }
  python3 - "$ROOT/etc/qing.toml" "$QING_MARKET_URL" <<'PY2'
import re, sys
p, u = sys.argv[1:]
s = open(p).read()
s, n = re.subn(r'(?m)^(\[market\]\n(?:#.*\n)*url *= *)"[^"]*"', lambda m: f'{m[1]}"{u}"', s)
open(p, "w").write(s if n else s + f'\n[market]\nurl = "{u}"\n')
PY2
  [ -f image/out/market-test.pem ] || openssl genpkey -algorithm ed25519 -out image/out/market-test.pem
  openssl pkey -in image/out/market-test.pem -pubout -outform DER | tail -c 32 | base64 > "$ROOT/etc/qing-market/qemu-test.pub"
fi
python3 -c 'import sys, tomllib
u = tomllib.load(open(sys.argv[1], "rb")).get("market", {}).get("url")
u and print("   集市：" + u)' "$ROOT/etc/qing.toml"
# 真模型：QING_MODEL_KEY=... [QING_MODEL_BACKEND=anthropic|openai] [QING_MODEL=型号] image/build.sh
if [ -n "${QING_MODEL_KEY:-}" ]; then
  mkdir -p "$ROOT/etc/qing"
  printf '%s\n' "$QING_MODEL_KEY" > "$ROOT/etc/qing/model.key"
  chmod 600 "$ROOT/etc/qing/model.key"
  sed -i "s/^backend = .*/backend = \"${QING_MODEL_BACKEND:-anthropic}\"/" "$ROOT/etc/qing.toml"
  [ -z "${QING_MODEL:-}" ] || sed -i "s/^model = .*/model = \"$QING_MODEL\"/" "$ROOT/etc/qing.toml"
  [ -z "${QING_MODEL_BASE_URL:-}" ] || printf 'base_url = "%s"\n' "$QING_MODEL_BASE_URL" >> "$ROOT/etc/qing.toml"
  echo "   真模型：${QING_MODEL_BACKEND:-anthropic}，key 在 /etc/qing/model.key（镜像里有 key，别外传）"
fi
# 内核给 init 开标准输入输出时要找 /dev/console；devtmpfs 还没挂上，所以先放一个。
mknod -m 600 "$ROOT/dev/console" c 5 1 2>/dev/null || true
mknod -m 666 "$ROOT/dev/null"    c 1 3 2>/dev/null || true
( cd "$ROOT" && find . -print0 | cpio --null -o -H newc --quiet ) | gzip -9 > "$OUT/initramfs.cpio.gz"

echo "== 数据盘（squashfs，只读）：字体 + 测试音频"
# 数据盘（squashfs，只读）：字体和测试录音。
# 字体都是 OFL，image/get-fonts.sh 从 GitHub 拉到 image/out/fonts，拉过就不再拉。
# 镜像只带这个机型用到的：image/pick-fonts.py 照主题和预装 app 的版面挑，缺了要用的就停（2026-11-11）。
# 像素掌机只带点阵字，桌屏不带点阵字。
mkdir -p image/out/fonts image/out/test
image/get-fonts.sh >/dev/null 2>&1 || echo "   字体没拉全（没网？）"
FONTS=$OUT/pick/fonts
if [ "$SCREEN" = false ]; then
  rm -rf "$FONTS" && mkdir -p "$FONTS"
else
  PICKED=$(python3 -I image/pick-fonts.py "$ROOT" image/out/fonts "$FONTS")
  echo "   字体：$(echo $PICKED)"
fi
# 测试录音：两段响、中间安静，voice-test.sh 用它当麦克风（断句只看音量，不用真人声）。
[ -f image/out/test/mic.wav ] || python3 image/test-mic.py image/out/test/mic.wav
mksquashfs "$FONTS" image/out/test ${MCU_FW:+image/out/mcu} "$OUT/qing-data.squashfs" \
  -noappend -quiet -no-progress -all-root -keep-as-directory >/dev/null
# 真设备用的数据盘：有屏带字体，有 MCU 固件带固件（mcu/）。测试录音和热点程序（hostapd）只给 QEMU 里的验收用。install.sh 拷这一份。
DATA=()
[ "$SCREEN" = false ] || DATA+=("$FONTS")
if [ -n "$MCU_FW" ]; then
  FW=image/out/mcu/$(basename "$MCU_FW")
  [ -f "$FW" ] || { echo "没有 MCU 固件 $FW：先在 Mac 上 firmware/qduck/build.sh" >&2; exit 1; }
  DATA+=(image/out/mcu)
fi
if [ ${#DATA[@]} -gt 0 ]; then
  mksquashfs "${DATA[@]}" "$OUT/qing-data-device.squashfs" \
    -noappend -quiet -no-progress -all-root -keep-as-directory >/dev/null
else
  rm -f "$OUT/qing-data-device.squashfs"
fi

# 开发盘：静态的 busybox、strace（image/get-devtools.sh 编的，只有板子的 arm64）。开发者模式下才挂（docs/adr/0010）。
if [ "${ARCH:-}" = arm64 ] && [ -x image/out/dev/bin/busybox ]; then
  mksquashfs image/out/dev "$OUT/qing-dev.squashfs" -noappend -quiet -no-progress -all-root >/dev/null
  echo "   开发盘 $OUT/qing-dev.squashfs（$(du -h "$OUT/qing-dev.squashfs" | cut -f1)）"
fi

echo "== 状态盘（ext4，卷标 qing-state）：授权、设置、key"
if [ ! -f "$OUT/qing-state.img" ]; then
  truncate -s 64M "$OUT/qing-state.img"
  mkfs.ext4 -q -F -L qing-state "$OUT/qing-state.img"
  echo "   新建 $OUT/qing-state.img（删掉它就是恢复出厂）"
else
  echo "   已有 $OUT/qing-state.img，里面的数据还在"
fi

echo "== 内核"
# 别的板子的内核由它自己的 build.sh 出（image/board/<板子>/build.sh）。get-kernel.sh 只认 UNO Q，会在这里编一份它的盖掉。
if [ -n "${BOARD:-}" ]; then
  [ -f "$OUT/Image" ] || { echo "没有 $OUT/Image：先跑 image/board/$BOARD/build.sh $OUT" >&2; exit 1; }
  echo "   板子 $BOARD 的内核（image/board/$BOARD/build.sh 出的）"
else
  image/get-kernel.sh "$OUT"
fi

if [ "${ARCH:-}" != arm64 ]; then
  # 启动分区的替身（QEMU 不从它启动，只用来验“这次启动算成功”和升级）：FAT，systemd-boot 的目录结构，
  # 槽 a 里放现在的内核和 initramfs，启动项故意带着试次数（qing-a+2-1.conf），开机 20 秒后 init 会把它改好。
  # 升级包放在 image/out/ota/，smoke.sh 用假外网把它递给虚拟机。
  echo "== 启动分区替身（FAT）+ 升级包"
  ESP=$OUT/qing-esp.img
  rm -f "$ESP"; truncate -s 64M "$ESP"; mkfs.vfat -F 32 -n QING-ESP "$ESP" >/dev/null
  mmd -i "$ESP" ::/loader ::/loader/entries ::/qing ::/qing/a
  printf 'timeout 3\ndefault qing-*\n' > "$OUT/loader.conf"
  printf 'sort-key   qing\nversion    1\ntitle      擎 qing（a）\nlinux      /qing/a/Image\ninitrd     /qing/a/initramfs.cpio.gz\noptions    console=ttyS0,115200 init=/init qing.slot=a\n' > "$OUT/qing-a+2-1.conf"
  mcopy -i "$ESP" "$OUT/loader.conf" ::/loader/loader.conf
  mcopy -i "$ESP" "$OUT/qing-a+2-1.conf" ::/loader/entries/qing-a+2-1.conf
  mcopy -i "$ESP" "$OUT/vmlinuz" ::/qing/a/Image
  mcopy -i "$ESP" "$OUT/initramfs.cpio.gz" ::/qing/a/initramfs.cpio.gz
  rm -f "$OUT/loader.conf" "$OUT/qing-a+2-1.conf"
  mkdir -p "$OUT/ota"
  cp "$OUT/vmlinuz" "$OUT/ota/Image"; cp "$OUT/initramfs.cpio.gz" "$OUT/ota/"
  ( cd "$OUT/ota" && sha256sum Image initramfs.cpio.gz > SHA256SUMS )
  # 签名：和 `qing ota sign` 出的一样（Ed25519，base64）。
  openssl pkeyutl -sign -inkey image/out/ota-test.pem -rawin -in "$OUT/ota/SHA256SUMS" | base64 -w0 > "$OUT/ota/SHA256SUMS.sig"
fi

echo "== 产物"
if [ "${ARCH:-}" = arm64 ]; then
  ls -lh "$OUT/Image" "$OUT"/*.dtb "$OUT/initramfs.cpio.gz" | awk '{print "   " $5 "\t" $9}'
else
  ls -lh "$OUT/vmlinuz" "$OUT/initramfs.cpio.gz" | awk '{print "   " $5 "\t" $9}'
fi
echo "   $(file -b "$ROOT/init" | cut -d, -f1-3)"
