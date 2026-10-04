#!/usr/bin/env bash
# 做一个能开机的镜像：内核 + qing-init + qing。没有发行版，没有 shell。
#
#   image/build.sh            # x86_64，在 QEMU 里跑
#   TARGET=aarch64-unknown-linux-musl image/build.sh   # 板子（要装对应工具链）
#
# 产物在 image/out/：vmlinuz、initramfs.cpio.gz

set -euo pipefail
cd "$(dirname "$0")/.."

TARGET=${TARGET:-x86_64-unknown-linux-gnu}
OUT=image/out
ROOT=$OUT/rootfs

echo "== 编译（静态链接，$TARGET）"
RUSTFLAGS="-C target-feature=+crt-static" \
  cargo build --release --quiet --target "$TARGET" -p qing-init -p qing-device -p qing-caps -p qing-sense

echo "== 根文件系统"
rm -rf "$ROOT"
mkdir -p "$ROOT"/{bin,etc,dev,proc,sys,run,tmp,var/qing}
cp "target/$TARGET/release/qing-init" "$ROOT/init"
cp "target/$TARGET/release/qing"      "$ROOT/bin/qing"
cp "target/$TARGET/release/qing-cap"  "$ROOT/bin/qing-cap"
cp "target/$TARGET/release/qing-sense" "$ROOT/bin/qing-sense"
cp image/qing.toml                    "$ROOT/etc/qing.toml"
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

echo "== 数据盘（squashfs，只读）：语音模型 + 测试音频"
if [ -d "$OUT/models" ]; then
  mkdir -p "$OUT/test"
  mksquashfs "$OUT/models" "$OUT/test" "$OUT/qing-data.squashfs" \
    -noappend -quiet -no-progress -all-root -keep-as-directory >/dev/null
else
  echo "   没有 $OUT/models（跑 image/sherpa/models.sh），镜像里就没有语音"
fi

echo "== 内核"
image/get-kernel.sh "$OUT"

echo "== 产物"
ls -lh "$OUT/vmlinuz" "$OUT/initramfs.cpio.gz" | awk '{print "   " $5 "\t" $9}'
echo "   $(file -b "$ROOT/init" | cut -d, -f1-3)"
