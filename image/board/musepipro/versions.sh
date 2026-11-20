# 板子 musepipro 用的上游版本。换版本只改这里。
# shellcheck disable=SC2034

# 内核：主线 7.3，MUSE Pi Pro 的设备树（k1-musepi-pro.dts）在里面。从 GitHub 浅克隆（kernel.org 在有的网络里拿不到）。
LINUX_GIT=https://github.com/torvalds/linux
LINUX_TAG=v7.3
LINUX_DTB=spacemit/k1-musepi-pro.dtb

# 引导链用厂商的：主线 U-Boot 的 SPL 还起不来（2026-11，只到 DDR 初始化）。
# 分支 k1-bl-v2.2.y 的头，2026-11-20 取的。
UBOOT_GIT=https://github.com/spacemit-com/uboot-2022.10
UBOOT_REV=3b5dc97b7e4909fe434405d222353553b2124b6a
OPENSBI_GIT=https://github.com/spacemit-com/opensbi
OPENSBI_REV=fe3b1fbb9a216d23a70988ee516ee60771417a7e
