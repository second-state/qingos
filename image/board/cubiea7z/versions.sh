# 板子 cubiea7z 用的上游版本，全部钉住。build.sh 和 mk-sd.sh 用 source 读这个文件。

# 内核：kernel.org 的原版，版本所有板子同一个，在 image/kernel-version.sh（docs/adr/0059）。
# 主线 7.3 没有 A733。linux-patches/ 是 7.3 上的 88 个补丁（2026-12-05 起做的）：
#   - sunxi 树 sunxi/for-next（e100b2aed274）里 A733 的时钟、引脚驱动，挑出来放到 7.3 上；
#   - 邮件列表上还没合的：AXP318W（v9）、引脚自动电压（v4）、IRQ 组编号（v4）、设备树（v7，含 A7Z）；
#   - 摄像头（12-07）：Starvis 2 传感器驱动（v7），我们写的 A733 D-PHY、MIPI 接收、CSI。
# 来源和怎么重做写在 README.md「补丁」。
. "$(dirname "${BASH_SOURCE[0]}")/../../kernel-version.sh"
LINUX_VERSION=$QING_LINUX_VERSION
LINUX_URL=$QING_LINUX_URL
LINUX_SHA256=$QING_LINUX_SHA256

# 引导链：先用 Radxa 官方镜像里厂商的那条（boot0 在卡的 128 KiB，U-Boot 包在 12 MiB，U-Boot 2018.07 读 extlinux.conf）。
# 厂商的二进制没有再分发的许可：不进仓库。mk-sd.sh 从官方镜像里取卡的前 16 MiB，只取这一段。
# 以后换成自己编的（DockSeed/a733-bootchain 改 A7Z，BL31 编源码），见 README.md「引导链」。
RADXA_IMG=radxa-cubie-a7z_bullseye_kde_t7.output_512.img.xz
RADXA_IMG_URL=https://github.com/radxa-build/radxa-cubie-a7z/releases/download/rsdk-t7/$RADXA_IMG
RADXA_IMG_SHA512=e81e963492c714388dc1536754d518b60094507c65d2a2a56c3fc9473b4b92c0633a1bb64ff9d85f1f00978f607fbdbeff63d1dfe0a814b91075db1b018894b0
