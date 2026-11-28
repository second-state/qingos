# 所有板子和 QEMU 用同一个主线内核版本（docs/adr/0059）。换版本只改这里，再照 ADR 里的清单每块板子验一遍。
# 各处用 source 读这个文件。板子自己的差别放在板子的补丁目录里，不放在版本号里。
# shellcheck disable=SC2034
QING_LINUX_VERSION=7.3
QING_LINUX_TAG=v$QING_LINUX_VERSION
QING_LINUX_GIT=https://github.com/torvalds/linux
# kernel.org 的源码包（rg34xxsp 用它：包比浅克隆好核对）。校验和来自 kernel.org 的 sha256sums.asc。
QING_LINUX_URL=https://cdn.kernel.org/pub/linux/kernel/v7.x/linux-$QING_LINUX_VERSION.tar.xz
QING_LINUX_SHA256=87363c24f10e06321eb362765521094e94471f6bff8bce2d6b3e40f39f004953
