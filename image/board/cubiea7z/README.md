# 板子 cubiea7z：Radxa Cubie A7Z

全志 A733：2 个 A76 加 6 个 A55，NPU 3 TOPS，1 GB LPDDR4，PMIC 是 AXP318W，从 TF 卡起。
产品 VibeMochi（私有仓库 longzhi/vibemochi）用这块板。dragon 手上那块是 V1.1（12-05 更正，先前记成了 V2.00）：一个 4 lane 的 CSI，没有 DSI。

## 现在到哪了（2026-12-05）

- 内核和设备树编得过：主线 7.3 加 `linux-patches/` 的 59 个补丁。
- USBC2 当 USB 2.0 主机（12-05 加的，没上板）：接 USB 声卡，VibeMochi 的麦克风阵列插在这里。
- SD 卡镜像出得来：厂商的引导链加 QingOS 的分区。
- **还没上板**。第一个目标：串口出内核日志，qinit 起来。

## 出镜像、写卡

```sh
BOARD=cubiea7z MACHINE=headless ARCH=arm64 image/docker/build.sh
```

产物在 `image/out/cubiea7z/qing-cubiea7z.img`。第一次会下 Radxa 的官方镜像（约 1.1 GB），只取它的前 16 MiB。
写卡前先用 `diskutil list` 看清是哪块盘：

```sh
sudo dd if=image/out/cubiea7z/qing-cubiea7z.img of=/dev/rdiskN bs=4m
```

这份镜像里有厂商的二进制，不能发给别人。

## 串口

调试串口是 UART0，在 40 针排针上，115200 8N1，3.3 V。

| 排针 | 接 USB 转串口的 |
|---|---|
| 8（UART0_TX） | RXD |
| 10（UART0_RX） | TXD |
| 6（GND） | GND |

VCC 不接。内核的控制台是 `ttyS0`。

## 补丁

7.3 没有 A733。补丁分两类，按文件名的顺序打：

1. sunxi 的树 `sunxi/for-next`（2026-12-05 是 e100b2aed274）里 A733 的时钟、引脚驱动。
   取法：在 v7.3 上 cherry-pick `v7.3..sunxi/for-next` 里改 `drivers/clk/sunxi-ng`、`drivers/pinctrl/sunxi`、
   `drivers/rtc/rtc-sun6i.c`、`drivers/mfd/axp20x*`、`drivers/regulator/axp20x-regulator.c` 的提交。
   `ccu_div.h` 的 `_FEAT` 宏是合并时进来的，单独取（最后一个补丁）。
2. 邮件列表上还没合的（patchwork 的系列号）：
   - 1209972 留着 SCP 固件的总线时钟、1222998 msi-lite0 时钟常开；
   - 1224316 AXP318W（v9）；
   - 1223716 引脚自动电压（v4）、1230084 IRQ 组编号（v4）、1207274 读 IRQ 线不切复用；
   - 1227988 串口的绑定（v3）；
   - 1230843 A733 和 Cubie A7A、A7S、A7Z 的设备树（v7）。
   - 1226113 PCK-600 电源域的节点；1226301 USB 3.0（v2）里 USB 2.0 主机要的 8 个（u2phy、DWC3、xHCI、时钟）。
     u2phy 驱动那个补丁的 Kconfig、Makefile 改了上下文：原来跟在 combophy 后面，那组（1226284）没打。
     dwc3 和 u2phy 两个节点不在补丁里，写在 `qing-cubie-a7z.dts`，去掉了 USB3 的 combophy。
   - 不用的：1133227 的 RTC 补丁已经在 sunxi 的树里；1197576 被 1222998 盖住。

上游合进主线以后，这里的补丁一个个删掉。换内核版本时按上面的取法重做。

## 引导链

先用厂商的：官方镜像（`versions.sh` 的 `RADXA_IMG`）的 boot0 在卡的 128 KiB，U-Boot 包在 12 MiB。
U-Boot 是厂商的 2018.07，找不到 `extlinux/extlinux.conf` 就跑启动分区上的 `boot.scr`（`boot.cmd`）。
`boot.scr` 选槽，次数存在启动分区的 `uboot.env`，和 rg34xxsp 一样（ADR 0060）。
不用 `saveenv`：厂商的 U-Boot 把环境存到它自己的 `env` 分区（官方镜像的固件里有 `Writing to env...`），这张卡上没有那个分区。
`boot.cmd` 用 `load` 加 `env import -c` 读，用 `env export -c` 加 `fatwrite` 写。这几个命令厂商的 U-Boot 里都有（2026-12-05 在官方镜像的固件里查过字符串）。
2018.07 有两个坑，`boot.cmd` 里都绕开了：`fatwrite` 的文件名不能带 `/`；`env export -c` 不看 `-s`，CRC 按厂商编译时的环境大小算，脚本读回去试出这个大小。
这份脚本在主线 U-Boot v2018.07（qemu_arm64，环境 64 KiB 和 128 KiB 各编一份）里验过：换槽、次数用完重置、CRC 坏了用默认值、写出的文件 qbootenv 读得对。
厂商的 BL31 在 DRAM 的 0x48000000，占 16 MiB。`qing-cubie-a7z.dts` 把这段留出来。

以后换成自己编的：DockSeed/a733-bootchain（GPL-2.0，BL31 编源码、放在 SRAM）。它只做了 A7S。
A7Z 要改的：DRAM 是 LPDDR4 不是 LPDDR5，厂商的 ddr.bin 认不认还不知道；看门狗要设备树接上。

## V2.00 和 v1.11

2026-12-05 对了两版原理图（Radxa 文档的下载页）。设备树用到的几样两版一样：
LDO 输入的 SY8089、TF 卡检测脚 PF6、调试串口 PB9 和 PB10。
V2.00 多了一个 MIPI DSI 和 CSI 合用的排线座，带触摸的中断和复位脚，背光升压是 SY7203。设备树还没写它。

## 还没做

- 上板。设备树的作者在 A7Z v1.11 上验过，和 dragon 手上那块是同一版。
- A/B 两个槽在板子上验：第一次开机写出 `uboot.env`，坏槽三次后退回，在线升级换槽。
- 上板验 USB：插 XVF3800，认出 6 声道。Type-C 的 CC 芯片（ET7304Y）没接，VBUS 一直给。
- Wi‑Fi、屏、摄像头、NPU。
