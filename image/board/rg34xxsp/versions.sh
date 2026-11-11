# 板子 rg34xxsp 用的上游版本，全部钉住。改之前读 docs/research/rg34xxsp-bringup-2026-11-10.md。
# build.sh 用 source 读这个文件。

# ROCKNIX：从它拿 H700 的补丁、面板固件、DDR3 的 U-Boot 配置。只拿文件，不用它的构建系统。
ROCKNIX_COMMIT=901d3152fc72b247f66dc05f5ec30a9c321d94ae
ROCKNIX_RAW=https://raw.githubusercontent.com/ROCKNIX/distribution/$ROCKNIX_COMMIT/projects/ROCKNIX

# 内核：kernel.org 的 7.2 原版。主线 7.4 还没有 H616 的 LCD 通路和这个面板驱动，所以钉在 7.2。
LINUX_VERSION=7.2
LINUX_URL=https://cdn.kernel.org/pub/linux/kernel/v7.x/linux-7.2.tar.xz
LINUX_SHA256=f9fef3d14c0df53819026f4be74459835c2a0b0dcbf5b5bbd9ea19f0829402b3

# H700 的补丁里只拿亮屏、背光、存储、Wi‑Fi 要的。别的（休眠、摇杆、USB OTG、GPU）以后再看，理由见调研的补丁表。
# 顺序就是打的顺序。0008 和 0010 一起拿：0010 的设备树引用 0008 加的 &pwm。
LINUX_PATCHES="
0002-rg35xx-enable-HDMI-LCD.patch
0003-Update-sun8i_tcon_top.c.patch
0008-v8_20260804_james_hilliard1_introduce_allwinner_h616_pwm_controller.patch
0010-rg35xx-enable-pwm-backlight.patch
0110-v2_20250226_kikuchan98_drm_panel_add_generic_mipi_panel_driver.patch
0111-rg35xx-2024-use-panel-mipi-dpi-spi-driver.patch
0126-20241018_macroalpha82_rg35xx_add_additional_hardware_support.patch
0127-enable-mmc1-for-RG35XX-2024.patch
"

# 编进内核的固件：两版面板，加 Wi‑Fi。面板固件是 ROCKNIX 仓库里的二进制，没有文本源。
PANEL_FW="anbernic,rg34xx-sp-panel.panel anbernic,rg34xx-sp-v2-panel.panel"
LINUX_FIRMWARE_TAG=20260309
WIFI_FW=rtw88/rtw8821c_fw.bin

# U-Boot 和 BL31。
UBOOT_VERSION=v2026.01
UBOOT_URL=https://github.com/u-boot/u-boot/archive/v2026.01.tar.gz
UBOOT_SHA256=03bb43c58d2343ee48dd191e0f181f0108425b179d84519add3a977071c3f654
TFA_VERSION=v2.12.0
TFA_GIT=https://github.com/ARM-software/arm-trusted-firmware
