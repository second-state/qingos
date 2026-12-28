#!/usr/bin/env bash
# 出板子的升级包：内核、initramfs、设备树拷到一个目录，写 SHA256SUMS，用私钥签（SHA256SUMS.sig）。
# 这个目录放到设备够得着的网址下面，控制台「升级」填那个网址。设备只装镜像里带着的公钥（image/ota-keys/）认的包。
#
#   scripts/ota-pack.sh [输出目录]        # 默认 image/out/unoq-ota；要先 ARCH=arm64 image/docker/build.sh
#   QING_OTA_SRC=<镜像目录>              # 默认 image/out/unoq。别的板子、产品仓库出的镜像写这个（写全路径），比如 VibePlay 的 out/image-rg34xxsp
#   QING_OTA_KEY=<私钥文件>              # 默认 ~/.config/qing/ota-signing.key（qing ota keygen 生成的）
#   QING_OTA_VERSION=<版本>             # 包是哪一版。默认是镜像的 [update] version，没有就是 QingOS 的版本号。
#                                       # 不在开发者模式下，设备只装比自己新的（ADR 0080 第 5 条）
set -euo pipefail
cd "$(dirname "$0")/.."
SRC=${QING_OTA_SRC:-image/out/unoq}
OUT=${1:-image/out/unoq-ota}
KEY=${QING_OTA_KEY:-$HOME/.config/qing/ota-signing.key}
[ -f "$KEY" ] || { echo "没有私钥 $KEY（cargo run -p qdevice -- ota keygen $KEY image/ota-keys/<名字>.pub）" >&2; exit 1; }
# 内核、设备树比它们的配置旧：是上回留下的，不能发（2026-10-21 发过一个旧内核，板子没了无线网卡）。
# docker/build.sh 看到 Image 在就不重编；配置改过要先删掉 image/out/unoq/Image。
# 只查 UNO Q 的：别的板子的 build.sh 自己看内核是不是旧的。
[ -n "${QING_OTA_SRC:-}" ] || for src in image/board/unoq/kernel.config image/board/unoq/*.dts image/board/unoq/*.dtsi; do
  [ -f "$src" ] || continue
  if [ "$src" -nt "$SRC/Image" ]; then
    echo "$src 比 $SRC/Image 新：内核是旧的。删掉 $SRC/Image，重跑 ARCH=arm64 image/docker/build.sh" >&2
    exit 1
  fi
done
rm -rf "$OUT"; mkdir -p "$OUT"
cp "$SRC/Image" "$SRC/initramfs.cpio.gz" "$SRC"/*.dtb "$OUT/"
# 数据盘（字体）也带上：设备写进状态盘（/var/qing），不占启动分区。真设备用的那份没有测试文件。
DATA=""
if [ -f "$SRC/qing-data-device.squashfs" ]; then
  cp "$SRC/qing-data-device.squashfs" "$OUT/qing-data.squashfs"
  DATA=qing-data.squashfs
fi
# 包是哪一版：签过名的清单里列着它的校验和。
VERSION=${QING_OTA_VERSION:-$(python3 -I -c 'import sys, tomllib; print(tomllib.load(open(sys.argv[1], "rb")).get("update", {}).get("version", ""))' "$SRC/rootfs/etc/qing.toml" 2>/dev/null || true)}
[ -n "$VERSION" ] || VERSION=$(sed -n 's/^version *= *"\(.*\)"/\1/p' Cargo.toml | head -1)
echo "$VERSION" > "$OUT/VERSION"
echo "包的版本：$VERSION"
( cd "$OUT" && shasum -a 256 Image initramfs.cpio.gz ./*.dtb $DATA VERSION | sed 's| \./| |' > SHA256SUMS )
cargo run -q -p qdevice -- ota sign "$OUT" "$KEY"
ls -lh "$OUT"
