#!/usr/bin/env bash
# 测试盘里的热点程序：静态编一个 hostapd（只用来在 QEMU 里验擎的 WPA2 握手，不进产品的 initramfs）。
# 还有它的另一头 wpa_supplicant：配网热点的验收（image/setup-ap-test.sh）里当手机，连擎开的热点。
# 在 qing-build 容器里跑（image/docker/build.sh 之前的 ARCH=arm64 那次会调它）；产物 image/out/test/ 里的 hostapd、hostapd.conf、wpa_supplicant。
#
#   image/get-hostapd.sh [输出目录]        # 默认 image/out/test
set -euo pipefail
cd "$(dirname "$0")/.."
OUT=${1:-image/out/test}
mkdir -p "$OUT"
if [ -x "$OUT/hostapd" ]; then
  echo "   已有 $OUT/hostapd（删掉它就会重做）"
else
  V=2.11
  SRC=image/out/hostapd-src
  if [ ! -f "$SRC/hostapd-$V/hostapd/Makefile" ]; then
    mkdir -p "$SRC"
    curl -sSL "https://w1.fi/releases/hostapd-$V.tar.gz" | tar -xz -C "$SRC"
  fi
  ( cd "$SRC/hostapd-$V/hostapd" && cat > .config <<'CFG'
CONFIG_DRIVER_NL80211=y
CONFIG_LIBNL32=y
CONFIG_TLS=internal
CONFIG_INTERNAL_LIBTOMMATH=y
CONFIG_IEEE80211N=y
CONFIG_NO_ACCOUNTING=y
CONFIG_NO_RADIUS=y
CONFIG_NO_VLAN=y
CONFIG_NO_DUMP_STATE=y
CONFIG_NO_RANDOM_POOL=y
CONFIG_GETRANDOM=y
CFG
    make -s clean >/dev/null 2>&1 || true
    make -s -j"$(nproc)" LDFLAGS="-static" LIBS="-lnl-genl-3 -lnl-3 -lpthread -lm" hostapd >/dev/null
  )
  cp "$SRC/hostapd-$V/hostapd/hostapd" "$OUT/hostapd"
  echo "   编好 $OUT/hostapd（$(du -h "$OUT/hostapd" | cut -f1)，静态）"
fi
if [ -x "$OUT/wpa_supplicant" ]; then
  echo "   已有 $OUT/wpa_supplicant（删掉它就会重做）"
else
  V=2.11
  SRC=image/out/hostapd-src
  if [ ! -f "$SRC/wpa_supplicant-$V/wpa_supplicant/Makefile" ]; then
    mkdir -p "$SRC"
    curl -sSL "https://w1.fi/releases/wpa_supplicant-$V.tar.gz" | tar -xz -C "$SRC"
  fi
  ( cd "$SRC/wpa_supplicant-$V/wpa_supplicant" && cat > .config <<'CFG'
CONFIG_DRIVER_NL80211=y
CONFIG_LIBNL32=y
CONFIG_TLS=internal
CONFIG_INTERNAL_LIBTOMMATH=y
CONFIG_CTRL_IFACE=y
CONFIG_GETRANDOM=y
CFG
    make -s clean >/dev/null 2>&1 || true
    make -s -j"$(nproc)" LDFLAGS="-static" LIBS="-lnl-genl-3 -lnl-3 -lpthread -lm" wpa_supplicant >/dev/null
  )
  cp "$SRC/wpa_supplicant-$V/wpa_supplicant/wpa_supplicant" "$OUT/wpa_supplicant"
  echo "   编好 $OUT/wpa_supplicant（$(du -h "$OUT/wpa_supplicant" | cut -f1)，静态）"
fi
cat > "$OUT/hostapd.conf" <<'CONF'
interface=wlan1
driver=nl80211
ssid=qing-test
hw_mode=g
channel=1
auth_algs=1
wpa=2
wpa_passphrase=qing-test-12345678
wpa_key_mgmt=WPA-PSK
rsn_pairwise=CCMP
CONF
echo "   热点配置：$OUT/hostapd.conf（qing-test / qing-test-12345678，WPA2‑PSK CCMP）"
