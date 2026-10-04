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
  SHERPA=image/out/sherpa-aarch64
else
  TARGET=${TARGET:-x86_64-unknown-linux-gnu}
  OUT=image/out
  CONFIG=image/qing.toml
  SHERPA=image/out/sherpa
fi
mkdir -p "$OUT"
ROOT=$OUT/rootfs

# 感官进程要 sherpa-onnx 的静态库。板子那份还没交叉编出来的话，先不带耳朵和嘴（开机会退回打字）。
# app：apps/<name>/ 里有 Cargo.toml 的是自己的二进制（agenda），没有的共用 qing-cap（七个样板）。
APPS=$(for d in apps/*/; do [ -f "$d/app.toml" ] && basename "$d"; done)
PKGS="-p qing-init -p qing-device -p qing-caps"
for a in $APPS; do [ -f "apps/$a/Cargo.toml" ] && PKGS="$PKGS -p $a"; done
if [ -d "$SHERPA/lib" ]; then
  PKGS="$PKGS -p qing-sense"
else
  echo "== 没有 $SHERPA/lib，这个镜像先不带感官进程"
fi

echo "== 编译（静态链接，$TARGET）"
SHERPA_LIB_PATH=$PWD/$SHERPA RUSTFLAGS="-C target-feature=+crt-static" \
  cargo build --release --quiet --target "$TARGET" $PKGS

echo "== 根文件系统"
rm -rf "$ROOT"
mkdir -p "$ROOT"/{bin,etc,dev,proc,sys,run,tmp,var/qing}
cp "target/$TARGET/release/qing-init" "$ROOT/init"
cp "target/$TARGET/release/qing"      "$ROOT/bin/qing"
cp "target/$TARGET/release/qing-cap"  "$ROOT/bin/qing-cap"
# 出厂的 app：/apps/<name>/{app.toml,bin/<name>}。运行时开机扫这个目录（docs/APP.md）。
for a in $APPS; do
  mkdir -p "$ROOT/apps/$a/bin"
  cp "apps/$a/app.toml" "$ROOT/apps/$a/"
  if [ -f "apps/$a/Cargo.toml" ]; then
    cp "target/$TARGET/release/$a" "$ROOT/apps/$a/bin/$a"
  else
    ln -sf /bin/qing-cap "$ROOT/apps/$a/bin/$a"
  fi
done
case "$PKGS" in *qing-sense*) cp "target/$TARGET/release/qing-sense" "$ROOT/bin/qing-sense" ;; esac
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
MODELS=image/out/models
# 小屏的字体：WenQuanYi Micro Hei（Apache-2.0），apt 的 fonts-wqy-microhei 装了就带上。
mkdir -p image/out/fonts
[ -f image/out/fonts/wqy-microhei.ttc ] || cp /usr/share/fonts/truetype/wqy/wqy-microhei.ttc image/out/fonts/ 2>/dev/null || true
if [ -d "$MODELS" ]; then
  mkdir -p image/out/test
  mksquashfs "$MODELS" image/out/fonts image/out/test "$OUT/qing-data.squashfs" \
    -noappend -quiet -no-progress -all-root -keep-as-directory >/dev/null
else
  echo "   没有 $MODELS（跑 image/sherpa/models.sh），镜像里就没有语音"
fi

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
