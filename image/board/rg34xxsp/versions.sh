# 板子 rg34xxsp 用的上游版本，全部钉住。改之前读 docs/research/rg34xxsp-bringup-2026-11-10.md。
# build.sh 用 source 读这个文件。

# ROCKNIX：从它拿 H700 的补丁、面板固件、DDR3 的 U-Boot 配置。只拿文件，不用它的构建系统。
ROCKNIX_COMMIT=901d3152fc72b247f66dc05f5ec30a9c321d94ae
ROCKNIX_RAW=https://raw.githubusercontent.com/ROCKNIX/distribution/$ROCKNIX_COMMIT/projects/ROCKNIX

# 内核：kernel.org 的原版，版本所有板子同一个，在 image/kernel-version.sh（docs/adr/0059）。
# 主线还没有 H616 的 LCD 通路和这个面板驱动，靠下面 ROCKNIX 的补丁。
# 2026-11-28 从 7.2 换到 7.3：补丁打得上、编得过，**还没上板**。ROCKNIX 自己的 H700 还在 7.2。
# 上板不对时退回：LINUX_VERSION=7.2，LINUX_SHA256=f9fef3d14c0df53819026f4be74459835c2a0b0dcbf5b5bbd9ea19f0829402b3，
# LINUX_PATCHES 里加回 0003-Update-sun8i_tcon_top.c.patch，删掉 linux-patches/0000-tcon-top-first-row.patch。
. "$(dirname "${BASH_SOURCE[0]}")/../../kernel-version.sh"
LINUX_VERSION=$QING_LINUX_VERSION
LINUX_URL=$QING_LINUX_URL
LINUX_SHA256=$QING_LINUX_SHA256

# H700 的补丁里只拿亮屏、背光、存储、Wi‑Fi 要的。别的（休眠、摇杆、USB OTG、GPU）以后再看，理由见调研的补丁表。
# 顺序就是打的顺序。0008 和 0010 一起拿：0010 的设备树引用 0008 加的 &pwm。
# ROCKNIX 的 0003（面板第一行不对的修补）在 7.3 上打不上：那个文件主线改过。同样的一行改动在 linux-patches/0000。
LINUX_PATCHES="
0002-rg35xx-enable-HDMI-LCD.patch
0008-v8_20260804_james_hilliard1_introduce_allwinner_h616_pwm_controller.patch
0010-rg35xx-enable-pwm-backlight.patch
0110-v2_20250226_kikuchan98_drm_panel_add_generic_mipi_panel_driver.patch
0111-rg35xx-2024-use-panel-mipi-dpi-spi-driver.patch
0126-20241018_macroalpha82_rg35xx_add_additional_hardware_support.patch
0127-enable-mmc1-for-RG35XX-2024.patch
"

# 休眠要的（调研第 9 条）：唤醒那一下电源键不上报、休眠时关显示时钟、放开屏的脚、480 MHz 标成休眠用的频率。
# 0160：USB PHY 退出时关对时钟（原来开的是 PHY2 的，关的是自己的）。
# 0163（声卡休眠）在 7.3 上有一块打不上，改过的在 linux-patches/0163-…-for-7.3.patch。
# 每个打一次，各记各的：已经解开的源码树也补得上。
LINUX_PATCHES_SUSPEND="
0157-input-axp20x-pek-do-not-report-the-key-press-that-woke-the-system.patch
0160-phy-sun4i-usb-disable-the-clock-that-was-enabled.patch
0161-drm-sun4i-gate-the-display-pipeline-across-system-suspend.patch
0162-pinctrl-sunxi-release-the-lcd0-pads-while-the-panel-is-off.patch
0210-h616-cpu-opp-mark-480MHz-as-suspend-opp.patch
"

# 编进内核的固件：两版面板，加 Wi‑Fi。面板固件是 ROCKNIX 仓库里的二进制，没有文本源。
PANEL_FW="anbernic,rg34xx-sp-panel.panel anbernic,rg34xx-sp-v2-panel.panel"
LINUX_FIRMWARE_TAG=20260309
WIFI_FW=rtw88/rtw8821c_fw.bin
# 蓝牙的固件（ADR 0081）。linux-firmware 里 rtl8821cs_config.bin 是链到 rtl8761b_config.bin 的链接，git.kernel.org 的 plain 不跟链接：
# 取 BT_CFG_SRC，存成 BT_CFG。ROCKNIX 的 H700 用的是同样两份（devices/H700/config/kernel-firmware.dat）。
BT_FW=rtl_bt/rtl8821cs_fw.bin
BT_CFG=rtl_bt/rtl8821cs_config.bin
BT_CFG_SRC=rtl_bt/rtl8761b_config.bin

# U-Boot 和 BL31。
UBOOT_VERSION=v2026.01
UBOOT_URL=https://github.com/u-boot/u-boot/archive/v2026.01.tar.gz
UBOOT_SHA256=03bb43c58d2343ee48dd191e0f181f0108425b179d84519add3a977071c3f654
TFA_VERSION=v2.12.0
TFA_GIT=https://github.com/ARM-software/arm-trusted-firmware

# 休眠（PSCI SYSTEM_SUSPEND）：ROCKNIX 给 TF-A 的两个补丁，加一段在 SRAM 里跑的代码（内存进自刷新、等唤醒）。
# 两种内存各编一份，BL31 里都带着，开机时照内存选。
SUSPEND_STUB_COMMIT=712653d11230b2450061ddb8e25f31e072da7a48
SUSPEND_STUB_URL=https://github.com/MagnominusGit/h700-suspend-stub/archive/$SUSPEND_STUB_COMMIT.tar.gz
SUSPEND_STUB_SHA256=3698da9aad40c26c10f6aa31f8366158914e0a351d31f1084c6b8032147f4616
