# 板子 cubiea7z：Radxa Cubie A7Z

全志 A733：2 个 A76 加 6 个 A55，NPU 3 TOPS，1 GB LPDDR4，PMIC 是 AXP318W，从 TF 卡起。
产品 VibeMochi（私有仓库 longzhi/vibemochi）用这块板。dragon 手上那块是 V1.1（12-05 更正，先前记成了 V2.00）：一个 4 lane 的 CSI，没有 DSI。

## 现在到哪了（2026-12-06）

- 内核和设备树编得过：主线 7.3 加 `linux-patches/` 的 66 个补丁。
- 在线升级补了三个洞（12-06，没上板）：看门狗、次数存两份、新装的槽要取到发布清单（ADR 0060、0069）。见下面「引导链」。
- 排针上的 I2S0（12-05 加的，没上板）：VibeMochi 的收音和功放。见下面「声音」。
- USBC2 当 USB 2.0 主机（12-05 加的，没上板）。VibeMochi 原来用它接麦克风阵列，后来改走 I2S0（产品的 ADR 0007）。补丁先留着。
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

7.3 没有 A733。补丁分三类，按文件名的顺序打：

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
   - 1229706 A733 I2S 的绑定（回退到 R329，驱动不用改）。
3. 主线 7.4-rc1 收下的：A733 的 DMA（`sun6i-dma`，0060 到 0064，torvalds/linux 的 3b18c8e46076 起 5 个提交）。
   - 不用的：1133227 的 RTC 补丁已经在 sunxi 的树里；1197576 被 1222998 盖住。

上游合进主线以后，这里的补丁一个个删掉。换内核版本时按上面的取法重做。

## 声音

排针上的 I2S0 接收音和功放，A7Z 当主。设备树的 `sound` 节点是 audio-graph-card2：一个 I2S0 接两个 codec，放音只走功放，收音只走麦克风。

| 排针 | 脚 | 用途 |
|---|---|---|
| 12 | PB5 | BCLK |
| 35 | PB6 | LRCK |
| 40 | PB7 | DOUT0，接功放 |
| 38 | PB8 | DIN0，接收音 |
| 36 | PB4 | MCLK，不接 |

- 地址、中断、DMA 请求号取自 A733 用户手册 V1.00（Allwinner 在 GitLab 的 tina5.0_aiot/product/docs）：I2S0 在 0x02532000，中断 74（SPI 42），DRQ 3；DMA 在 0x04601000，中断 143（SPI 111）。
- 复用值 3 取自厂商的 `pinctrl-sun60iw2.c`。
- 一个声道 32 位一槽，BCLK = 64 × 采样率。I2S 驱动要求收和放同一个采样率：用 48 kHz。
- 收音是两个 PDM 麦克风经 ADAU7002（PDM 转 I²S），没有控制线。每个声道 20 位有效，左对齐在 32 位槽里。
- 隐私开关关着时麦克风没电，ADAU7002 解出来是两声道恒定的负满幅，不是 0。音频进程要把它当成「没在听」（还没做）。
- 功放 MAX98357A 要求 BCLK 的低频抖动小于 0.5 ns RMS。手册表 4-2 给 PLL_AUDIO1 的抖动要求是 200 ps 峰峰值（典型频率 3.072 GHz，和设备树定的一样），远小于它。要上板用示波器量过才算数。
- 上板先看：`/proc/asound/cards` 里有 `mochi`，放一段声音功放出声，录两声道左右各是一个麦克风。

## 引导链

先用厂商的：官方镜像（`versions.sh` 的 `RADXA_IMG`）的 boot0 在卡的 128 KiB，U-Boot 包在 12 MiB。
U-Boot 是厂商的 2018.07，找不到 `extlinux/extlinux.conf` 就跑启动分区上的 `boot.scr`（`boot.cmd`）。
`boot.scr` 选槽（ADR 0060）。次数不存在启动分区上，存在分区外的两份里（ADR 0060 第 7 条，12-06 改）：
每次开机都写，写 FAT 时断电会坏整个启动分区。

| 卡上的位置 | 放什么 |
|---|---|
| 16 MiB | 次数的 A 份（扇区 0x8000） |
| 20 MiB | 次数的 B 份（扇区 0xA000） |
| 24 MiB 起 | 分区 1，启动分区 |

分区 3（类型 0xDA）盖住 16 到 24 MiB，qbootenv 照它找。官方镜像的第一个分区也从 16 MiB 起，厂商的引导链不用这一段。
每份里还存 `FDT_FILE`（这台用的设备树）：在线升级写槽前要读它，没有就不装。
不用 `saveenv`：厂商的 U-Boot 把环境存到它自己的 `env` 分区（官方镜像的固件里有 `Writing to env...`），这张卡上没有那个分区。
`boot.cmd` 用 `mmc read` 加 `env import -c` 读，用 `env export -c` 加 `mmc write` 写（命令写成 `${devtype} read`，QEMU 里是 `scsi`）。
`env export -c` 不看 `-s`（2018.07 的坑）：CRC 按厂商编译时的环境大小算，脚本读回去试出这个大小。
`boot-test/run-tests.sh` 在主线 U-Boot v2018.07（qemu_arm64，环境 64 KiB 和 128 KiB 各编一份）里验这份脚本：
新卡、换槽、次数用完重置、一份写坏用另一份、两份都坏用默认值、qbootenv 写的那份。

`boot.scr` 起内核前开看门狗（16 秒，最长）。内核的驱动看到它开着就接着喂，最多替 qinit 喂 60 秒（`WATCHDOG_OPEN_TIMEOUT`）。
看门狗的节点上游还没有，照 patchwork 15034561 写（A733 的和 A523 的一样，作者在 A733 上验过复位）。
`boot.scr` 和卡的分区，在线升级都换不了：第一批出厂前要在板子上验过。

厂商的 BL31 在 DRAM 的 0x48000000，占 16 MiB。`qing-cubie-a7z.dts` 把这段留出来。

以后换成自己编的：DockSeed/a733-bootchain（GPL-2.0，BL31 编源码、放在 SRAM）。它只做了 A7S。
A7Z 要改的：DRAM 是 LPDDR4 不是 LPDDR5，厂商的 ddr.bin 认不认还不知道。

## V2.00 和 v1.11

2026-12-05 对了两版原理图（Radxa 文档的下载页）。设备树用到的几样两版一样：
LDO 输入的 SY8089、TF 卡检测脚 PF6、调试串口 PB9 和 PB10。
V2.00 多了一个 MIPI DSI 和 CSI 合用的排线座，带触摸的中断和复位脚，背光升压是 SY7203。设备树还没写它。

## 还没做

- 上板。设备树的作者在 A7Z v1.11 上验过，和 dragon 手上那块是同一版。
- A/B 两个槽在板子上验：第一次开机写出次数的两份，坏槽三次后退回，在线升级换槽。
- 上板验看门狗：`boot.scr` 开了以后内核接得住（不在 16 秒时重启）；停喂真的复位（`qing.watchdog_stop=`，见 image/watchdog-test.sh）。
- 上板验 I2S0：DMA 在 A733 上第一次跑我们的内核；音频 PLL 能不能定在 3072 MHz。
- 上板验 USB：插一个 USB 设备，认得出就行。Type-C 的 CC 芯片（ET7304Y）没接，VBUS 一直给。
- Wi‑Fi、屏、摄像头、NPU。
