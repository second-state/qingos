#!/usr/bin/env bash
# 做一个能开机的镜像：内核 + qing-init + qing。没有发行版，没有 shell。
#
#   image/build.sh                 # x86_64，在 QEMU 里跑
#   ARCH=arm64 image/build.sh      # 板子（Arduino UNO Q）：要 rustup target add aarch64-unknown-linux-gnu
#                                  # 和 gcc-aarch64-linux-gnu；产物在 image/out/unoq/
#
# 产物在 image/out/：vmlinuz、initramfs.cpio.gz（板子：Image、qrb2210-arduino-imola.dtb、initramfs.cpio.gz）

set -euo pipefail
cd "$(dirname "$0")/.."

if [ "${ARCH:-}" = arm64 ]; then
  TARGET=aarch64-unknown-linux-gnu
  OUT=image/out/unoq
  CONFIG=image/board/unoq/qing.toml
else
  TARGET=${TARGET:-x86_64-unknown-linux-gnu}
  OUT=image/out
  CONFIG=image/qing.toml
fi
mkdir -p "$OUT"
ROOT=$OUT/rootfs

# app：apps/<name>/ 里有 Cargo.toml 的是自己的二进制（agenda），没有的共用 qing-cap（七个样板）。
APPS=$(for d in apps/*/; do [ -f "$d/app.toml" ] && basename "$d"; done)
PKGS="-p qing-init -p qing-device -p qing-caps -p qing-audio"
for a in $APPS; do [ -f "apps/$a/Cargo.toml" ] && ! grep -q '\.cwasm' "apps/$a/app.toml" && PKGS="$PKGS -p $a"; done

# 交叉编译时可以换个 target 目录（docker 里和开发机不混）。
TDIR=${CARGO_TARGET_DIR:-target}
echo "== 编译（静态链接，$TARGET）"
RUSTFLAGS="-C target-feature=+crt-static" \
  cargo build --release --quiet --target "$TARGET" $PKGS

echo "== 根文件系统"
rm -rf "$ROOT"
mkdir -p "$ROOT"/{bin,etc,dev,proc,sys,run,tmp,var/qing}
cp "$TDIR/$TARGET/release/qing-init" "$ROOT/init"
cp "$TDIR/$TARGET/release/qing"      "$ROOT/bin/qing"
cp "$TDIR/$TARGET/release/qing-cap"  "$ROOT/bin/qing-cap"
# 出厂的 app：/apps/<name>/{app.toml,bin/<name>}。运行时开机扫这个目录（docs/APP.md）。
# wasm 的 app（清单里 command 是 bin/<x>.cwasm）：编成 wasm32，再用 qing-wasm-compile 编成目标机的本机码。
WASM_APPS=$(for a in $APPS; do grep -q '\.cwasm' "apps/$a/app.toml" && echo "$a"; done; true)
if [ -n "$WASM_APPS" ]; then
  echo "== wasm 的 app：$WASM_APPS"
  cargo build --release --quiet -p qing-mcp --features wasm-compile --bin qing-wasm-compile
  for a in $WASM_APPS; do
    PKG=$(sed -n 's/^name *= *"\(.*\)"/\1/p' "apps/$a/Cargo.toml" | head -1)
    cargo build --release --quiet --target wasm32-unknown-unknown -p "$PKG"
  done
fi
for a in $APPS; do
  mkdir -p "$ROOT/apps/$a/bin"
  cp "apps/$a/app.toml" "$ROOT/apps/$a/"
  if echo "$WASM_APPS" | grep -qx "$a"; then
    PKG=$(sed -n 's/^name *= *"\(.*\)"/\1/p' "apps/$a/Cargo.toml" | head -1)
    OUTW=$(sed -n 's/^command *= *"\(.*\)"/\1/p' "apps/$a/app.toml")
    "$TDIR/release/qing-wasm-compile" "$TDIR/wasm32-unknown-unknown/release/${PKG//-/_}.wasm" "$ROOT/apps/$a/$OUTW" "$TARGET"
  elif [ -f "apps/$a/Cargo.toml" ]; then
    cp "$TDIR/$TARGET/release/$a" "$ROOT/apps/$a/bin/$a"
  else
    ln -sf /bin/qing-cap "$ROOT/apps/$a/bin/$a"
  fi
done
cp "$TDIR/$TARGET/release/qing-audio" "$ROOT/bin/qing-audio"
cp "$CONFIG"                          "$ROOT/etc/qing.toml"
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

echo "== 数据盘（squashfs，只读）：语音模型 + 字体 + 测试音频"
# 数据盘（squashfs，只读）：字体和测试录音。
# 小屏的字体：思源黑体 + JetBrains Mono（都是 OFL），image/get-fonts.sh 从 GitHub 拉，拉过就不再拉。
mkdir -p image/out/fonts image/out/test
image/get-fonts.sh >/dev/null 2>&1 || echo "   字体没拉到（没网？），屏上会缺字"
# 测试录音：两段响、中间安静，voice-test.sh 用它当麦克风（断句只看音量，不用真人声）。
[ -f image/out/test/mic.wav ] || python3 image/test-mic.py image/out/test/mic.wav
mksquashfs image/out/fonts image/out/test "$OUT/qing-data.squashfs" \
  -noappend -quiet -no-progress -all-root -keep-as-directory >/dev/null

echo "== 状态盘（ext4，卷标 qing-state）：账本、设置、key"
if [ ! -f "$OUT/qing-state.img" ]; then
  truncate -s 64M "$OUT/qing-state.img"
  mkfs.ext4 -q -F -L qing-state "$OUT/qing-state.img"
  echo "   新建 $OUT/qing-state.img（删掉它就是恢复出厂）"
else
  echo "   已有 $OUT/qing-state.img，账本还在"
fi

echo "== 内核"
image/get-kernel.sh "$OUT"

if [ "${ARCH:-}" != arm64 ]; then
  # 启动分区的替身（QEMU 不从它启动，只用来验“这次启动算成功”和升级）：FAT，systemd-boot 的目录结构，
  # 槽 a 里放现在的内核和 initramfs，启动项故意带着试次数（qing-a+2-1.conf），开机 20 秒后 init 会把它改好。
  # 升级包放在 image/out/ota/，smoke.sh 用假外网把它递给虚拟机。
  echo "== 启动分区替身（FAT）+ 升级包"
  ESP=$OUT/qing-esp.img
  rm -f "$ESP"; truncate -s 64M "$ESP"; mkfs.vfat -F 32 -n QING-ESP "$ESP" >/dev/null
  mmd -i "$ESP" ::/loader ::/loader/entries ::/qing ::/qing/a
  printf 'timeout 3\ndefault qing-a*\n' > "$OUT/loader.conf"
  printf 'title      擎 qing（a）\nlinux      /qing/a/Image\ninitrd     /qing/a/initramfs.cpio.gz\noptions    console=ttyS0,115200 init=/init qing.slot=a\n' > "$OUT/qing-a+2-1.conf"
  mcopy -i "$ESP" "$OUT/loader.conf" ::/loader/loader.conf
  mcopy -i "$ESP" "$OUT/qing-a+2-1.conf" ::/loader/entries/qing-a+2-1.conf
  mcopy -i "$ESP" "$OUT/vmlinuz" ::/qing/a/Image
  mcopy -i "$ESP" "$OUT/initramfs.cpio.gz" ::/qing/a/initramfs.cpio.gz
  rm -f "$OUT/loader.conf" "$OUT/qing-a+2-1.conf"
  mkdir -p "$OUT/ota"
  cp "$OUT/vmlinuz" "$OUT/ota/Image"; cp "$OUT/initramfs.cpio.gz" "$OUT/ota/"
  ( cd "$OUT/ota" && sha256sum Image initramfs.cpio.gz > SHA256SUMS )
fi

echo "== 产物"
if [ "${ARCH:-}" = arm64 ]; then
  ls -lh "$OUT/Image" "$OUT"/*.dtb "$OUT/initramfs.cpio.gz" | awk '{print "   " $5 "\t" $9}'
else
  ls -lh "$OUT/vmlinuz" "$OUT/initramfs.cpio.gz" | awk '{print "   " $5 "\t" $9}'
fi
echo "   $(file -b "$ROOT/init" | cut -d, -f1-3)"
