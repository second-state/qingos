# 第一台设备的硬件清单（2026-10-12，板子到货前写）

设备 = Arduino UNO Q + UNO Media Carrier + 微雪 8-DSI-TOUCH-A 触摸屏 + Modulino 三件套 + USB‑C 扩展坞。
每一行：部件、总线、归 MPU 还是 MCU、擎现在支持到哪。「待对」= 到货后对实物。来源在最后。

## 主板 UNO Q（ABX00162）

| 部件 | 型号 | 总线 / 接在哪 | 归谁 | 擎支持到哪 |
|---|---|---|---|---|
| MPU | 高通 QRB2210，4×Cortex‑A53 2.0 GHz，Adreno GPU | — | MPU | 擎跑在这。内核 qualcomm-linux `qcom-7.2`，`kernel.config` 开机要的全是 =y，只在 QEMU virt 里验过 |
| 内存 / eMMC | 官方推荐 4 GB 版；README 写 2 GB | — | MPU | **待对**：到货看 `free -m`、`lsblk`。状态分区用分区 69 |
| MCU | STM32U585，Cortex‑M33 160 MHz，2 MB Flash | 和 MPU 之间一条串口：主线内核 `/dev/ttyMSM1`（GENI uart2），Arduino 内核叫 `/dev/ttyHS1`；MCU 那头 Serial2 | MCU | 固件 firmware/qmcu，Mac 上编过。协议用 qmcu-sim 验过，真板**待对**串口名 |
| Wi‑Fi / 蓝牙 | WCBN3536A 模块（Wi‑Fi 5 双频，BT 5.1；芯片 WCN3988，ath10k） | Wi‑Fi 的固件跑在 modem DSP 上 | MPU | 内核编了（ath10k SNOC、Q6V5 远程处理器），固件到货从出厂系统拷。连热点是 qnet::wifi（纯 Rust 的 WPA2 握手），QEMU 模拟网卡上验过，真卡**待对** |
| USB‑C | dwc3 otg + usb-role-switch；连接器挂在 ANX7625 下 | 一个口。出厂 adb 在上面 | MPU | 主机侧（TCPM、ANX7625、QMP PHY）编进去了，没上板验。谈不拢有退路设备树 `-host.dtb` |
| Qwiic | I2C | 口在板边 | MCU | Modulino 由固件管 |
| UNO 排针 | — | D2 → GND 当静音开关 | MCU | 固件认 |
| 底部高速连接器 | JMEDIA、JMISC | 接 Media Carrier | MPU | 直通，主板信号都在 |
| 调试串口 | ttyMSM0，115200，**1.8 V** | JCTL 排针 4/6 脚 | MPU | 内核 console。串口线要 1.8 V 的 |
| RTC | PMIC 里的 | Media Carrier 的 VCOIN 可接纽扣电池 | MPU | 驱动编了。没电池，开机对 SNTP |
| 供电 | USB‑C 5 V / 3 A；或 VIN 7–24 V | 扩展坞或 Media Carrier 的 J13 | — | — |

## Media Carrier（ASX00083）

数据表 2026-10-07 第 2 版（加了 DSI 屏支持）。板子本身没有芯片级的功能：信号都从 UNO Q 的 JMEDIA / JMISC 引出来，
中间只有电平转换（TCA9406）和一颗 I2C 扩展（TCA9555，管摄像头电源使能和四颗 RGB 灯）。

| 部件 | 型号 / 参数 | 总线 / 接在哪 | 归谁 | 擎支持到哪 |
|---|---|---|---|---|
| 板子本身 | 叠在 UNO Q 上，JMEDIA + JMISC 各 60 针，直通 | — | — | 主板信号都在 |
| DSI0 | 22 针，**4 lane**，1.8 V | JMEDIA 的 SOC_MIPI_DSI0，直接到 QRB2210 的 DSI | MPU | 驱动编了（DRM_MSM、面板、控制芯片、CCI、goodix），设备树 `-screen.dts` 写了，**只编过没上板验** |
| 屏的 I2C（触摸、背光控制） | CCI_I2C0（SoC GPIO 22/23），1.8 V，经 TCA9406 转电平 | JMEDIA | MPU | 引脚图对过：走 CCI 第 0 路。内核 `i2c-qcom-cci` 编了，设备树开了 `&cci` |
| 屏的供电 | 数据表没写 DSI 口给几伏 | — | — | **待对**：屏要 5 V ≥0.8 A，看 FPC 针脚定义 |
| CSI0 / CSI1 | 各 22 针 4 lane，IMX219 | JMEDIA | MPU | 不用 |
| 音频 | 3 个 3.5 mm：麦克风 + 耳机合一（TRRS，带 HS_DET）、Line out、Ear out。**只是走线**：信号经 JMISC 到**主板上的编解码** | JMISC | MPU | **没开**：主板编解码走 LPASS，内核里 LPASS 没编（README）。接通要做的事不小。先用 USB 声卡 |
| 数字麦 / I2S | SOC_GPIO_98–101：DMIC 或 MI2S0 | JMISC | MPU | 不用 |
| I2C | CCI（MPU，1.8 V）和 MCU 的 I2C4（3.3 V） | — | 两边 | — |
| GPIO | SoC 1.8 V、MCU 3.3 V；MCU 的 PSSI 并口 | JMISC | 两边 | 不用 |
| 电源 | 主要从 UNO Q 来；J13 可接 7–24 V DC 给大负载；VCOIN 3 V 纽扣电池给主板 RTC | — | — | 屏加上之后看 USB‑C 5 V / 3 A 够不够。不够接 J13 |
| 四颗 RGB 灯 | 经 TCA9555 扩展，I2C | — | MPU | 不用 |

## 屏：微雪 8-DSI-TOUCH-A

| 项目 | 值 | 对擎的意思 |
|---|---|---|
| 分辨率 | 800×1280，IPS，**竖屏** | 设计稿是 1280×800 横的。要定旋转在哪做：内核 panel orientation，还是 qscreen 自己转 |
| 面板驱动 IC | JD9365 | 面板驱动待调研 |
| 控制芯片 | I2C 地址 0x45，寄存器 0x86 调背光 | 和树莓派官方屏一个路数。内核要有对应的面板驱动 |
| 触摸 IC | GT9271，十点电容 | 内核 goodix 驱动（`CONFIG_TOUCHSCREEN_GOODIX`）。**待对**中断脚和 I2C 地址 |
| DSI | 2 lane，22 针 FPC | Media Carrier 的 22 针 4 lane 口，用两条 |
| 供电 | 5 V，≥0.8 A | 从哪取电**待对**（Media Carrier 的 DSI 口带不带 5 V） |
| 树莓派上的 overlay | `vc4-kms-dsi-waveshare-panel-v2,8_0_inch_a` | 参考它的设备树节点写我们的 |

## 配件（Qwiic 串起来，归 MCU）

| 部件 | 作用 | 擎支持到哪 |
|---|---|---|
| Modulino Pixels | 8 颗灯 = 灯环 | 固件画，协议验过 |
| Modulino Buttons | A 确认 / B 常设 / C 取消·静音 | 同上。真键接上之后 qing.toml 的 `keys` 改回 false |
| Modulino Distance | ToF，报「有人走近」 | 同上 |

## 扩展坞上的（归 MPU，USB）

| 部件 | 擎支持到哪 |
|---|---|
| 有线网卡 AX88179 / RTL8152 / CDC‑ECM | 驱动编了，没上板验 |
| USB 声卡（麦克风 + 喇叭口） | 音频进程 qaudio 认 ALSA 第一块声卡。Media Carrier 的 3.5 mm 能用的话就不要它 |
| U 盘 `/dev/sda` | 放 qing-data.squashfs（字体）也行 |

## 到货第一天对的顺序

1. `image/board/unoq/first-boot.sh`：记出厂的样子（cmdline、启动项、串口名、分区、`/dev/dri`、输入设备）。
2. 出厂系统里看屏：`ls /dev/dri`、`cat /proc/bus/input/devices`、`dmesg | grep -iE "dsi|panel|goodix|jd9365"`，记下 compatible 和 overlay 名。
3. 装擎的启动项，不设默认。串口上看开机。
4. 网、控制台、MCU 串口、声卡，按 README 那张表。
5. 屏：按调研文档加内核配置和设备树，重出镜像，升级进去。

## 来源

- UNO Q 产品页：https://docs.arduino.cc/hardware/uno-q/ （引脚图 https://arduino.cc/resources/pinouts/ABX00162-full-pinout.pdf，原理图 https://arduino.cc/resources/schematics/ABX00162-schematics.pdf）
- Media Carrier 产品页：https://docs.arduino.cc/hardware/uno-media-carrier/ ；数据表（27 页，2026-10-07 第 2 版）https://docs.arduino.cc/resources/datasheets/ASX00083-datasheet.pdf ；原理图 https://docs.arduino.cc/resources/schematics/ASX00083-schematics.pdf
- 微雪屏 wiki：https://www.waveshare.com/wiki/8-DSI-TOUCH-A
- 板上已经对过账的驱动：本目录 README.md「驱动对过账了」一节，`dt-audit.py`
