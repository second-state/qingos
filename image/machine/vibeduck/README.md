# 机型 vibeduck

照 XGO-Duck 的硬件：Arduino UNO Q、Luwu 扩展板、15 个飞特舵机、QMI8658 姿态传感器。没屏。
XGO-Duck 没有麦克风和喇叭：UNO Q 和扩展板上都没有（扩展板的物料表 2026-11-01 核过）。
QingOS 多插一个 M5 Atom（固件 `firmware/qatom`）当声卡，用来听和说。

这一页只写硬件。产品 VibeDuck 在私有仓库 second-state/vibeduck 里（ADR 0047）：
鸭子 app、MCU 固件、仿真、到货的步骤都在那里（`product/README.md`）。

## 配置写了什么

`qing.toml` 只写这台硬件要的：

| 什么 | 写在哪 | 为什么 |
|---|---|---|
| 没屏 | `[screen] enabled = false` | 镜像不编 qscreen，数据盘不带字体 |
| MCU 走二进制帧 | `[bridge] mcu`、`baud` | `/dev/ttyHS1`，2 Mbps（`crates/qbridge/src/frame.rs`） |
| QingOS 自己刷 STM32 | `[bridge] swd`、`mcu_firmware` | TLMM 的三根引脚（`crates/qbridge/src/swd.rs`）。固件由产品给 |
| 声卡是 M5 Atom | `[audio] alsa = "qatom,0"` | 按名字找卡，卡号会换 |
| 配网热点 | `[net] setup_ap` | 没有 Wi‑Fi 可连时开（`crates/qnet/src/ap.rs`） |
| 没有确认键 | `[console] keys = true` | 手机端的 A/B/C 算实体键（ADR 0026） |

有两行其实是产品的：热点的名字「VibeDuck」和 `local_intents = false`。
产品还不能改机型写过的值（ADR 0020「先不做的」），所以先写在这里。

## 出镜像

```sh
MACHINE=vibeduck ARCH=arm64 image/docker/build.sh                             # 只有系统：没有 app，没有 MCU 固件
MACHINE=vibeduck PRODUCT=../vibeduck/product ARCH=arm64 image/docker/build.sh   # 产品 VibeDuck（vibeduck 的 product/build.sh 就是这一行）
```

只有系统的镜像也开得了机：刷固件报没成，接着跑。`image/setup-ap-test.sh` 用它验配网热点。
装法和桌屏一样（`image/board/unoq/README.md`）。设备树用 USB 主机的那份：Atom 插在板子的 USB‑C 上，`DTB=qrb2210-arduino-imola-host.dtb`。
