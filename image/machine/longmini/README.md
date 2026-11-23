# 机型 longmini

码客龙 Long Mini：一台桌面 AI 盒子，板子是 `image/board/musepipro`（SpacemiT K1，riscv64）。
官网 https://www.marklong.cn/ 。出厂系统是 Bianbu，跑的是厂商的 OpenClaw 智能体。

这个机型只写硬件，几个产品共用（ADR 0047）：

| 产品 | 仓库 | 是什么 |
|---|---|---|
| orakimini | `~/workspace/orakimini` | 把 Oraki（公司的家庭 AI 盒子）搬到 QingOS 上的概念验证 |
| vibestudy | `~/workspace/vibestudy` | 给 10–15 岁孩子的 AI 学习设备，先在这台上做原型 |

产品写设备名、语言、网络名字、模型这些。机型写了的表，产品就改不了，所以这里不写。

## 硬件和状态

官网写的，还没拿设备树核对：

| 硬件 | 状态 |
|---|---|
| K1，8 GB 内存，64 GB eMMC，TF 卡 | 主线内核有 |
| USB‑A 3.0 两个 | 主线内核有 |
| 正面 3.5 寸触摸屏，横着装，画面 480×320（面板多半是 320×480 竖的，要转 90 度） | 主线没有。先查接口（SPI 还是 MIPI DSI）和触摸芯片。机型里屏开着：板子上没有 /dev/dri 就不画；QEMU 里 `QING_SCREEN=480x320` 画得出来 |
| 正面三个键（上、语音、下） | 写在这个目录的 `musepipro.dts`（gpio-keys，GPIO 72、70、73），键码在 `[screen.keys]`。板子 `musepipro` 的 `build.sh` 看到这份文件就编它，普通的 MUSE Pi Pro 不受影响。主线内核上还没按过 |
| 双麦、喇叭 | 声卡型号要查。先用 USB 声卡 |
| 蜂鸣器 | 要设备树 |
| Wi‑Fi 6 加 BT 5.2 | 芯片要查。BT 5.2 像 RTL8852BS |
| HDMI | 主线没有，排在屏后面 |
| 电池 | 官网首页写了，文档没写，要看实物 |

下一步：在出厂系统里取设备树（`adb shell cat /sys/firmware/fdt`），定屏、键、声卡、Wi‑Fi 怎么补。
计划在 `docs/research/musepipro-mainline-2026-11-21.md`，查到以后改那份。
