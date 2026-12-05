# A733 的摄像头、麦克风和 MCU 串口：主线上到哪了（2026-12-05）

板子：Radxa Cubie A7Z **V1.1**（一个 4 lane 的 MIPI CSI 座，没有 DSI）。内核：主线 v7.3 加 `image/board/cubiea7z/linux-patches/` 的 51 个补丁。
V2.00 的差别只有一条：多一个 4 lane 的 CSI 座（CAM1，接 mipi1 和 TWI3）和一个 DSI。

## 结论

1. **摄像头整条路主线都没有。** A733 的 MIPI 接收、CSI、ISP 都是新的 IP，和 A523 一样，和主线的 sun6i 系列寄存器不同。要自己写四个驱动。
2. **IMX662 有人在提，没合。** 走 Dave Stevenson 的 `sony-starvis2` 系列（v7）。v7.3 里已经有 `imx678.c`，这是它的底子。HDR 都没做。
3. **HDR 先用 Clear HDR，不用 2 帧 DOL。** Clear HDR 在传感器里合成一帧，CSI 只收一路。DOL 要虚拟通道、TDM、ISP 的 WDR，三样都得自己写。
4. **3A 和调参在厂商的闭源库里**（`libisp.so`、`libAWIspApi`）。内核的 vin 是 GPL，能读。3A 要自己写。
5. **感知进程可以先不用 ISP。** 收 RAW，在 qsense 里降采样、去马赛克，曝光自己调。这样摄像头只剩三个驱动。
6. **声音能用主线驱动。** A733 的 I2S 和 R329/A523 同一套寄存器，`sun4i-i2s` 认。DMA 驱动已被 dmaengine 收下，不在 v7.3，要挑 5 个补丁。
7. **"I2S 上 16 kHz 6 声道" 不成立。** I2S 一根数据线两个声道。XVF3800 出 6 声道靠"打包"：48 kHz 立体声里塞 6 路 16 kHz。A733 当主。
8. **STM32 用 UART2（排针 7、11，流控 29、31）或 UART4（16、18）。** 节点在 A733 的 dtsi 补丁里都有，板子的 DTS 只要加引脚组。

## A. 摄像头的通路

**A733 和 A523 用同一套摄像头 IP。** 厂商 vin 的 Makefile 里，`SUN60IW2`（A733）和 `SUN55IW3`（A523）选的文件一样：
`combo_csi`（MIPI 接收）、`isp600`、`tdm200`、`vipp200`、`dma140`
（[vin/Makefile](https://github.com/radxa/allwinner-bsp/blob/cubie-aiot-v1.5.0/drivers/vin/Makefile)）。
所以 A523 上的工作能直接搬，反过来也一样。

**主线现状（v7.3、linux-media patchwork 到 12-05）：**

| 块 | 主线有的 | 合不合用 | 状态 |
|---|---|---|---|
| D-PHY（`0x05810000`） | `phy-sun6i-mipi-dphy` | 不合：A523 的接收 PHY 要配顶层的 LDO、VREF、终端电阻校准 | 没人提到主线 |
| MIPI CSI-2（combo port，`0x05811000` 起，步长 0x400） | `sun6i-mipi-csi2`、`sun8i-a83t-mipi-csi2` | 寄存器不同；只能借 V4L2 的骨架 | 没人提 |
| CSI（CCU `0x05800000`、TOP `0x05800800`、parser `0x0582x000`、DMA `0x0583x000`） | `sun6i-csi` | 寄存器全不同；能借 bridge、capture 两层 | 没人提 |
| ISP（`0x05900000`，isp600） | staging 的 `sun6i-isp`（V3s） | 同一家的思路（参数写进 DRAM 的 load 缓冲），寄存器不同 | 没人提 |
| 电源域 PD_VI | `sun55i-pck600` | 合用 | A733 的节点在提（[series 1226113](https://patchwork.kernel.org/project/linux-arm-kernel/list/?series=1226113)） |
| IOMMU | `sun50i-iommu` 不认 A733 | CSI、ISP 的 master 开机是旁路，用 `dma-contig` 加 CMA 就行 | 不用做 |

`sun6i-csi` 最近只有通用的修补（Paul Kocialkowski 05-18 的 16 个，Arash Golgol 的 active state），都不涉及 A523/A733。

**有人做通过：** tcmichals 在 Cubie A7A 上（主线 7.1）跑通了 OV5647 → CSI-2 → CSI → `/dev/video0`，1080p30 RAW10，没丢帧。
后来又写了 `sun60i-isp` 和 libcamera 的 pipeline 加 IPA（[cubie-a5e 的调试记录](https://github.com/tcmichals/cubie-a5e/blob/main/docs/platforms/CUBIE_A7A_DEBUG_LOG.md)，代码在 [linux-cubie 的 `a7a_remoteproc_camera_usb` 分支](https://github.com/tcmichals/linux-cubie/tree/a7a_remoteproc_camera_usb)）。
这是个人的树，没人审过，自述和代码有对不上的地方。只当参考，不直接用。它的代码量能拿来估：

| 要写的 | 他的行数 | 我们要另做的 |
|---|---|---|
| D-PHY 驱动（新） | 约 360 | 无 |
| CSI-2：在 `sun6i-mipi-csi2` 里加变体 | 约 200 加重构 | DOL 要开 VC1 |
| CSI：parser、TOP、DMA 的后端 | 约 600 加重构 | 上游可能要单独一个驱动，问维护者 |
| ISP | 约 1000 加 13 KB 的表 | uAPI 头、libcamera 的 pipeline 和 IPA |

坑（他踩过的）：DTS 要给 CSI 的三个节点挂 `PD_VI`，不然寄存器读出来全是 0；CSI_TOP 和 ISP 的时钟要 600 MHz，120 MHz 时 MIPI 的 FIFO 溢出。

**厂商源码能读。** `radxa/allwinner-bsp` 的 `drivers/vin/` 头上写着 GPL-2.0，isp600 的寄存器表（`isp600_reg.h`、`isp600_reg_cfg.c`）在里面
（[vin-isp/isp600](https://github.com/radxa/allwinner-bsp/tree/cubie-aiot-v1.5.0/drivers/vin/vin-isp/isp600)）。
A733 的数据手册和用户手册 2025-07 起不要 NDA（[CNX](https://www.cnx-software.com/2025/07/07/allwinner-a527-t527-and-a733-datasheets-user-manuals-and-linux-sdk-released/)）。

**3A 是闭源的。** 厂商的流程是 `libisp.so`（ISP602 分支）加 `libisp_ini.so`，只有二进制，IMX415 的调参也在库里
（[Radxa 论坛：A7Z + IMX415](https://forum.radxa.com/t/cubie-a7z-camera-4k-imx415-continuous-capture-is-unusable-isp-runs-a-2-frame-dol-stitch-with-only-one-buffer/31224)，
[A5E + IMX219 配置名对不上](https://forum.radxa.com/t/cubie-a5e-camera-8m-219-imx219-isp-config-name-mismatch-causes-color-artifacts-at-1080p/30796)）。
用主线就得自己写 AE、AWB 和调参。厂商的 sensor 列表里也没有 IMX662。

**2 帧 WDR 在 A733 上怎么走：** 厂商代码里 2F-DOL 只能在 `tdm_rx0` 加 `tdm_rx1` 上，长短两帧先进 TDM，再进 ISP 合成
（[vin_tdm.c](https://github.com/radxa/allwinner-bsp/blob/cubie-aiot-v1.5.0/drivers/vin/vin-tdm/vin_tdm.c) 的 `tdm_check_wdr_mode`）。
数据手册写 ISP 在线 8 MP@30 时支持 2F-WDR。主线要做 DOL，得再写 TDM（厂商这个文件 88 KB），CSI-2 要分 VC。

**V1.1 的 CSI 座（推断，要对原理图）：** Radxa 的 A7Z 摄像头 overlay 都叫 CAM2，不分版本：
走 `mipi0`、`csi0`，I2C 是 TWI4（PE10、PE11），PE12 是 PWDN，PE13 是 RESET，PE、PK、MCSI 三组脚接 BLDO1 1.8 V
（[camera-4k-415-cam2.dtso](https://github.com/radxa-pkg/radxa-overlays/blob/main/arch/arm64/boot/dts/allwinner/overlays/cubie-a7z-radxa-camera-4k-415-cam2.dtso)）。
overlay 里没有 MCLK 脚。Radxa 的模组可能自带晶振。IMX662 模组要 24、37.125 或 74.25 MHz 的 INCK：没有晶振就得从 A733 引 MCLK，先看原理图。
12-05 VibeMochi 的会话对了 V1.11 原理图第 10 页：J5（31 针、0.3 mm、四 lane）第 20 脚 CAM0-CLK 接 MCSI-MCLK，座上有 MCLK。
原理图上 I2C 写的是 TWI3（第 24、25 脚），和上面 overlay 推断的 TWI4 对不上，写设备树时以原理图为准，上板再核。复位第 27 脚，待机第 23 脚。

## B. IMX662 驱动

- v7.3 有 `drivers/media/i2c/imx678.c`（Ideas on Board，2026）。IMX662 是同一代（Starvis 2）。
- Dave Stevenson 把 imx678 改成通用的 `sony-starvis2`，加 IMX662、675、585、832、676。v7，2026-10-29，还没合
  （[cover](https://lore.kernel.org/r/20261029-media-starvis2-v7-0-b33a1332fdfc@raspberrypi.com)，
  [IMX662 那个补丁](https://patchwork.kernel.org/project/linux-media/patch/20261029-media-starvis2-v7-11-b33a1332fdfc@raspberrypi.com/)）。
  支持 2、4 lane，INCK 24、37.125、74.25 MHz。
- Alexander Shiyan 03-12 单独提的 imx662 被这个系列取代（[讨论](https://ratatoskr.run/linux-media/2026/03/8250725/t)）。
- libcamera 那边有 IMX662 的传感器属性补丁（[patch 27390](https://patchwork.libcamera.org/patch/27390/)）。
- **HDR 都没做。** 讨论里 Jai Luthra 说 DOL 和 DSS 要用 VC 或嵌入行分长短帧；Laurent Pinchart 说 IMX908 的 Clear HDR 结构又不一样。
  V4L2 有 streams 和 routing 能表示多个 VC，但没有一个主线 sensor 驱动做了 DOL。Sakari 的"通用 RAW 传感器模型"还在改。
- 我们要加的：Clear HDR 的寄存器表和一个选模式的控件，写进 `sony-starvis2`，跟着这个系列提。Clear HDR 出的位深和压缩曲线要看 IMX662 的数据手册。

## C. 声音：I2S、DMA、XVF3800

**I2S：** A733 有 5 个 I2S（`0x02532000` 到 `0x02536000`）。厂商的 A733 和 A523 平台文件只差时钟，核心驱动共用
（[snd_sun60iw2_i2s.c](https://github.com/radxa/allwinner-bsp/blob/cubie-aiot-v1.5.0/drivers/sound/platform/platforms/snd_sun60iw2_i2s.c)）。
主线：A523 用 `sun55i-a523-i2s` 加回退 `sun50i-r329-i2s`（[Chen-Yu Tsai 的系列](https://patchew.org/linux/20251027125655.793277-1-wens@kernel.org)）。
A733 的绑定 12-02 有人提了，同样回退到 R329（[patch](https://patchwork.kernel.org/project/alsa-devel/patch/20261202150416.174091-1-tien.nguyenminh@embeddedlinux.blog/)）。
v7.3 的 R329 变体：4 根 DIN、4 根 DOUT，TDM，主从都行。时钟和复位在我们的 CCU 补丁里都有（`CLK_I2SPCM0`、`RST_BUS_I2SPCM0`、`CLK_PLL_AUDIO0_4X`）。
要做的只有 DTS：i2s 节点、引脚组、声卡。

**DMA：** A733 的 DMA（`0x04601000`）中断寄存器布局变了，`sun6i-dma` 原来不认。
Yuanshen Cao 的 v5（2026-08-26，在 A7Z 上测过）patchwork 标 accepted，接手的是 vkoul
（[series 1151809](https://patchwork.kernel.org/project/linux-dmaengine/list/?series=1151809)）。v7.3 的 `sun6i-dma.c` 里没有，要挑 5 个补丁。I2S0 的 DRQ 是 3。

**排针上的 I2S0（厂商 overlay 写的，[i2s0-2ch.dtso](https://github.com/radxa-pkg/radxa-overlays/blob/main/arch/arm64/boot/dts/allwinner/overlays/sun60iw2p1-i2s0-2ch.dtso)）：**
MCLK 36（PB4）、BCLK 12（PB5）、LRCK 35（PB6）、DOUT0 40（PB7）、DIN0 38（PB8）。复用值都是 3。

**XVF3800 那头（[XMOS 数据手册](https://www.xmos.com/documentation/XM-014888-PC/html/modules/fwk_xvf/doc/datasheet/05_device_interfaces.html)）：**
- INT 固件里 XVF3800 是 I2S 从，A733 出 BCLK 和 LRCK。BCLK = 64 × fs，每个采样 32 位，只有 16 kHz 和 48 kHz。
- DATA0 进：主机给的参考声（要播的声音）。DATA1 出：处理后的声音给主机。DATA2 出：给 DAC，功放在 XVF3800 那边。
  所以 A733 的 DOUT0 接 DATA0，DIN0 接 DATA1。MCLK 可以不接：XVF3800 能用 BCLK 锁自己的 PLL。
- 一根数据线只有左右两个声道。要 6 路（参考、处理后、4 个麦克风），XMOS 的做法是打包：主机跑 48 kHz，
  `AUDIO_MGR_OP_PACKED 1 1` 加 `AUDIO_MGR_OP_ALL`，6 路 16 kHz 塞进立体声流，主机再拆
  （[Testing the Software](https://www.xmos.com/documentation/XM-014888-PC/html/modules/fwk_xvf/doc/programming_guide/04_testing_the_software.html)）。
  打包的格式要读 XMOS `packing` 工具的源码。拆包放在音频进程里。
- Seeed 发的 6 声道固件只走 USB（`..._16k6ch.bin`）；它的 I2S 从固件是 16 kHz 两声道（[Seeed wiki](https://wiki.seeedstudio.com/respeaker_xvf3800_introduction/)）。
  XVF3800 的固件给源码，可以自己编 48 kHz 的 INT 版本。
- 控制走 I2C（地址 0x2C，100 kHz）或 SPI，编固件时二选一。

**Linux 这头不需要 XVF3800 的驱动。** 主线只有 XVF3500 的 USB 绑定，没有 I2S 的 codec。
先验收：`simple-audio-card` 加 `dmic-codec`，只收（S32_LE，1 到 8 声道，任意采样率）。
要收要播：写一个 `xmos,xvf3800` 的 codec 桩（约 100 行，两个方向、带复位脚和电源），往上游提。

**另一条路：** XVF3800 用 USB 接 A733，6 声道直接是 UAC，Linux 的 `snd-usb-audio` 就认。
代价是要 A733 的 USB（11-30 的 v2，[series 1226116](https://patchwork.kernel.org/project/linux-arm-kernel/list/?series=1226116)），硬件也要改。

## D. 排针上的串口（复用值取自厂商的 [pinctrl-sun60iw2.c](https://github.com/radxa/allwinner-bsp/blob/cubie-aiot-v1.5.0/drivers/pinctrl/pinctrl-sun60iw2.c)）

| 串口 | 排针（TX/RX） | 脚 | 复用 | 和谁冲突 |
|---|---|---|---|---|
| UART0 | 8 / 10 | PB9 / PB10 | 2 | 调试串口，占着 |
| UART2 | 7 / 11，RTS 29、CTS 31 | PB0 / PB1，PB2 / PB3 | 2 | TWI0（PB2、PB3） |
| UART3 | 5 / 3 | PJ22 / PJ23 | 4 | TWI3、TWI7 |
| UART3（另一组） | 28 / 27 | PD16 / PD17 | 7 | TWI2 |
| UART4 | 16 / 18 | PJ24 / PJ25 | 4 | SPI3 |
| R_UART0 | 13 / 15 | PL6 / PL7 | 3 | S-SPI0 |

- A733 的 dtsi 补丁（patchwork 1230843）有 `uart0` 到 `uart6`、`r_uart0`、`r_uart1`，都是 `disabled`。用的是 `snps,dw-apb-uart`，主线 8250_dw 认。
- A733 的 pinctrl 从 DT 取复用值。板子的 DTS 要写引脚组加 `allwinner,pinmux`，照 `uart0_pb_pins` 的写法。
- 没有 DMA 节点时串口走中断。STM32 用 1 Mbit/s 以内没问题。
- 推荐 UART2：有硬件流控，和 I2S0、摄像头的脚都不冲突。PJ 组的电压靠 1223716 的自动检测补丁。

## E. 先做什么、最大的坑

顺序：
1. 板子先起来（README 的"还没做"），确认 AXP318W 的 BLDO1 能开。
2. STM32 的串口：只改 DTS，一天。
3. 声音：挑 DMA 的 5 个补丁，写 I2S0 和声卡的 DTS，XVF3800 用 48 kHz 打包，音频进程里拆包。
4. 摄像头 RAW：D-PHY、CSI-2、CSI 三个驱动加 `sony-starvis2`，出 `/dev/video0`。照 tcmichals 的路子，用厂商源码核寄存器。
5. qsense 直接吃 RAW：降到 960×540，自己调曝光和增益。先不碰 ISP。
6. Clear HDR：加到 `sony-starvis2`，qsense 里按曲线解压。
7. 画质不够再写 ISP 和 3A；DOL 最后做，或者不做。

最大的坑：
- **ISP 和 3A 的量最大**，又没有调参工具。感知进程不一定要它，先证明不要。
- **CSI 的驱动形态要维护者点头**：塞进 `sun6i-csi` 还是新开驱动。早发 RFC 问，别写完再改。
- **CAM 座的 I2C 是 TWI3 还是 TWI4**：原理图和 overlay 不一样（见 A 节）。MCLK 已在原理图上核过。
- **XVF3800 的打包格式**没有公开的规格，要读源码；48 kHz 的 INT 固件要自己编。
- 上游的依赖多：DMA、DTS（v7）、AXP318W、USB 都还没进主线，换内核版本时每个都要重挑。
