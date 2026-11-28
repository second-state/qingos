# 板子 musepipro 用的上游版本。换版本只改这里。
# shellcheck disable=SC2034

# 内核：主线 7.3，MUSE Pi Pro 的设备树（k1-musepi-pro.dts）在里面。从 GitHub 浅克隆（kernel.org 在有的网络里拿不到）。
# 版本号所有板子同一个，在 image/kernel-version.sh（docs/adr/0059）。
. "$(dirname "${BASH_SOURCE[0]}")/../../kernel-version.sh"
LINUX_GIT=$QING_LINUX_GIT
LINUX_TAG=$QING_LINUX_TAG
LINUX_DTB=spacemit/k1-musepi-pro.dtb

# 引导链用厂商的：主线 U-Boot 的 SPL 还起不来（2026-11，只到 DDR 初始化）。
# 分支 k1-bl-v2.2.y 的头，2026-11-20 取的。
UBOOT_GIT=https://github.com/spacemit-com/uboot-2022.10
UBOOT_REV=3b5dc97b7e4909fe434405d222353553b2124b6a
OPENSBI_GIT=https://github.com/spacemit-com/opensbi
OPENSBI_REV=fe3b1fbb9a216d23a70988ee516ee60771417a7e

# Wi‑Fi 固件（RTL8852BS，rtw89）：linux-firmware 的这个 tag。内核先要 rtw8852b_fw-2.bin，没有就用 -1。
# 2026-11-23 在 Long Mini 上验过的就是这一份 -1（和出厂系统里的逐字节相同，固件版本 0.29.29.5）。换新的要上板子验。
FIRMWARE_URL=https://gitlab.com/kernel-firmware/linux-firmware/-/raw
FIRMWARE_TAG=20250109
# 一行一个：路径 sha256
FIRMWARE_FILES="rtw89/rtw8852b_fw-1.bin 2dc9f2fb587219ddace6120c4bf0543e4918ee0396b60ee8d0a6dcd690fb4b12"
