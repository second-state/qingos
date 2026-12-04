# 码客龙 Long Mini 的屏和触摸：在主线里写原生驱动的计划（2026-11-24）

dragon 2026-11-24 定：屏走主线原生的 DRM 驱动，不走「U-Boot 点屏、Linux 用 simpledrm 接着画」那条省事的路。
这份是动手以前的计划。只读了资料，一行驱动都没写，没上板。每条结论标「查实」（在源码里看到）或「推断」。

资料都在 `image/out/ref/screen-1124/`（不进仓库，下面叫 REF）：出厂设备树的反编译、面板的初始化命令、厂商内核和 U-Boot 的显示驱动、
Espressif 的触摸驱动、上游两组没合的补丁。主线树是 `image/out/musepipro-src/linux-v7.3`（下面叫 K）。

## 硬件（查实，出厂设备树）

| 部件 | 是什么 |
|---|---|
| 屏 | MIPI DSI，面板 ST77926，320×480 竖的，视频模式，RGB888，初始化 61 条 DCS 长写 |
| 时序 | hfp 30、hsync 10、hbp 30；vfp 280、vsync 4、vbp 24；像素时钟 20.48 MHz（按这组数算是 66.6 Hz，设备树写 60） |
| 面板的脚 | 复位 GPIO 81；两路上电使能 GPIO 82、83；1.2 V 是电源芯片的一路（出厂叫 LDO5，主线里推断是 `dldo1`） |
| 背光 | PWM14，GPIO 44，周期 2000 ns |
| DPU | `0xc0340000`，出厂设备树叫它 `spacemit-saturn`、`saturn-le` |
| DSI 主机和 D-PHY | `0xd421a800`，同一个窗口 |
| 触摸 | 和屏是同一颗 ST77926。I2C1（`0xd4011000`，GPIO 56、57）的 `0x55`，中断 GPIO 58，复位 GPIO 114 |

lane 数没定：DSI 主机读的属性是 1，另两处写着 4 和 2，互相矛盾。上板读寄存器。

## 三个结论

1. **DPU：K1 和上游在审的 K3 是同一族（Saturn），寄存器是两代布局。不能只加一个 compatible，K1 要自己的后端和字段表。**
   对过的（查实）：窗口长度不同；控制块、时序块、合成器、中断块的位置都不同；控制字的位布局、像素格式的编号、函数的拆法是一样的；RDMA 的形状一样，整体差一个字。
   K3 的 v3 刚把后端的抽象层删了（直接调 `saturn_hee_*`），probe 时直接拉复位，只接 DP，时钟复位的名字写死。
2. **DSI 主机不是 Synopsys 的，是 Marvell PXA/MMP 那一脉。主线没有驱动，要新写。**
   出厂设备树写的 `synopsys-dhost` 只是厂商内部的名字。寄存器的名字和偏移对得上的是 `K/drivers/video/fbdev/mmp/hw/mmp_ctrl.h`
   （`DSI_CTRL_0`、`CPU_CMD_0`、`CPU_CMD_3`、`TIMING_0`、`WC_0` 都在同样的偏移；PHY 那组挪了 `0x100`）。那份头文件没有任何驱动在用。
   命令在 LP 模式下由软件拼整包，包头的 ECC 和长包的 CRC 都是驱动算的。
3. **资料有缺口**：厂商 K1 的寄存器头文件（`dpu/saturn_regs/*.h` 这些）和 HDMI 的源码不在 REF 里。现在有的是厂商 U-Boot 里三十来次直写的偏移，够单层出图，不够做完整的后端。动手以前先补齐。

## 主线 7.3 里已经有的和没有的（查实）

| 项 | 状态 |
|---|---|
| DPU、DSI 要的 5 个时钟、几个复位，PWM14、I2C1 的时钟和复位 | 有 |
| `pwm14` 节点和它的管脚 | 有，没开 |
| `i2c1` 节点 | 有，没开 |
| I2C1 的管脚组 | **没有**，要加 |
| 电源域驱动 | **没有**。上游的 v5 单独打上也不生效：它等一个辅助设备，7.3 的时钟驱动没注册它，要本地补几十行 |
| DPU、DSI、HDMI 的节点和驱动，面板驱动，触摸驱动 | 没有 |

没有电源域驱动时：节点里不写 `power-domains`，域就停在引导程序留下的样子。域关着时读 DPU 的寄存器会挂死。**上板第一件事是读域的状态位（`0xd42828f0` 的 bit12）。**

## 分步

QEMU 模拟不了这套硬件。S5 到 S7 上板以前只能验编译和 binding。

| 步 | 做什么 | 代码量 | 人日 | 不上板能验的 | 要板子做什么 |
|---|---|---|---|---|---|
| S0 | 在出厂系统里取证（下面的清单）；补齐厂商的寄存器头文件 | 0 | 0.5 | 没有 | 全部 |
| S1 | 设备树打底：背光、I2C1 和它的管脚、两路上电使能、1.2 V；内核开几个调试选项 | 约 90 行 | 0.5 | 编译、设备树校验 | 背光能调；I2C 上看得到 `0x55`；读电源域和 DSI、DPU 的寄存器 |
| S2 | 触摸驱动 | 约 330，binding 60 | 1.5，上板再 0.5 到 2 | 编译、binding 校验 | `evtest` 看坐标 |
| S3 | 电源域：上游 v5 原样拿来，加本地的小补丁 | 约 40 行 | 1 | 编译 | 开关后状态位跟着变 |
| S4 | 接手引导程序点亮的画面（有条件，见下） | 设备树约 30 行 | 0.5 到 1 | 设备树校验 | 全部 |
| S5 | 面板驱动 `panel-sitronix-st77926.c` | 约 380，binding 70 | 1.5 | 编译、binding 校验 | 和 S8 一起 |
| S6 | DSI 主机驱动（含 PHY 的时序） | 约 850，binding 90 | 4 | 编译、binding 校验 | 和 S8 一起 |
| S7 | K1 的 DPU 最小驱动：一个 CRTC、一个主平面，连续内存，不用命令表和它自己的 MMU | 约 1100，binding 110 | 5 | 编译、binding 校验 | 和 S8 一起 |
| S8 | 上板联调到出图 | 不定 | 3 到 6 | 没有 | 全部 |
| S9 | 收尾：关屏开屏、翻页、vblank、关机、旋转；接上电源域 | 约 200 | 2 | 编译 | 全部 |
| S10 | HDMI（第二个 DPU 实例加 HDMI 控制器） | 粗估 1500 到 2500 | 8 到 15 | 编译 | 全部 |

S0 到 S9 合起来约 20 到 28 人日，其中上板联调的 3 到 6 天最没把握。HDMI 另算，它的控制器是什么 IP 现在判断不了（源码不在手上）。

排法的道理：

- **S1 排最前**：不写驱动，一次上板就拿到电源域、时钟、I2C 三样信息。
- **S2 和显示这条线不相干**，可以并着做。但这是显示触摸一体的芯片：触摸要是得等显示初始化完才回话，就挪到 S8 以后验。
- **S4 有条件**：只有出厂 eMMC 上的 U-Boot 会点屏、而且我们从它开机时才成立。我们自己编的 U-Boot 不认这块面板。
  它的价值不在画面，在于能用 `devmem` 做实验：直接改帧地址、写「配置好了」的位，看不走命令表的翻页管不管用。这是 S7 最大的疑问。前提不成立就跳过，不为它去改 U-Boot。
- **S8 的顺序**：DSI 的寄存器读写通、时钟对 → LP 读面板的 ID（读得回来，LP 链路、ECC、lane 就都对了）→ 发初始化表、开视频，寄存器和 S0 的转储逐个比 → DPU 出测试图 → 看欠载和溢出的中断。

## DPU 压不压在 K3 的系列上（要 dragon 定）

- **本地先独立写一个 K1 的最小驱动（建议）**。K3 的系列从 v2 到 v3 大改过一轮，还没合；跟着它改，比自己写一千行贵。函数的拆法照 K3 的来，以后并过去省事。
- **上游不能独立**：评审多半不收同一族 IP 的两个驱动。往上提 DPU 要等 K3 合了，再把 K1 改写成它的一个变体。这是一次重写，量约等于 S7，要算进长期的成本。
- 现在就可以给 K3 系列的作者写信：说 K1 的情况，附上寄存器的对比，问他们有没有 K1 的计划。能避免撞车，也可能要到 K1 的字段表。

## 风险和只有板子能答的

| # | 不知道的 | 怎么消掉 |
|---|---|---|
| 1 | K1 的 DPU 完整字段表 | 补厂商内核的头文件；S0 的转储 |
| 2 | 不走命令表直写寄存器，翻页能不能在场消隐时生效 | S4 的实验，或者 S8 |
| 3 | 几个窗口外面的魔数（DSI 旁边的两个、总线 QoS 的一个、DPU 的 `0xa1c`） | S0 读出来；先照抄 |
| 4 | lane 数是 1 还是 2 | 读 `0xd421a988` |
| 5 | 刷新率到底多少；560 MHz 的 bit 时钟主线凑不凑得出 | 出厂系统的 `clk_summary` |
| 6 | 电源域开机时开没开 | 读 `0xd42828f0` |
| 7 | 1.2 V 是不是 `dldo1`；GPIO 82、83 各管什么 | `regulator_summary`、`debug/gpio` |
| 8 | 出厂的 U-Boot 点不点屏 | 冷开机看内核起来以前有没有画面 |
| 9 | 触摸：寄存器地址是 8 位还是 16 位、靠不靠显示、要不要下固件、复位的极性 | 找到出厂的驱动拉回来；I2C 转储 |
| 10 | 厂商内核平常走的是「U-Boot 已经点了屏」那条路，冷启动的整条初始化在厂商那边可能也没怎么测 | S8 多留时间 |

触摸的协议现在照的是 Espressif 那份驱动（Apache-2.0，只当资料）：从 `0x10` 读，4 字节的头，每个点 7 字节，14 位坐标，末尾 1 字节校验（初值 `0x5A`，逐字节累加）。
出厂系统用的是不是这一套，没证实：出厂的内核镜像、配置、initrd 里都找不到 `sitronix`，驱动在根分区里或者在用户态。主线的 `st1232.c` 是同厂的近亲，协议不一样。

## S0：在出厂系统里取证（adb 有 root，屏上有画面时做）

出厂内核开了 `DEVMEM`、`DEBUG_FS`、`I2C_CHARDEV`，没开 `IO_STRICT_DEVMEM`，下面的读法应该行（推断）。没有 `devmem` 就用 `busybox devmem`。

```sh
# 基本信息
cat /proc/cmdline
dmesg | grep -i -E 'dsi|dpu|dphy|panel|lcd|drm|sitronix|st77|backlight'
cat /sys/class/drm/card*-DSI-*/modes
cat /sys/kernel/debug/dri/*/state

# 时钟、稳压、GPIO、PWM、电源域、管脚
grep -i -E 'dpu|lcd|dsi|hdmi|pll2|pwm14|twsi1' /sys/kernel/debug/clk/clk_summary
cat /sys/kernel/debug/regulator/regulator_summary
cat /sys/kernel/debug/gpio
cat /sys/kernel/debug/pwm
cat /sys/kernel/debug/pm_genpd/pm_genpd_summary
grep -E 'pin (44|56|57|58|81|82|83|91|114) ' /sys/kernel/debug/pinctrl/*/pinmux-pins

# 寄存器
dump() { a=$(($1)); e=$(($2)); while [ $a -lt $e ]; do printf '%08x ' $a; devmem $a 32; a=$((a+4)); done; }
dump 0xd421a800 0xd421a9f0 > /data/local/tmp/dsi.txt         # DSI 和 D-PHY
dump 0xd421a1a0 0xd421a1c0 > /data/local/tmp/dsi-online.txt  # 窗口外的魔数
dump 0xc0340500 0xc0340600 > /data/local/tmp/dpu-ctl.txt     # 控制块
dump 0xc0340900 0xc03409c8 > /data/local/tmp/dpu-int.txt     # 中断块
dump 0xc0340a00 0xc0340a40 > /data/local/tmp/dpu-a00.txt
dump 0xc0340c00 0xc0341400 > /data/local/tmp/dpu-rdma.txt    # RDMA 和 MMU
dump 0xc0344c00 0xc0344c60 > /data/local/tmp/dpu-cmp.txt     # 合成器
dump 0xc0358000 0xc03580a0 > /data/local/tmp/dpu-out.txt     # 输出控制和时序
for a in 0xd4282844 0xd428284c 0xd4282b80 0xd42828f0 0xd4282d1c 0xd4282d24 0xc0300318; do
  printf '%s ' $a; devmem $a 32; done > /data/local/tmp/misc.txt

# 触摸：找驱动
find / -xdev \( -iname '*sitronix*' -o -iname '*st77*' \) 2>/dev/null
find /lib/modules /vendor /usr/lib/modules -name '*.ko*' 2>/dev/null
lsmod
cat /sys/bus/i2c/devices/1-0055/uevent; readlink /sys/bus/i2c/devices/1-0055/driver
cat /proc/bus/input/devices

# 触摸：读芯片（-f：地址被驱动占着。不碰屏读一遍，按住再读一遍。会和驱动抢总线，偶尔读错，多读两次）
i2cdump -f -y 1 0x55
i2ctransfer -f -y 1 w1@0x55 0x00 r16          # 按 8 位地址
i2ctransfer -f -y 1 w2@0x55 0x00 0x00 r16     # 按 16 位地址，和上一条比
i2ctransfer -f -y 1 w1@0x55 0x10 r75          # 触点的包
i2ctransfer -f -y 1 w1@0x55 0xf0 r8           # 杂项和芯片的 ID
```

回到电脑上：把 `/data/local/tmp/` 拉回来，把找到的触摸驱动拉回来，`adb shell getevent -lt` 录几下划屏。
再冷开机看一次：内核起来以前屏上有没有画面。

## 能往上游提的

| 什么 | 提给谁 | 靠什么 |
|---|---|---|
| ST77926 的面板驱动和 binding | dri-devel、devicetree | 不靠别的，最先能提 |
| 触摸驱动和 binding（地址是 8 位的话，可以做成 `st1232` 的一个变体，更容易收） | linux-input、devicetree | 不靠别的 |
| I2C1 的管脚组 | spacemit 的列表、linux-riscv | 不靠别的 |
| K1 的 DSI 主机驱动和 binding | dri-devel、spacemit 的列表 | 板子上验过 |
| K1 的 DPU | 同上，抄送 K3 系列的作者 | K3 的系列合了以后，改写成它的变体 |
| 电源域 | 不用我们提。在 K1 的 LCD 域上验过以后给 v5 回一个 Tested-by | |

规矩照 `image/board/musepipro/patches/README.md`：说明用英文、板子上验过再提、带 `Assisted-by: LLM`、`Signed-off-by` dragon 自己加。厂商的代码和 Espressif 的驱动只当资料，不拷。

## 做到哪了（2026-11-24 当天）

不用板子能写的都写了，都只验到「内核编得过」。没有一样上过板子。

| 步 | 状态 |
|---|---|
| S0 取证 | 厂商内核的显示驱动目录整个拉回来了（`image/out/ref/vendor-linux-6.6/`，寄存器头文件齐了）。出厂系统里的取证没做，要板子 |
| S1 设备树打底 | 做了：背光、两路上电使能、I2C1 和管脚（`patches/0018`） |
| S2 触摸 | 驱动写了（`patches/0021`）。2026-11-27 在出厂系统里录了 I2C（`/sys/kernel/tracing/events/i2c`）：寄存器地址是 16 位（高字节在前），触点的包在 `0x0010`，状态块在 `0x0000`，包的格式和猜的一样。驱动改成 16 位地址，上板后不超时；点屏准不准还没验 |
| S3 电源域 | 做了：上游的 v5（`patches/0023`），本地补上它要绑的辅助设备（`0024`），DPU 和 DSI 主机写上 LCD 域（`0025`） |
| S4 接手引导程序的画面 | 没做，看 S0 的结果 |
| S5 面板 | 驱动写了（`patches/0019`） |
| S6 DSI 主机 | 驱动写了（`patches/0020`） |
| S7 DPU | 最小驱动写了（`patches/0020`） |
| S8 起 | 要板子 |

写的时候定下来的几件事：

- **DPU 和 DSI 主机在机型 longmini 的设备树里先关着。** 驱动没验过，第一次开机不该靠它们。电源域有驱动了，节点打开时内核会先开 LCD 域；那个驱动本身也没上过板子。上板先确认别的照常，再把两处 `disabled` 改成 `okay`，只重编设备树。
- 电源域的驱动开机后会把没人用的域关掉。K1 的七个域里，音频、GNSS 这两个域里有什么还没查清（板载声卡、蓝牙在不在里面），所以启动参数加了 `pd_ignore_unused`：没人用的域照引导程序留下的样子不动。
  这样加这个驱动以后，变的只有一件事：DPU、DSI 主机的节点打开时，内核先把 LCD 域打开。
  上游的 v5 在 v7.3 上有两处打不上（`drivers/pmdomain/Kconfig`、`Makefile` 的上下文不一样），手改的。
- 时钟和复位分给两个驱动：DPU 拿像素、核心、总线三个时钟和两个复位；DSI 主机拿 bit、escape 两个时钟和另两个复位。厂商是 DPU 一个人全拿。
- DSI 的 bit 时钟按「像素时钟 × 每像素位数 ÷ lane 数」算，burst 模式再乘 1.14（出厂的 560 MHz 对 491.52 MHz 就是这个比）。主线的时钟树凑不凑得出这个数没验。
- 面板的命令用内核的标准写法发：参数不超过一个的命令走短包。厂商每一条都按长包发。面板认不认短包要上板看，不认就改成全走长包。
- DPU 用的是在线管线 2、第 3 个 RDMA 层、它对应的合成器，照厂商 U-Boot 的三十来次写。路径寄存器里的 `0x8` 是照抄的，没查到它的位定义。
- 翻页：平面的寄存器直接写，再写「配置好了」。会不会在场消隐时才生效没验，可能撕裂。
- 屏的方向没写 `rotation`：机身横着用、面板是竖的，转哪边上板看了再定。
- 触摸的复位写成低有效，是猜的。

## 这份没核对的

寄存器的对比、厂商驱动的流程是子 agent 读的。我抽查了三处，都对：DSI 的寄存器和 `mmp_ctrl.h` 对得上；厂商的寄存器头文件确实不在 REF 里；厂商 U-Boot 里没有 ST77926。别的没有逐条复核。
人日是估的，没有做过同类驱动的实测数可比。
