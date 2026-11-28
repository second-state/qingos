# Kindle 上跑 QingOS：交接（2026-11-28）

给在另一台机器上接手的会话。那台机器能插上 Kindle。
先读这一页，再读 [kindle-2026-11-28.md](kindle-2026-11-28.md)（调研、数字、出处）。

## 现在在哪

- 分支 `claude/awesome-bouman-523a21`，PR longzhi/qingos#237。dragon 说先不合。要他说「合并」才合。
- 设备：Kindle Paperwhite 第一代，Wi‑Fi 版。机身印 `EY21`，序列号前四位 `B024`，固件 5.3.3。
- QingOS 这头做完的：架构 `armv7` 在 QEMU 里开机，验收过。app 用 Pulley 解释着跑。
- 设备这头还没开始：没越狱，没备份，没接串口。

## 铁的规矩

- **动设备以前先备份**。备份成功以前，不写 eMMC 的任何分区。
- **Kindle 保持飞行模式**，不连 Wi‑Fi，不升级固件。它连上网会自己升级，升了以后越狱的路就变了。
- **备份、波形文件、序列号全文、MAC 地址不进仓库，不进日志**。放在仓库外面，比如 `~/kindle-pw1/`。
- **来源不明的文件由 dragon 下载和运行**，会话不替他做。
- 内核只用主线。新功能先在 QEMU 里验。

## 接下来的顺序

1. **越狱**（dragon 动手）。
   - 2023 和 2025 年的两篇文章都在 5.3.3 上直接越狱：把越狱包拷进 Kindle 的根目录，重启或点「更新您的 Kindle」。
   - 2013 年的帖子说 5.3.3 装不了。两种说法对不上，先照新的试。
   - 越狱包的文件名和版本还没核对。先对着那两篇文章和 MobileRead 的帖子核对，再给 dragon 逐步的清单。
   - dragon 以前试过一次，没成功。先问他：用的哪个文件，屏上出现了什么。
2. **装 KUAL 和 USBNetwork**。装好后电脑经 USB 线 ssh 进 Kindle。
3. **备份**。ssh 进去，`dd` 整个 eMMC（`/dev/mmcblk0`，2 GB 左右）到电脑上。备份完核对大小和校验和。
4. **取硬件的信息**，写进调研：
   - `dmesg`、`/proc/cpuinfo`、`/proc/meminfo`、`/proc/cmdline`、分区表、出厂内核的版本。
   - 触摸、前光、Wi‑Fi、电源芯片（电子纸的电源）的型号。
   - 电子纸的波形文件在哪。拷到仓库外面。
   - 出厂的引导程序是什么，有没有 fastboot 和 diags。
5. **定怎么起自己的内核**。这一步还没定，有三条路要查：
   - 接串口，在出厂的引导程序里敲 `bist fastboot`。
   - 越狱后在出厂系统里改启动模式，进 fastboot 或 diags。这条是我记得的，没查到出处。
   - barebox 支持 EY21，但它要先被送进内存。EY21 没有能按的键，开机进不了 USB 下载模式。
6. **串口**。动内核以前要有。要 1.8 V 电平的 USB 转串口，3.3 V 可能烧坏主板。要拆后盖焊三根线。
   焊点的位置和电压来自一篇 GitHub 笔记，没对着这台机器核对。接以前先量电压。
7. **内核**。主线里 i.MX50 有 Kobo Aura 的设备树，2026-09 有人发了 Kindle 4 的。PW1 的设备树要自己写。
   32 位的内核要开 `CONFIG_COMPAT_32BIT_TIME`。QEMU 没有 i.MX50 的机器，板子的部分只能在真机上验。
8. **电子纸**。最大的工作。主线没有 i.MX 电子纸控制器的驱动。2022 年的 RFC 只做了 i.MX6，没合。
   QingOS 要加一种屏幕类型：16 级灰度，只刷变了的那块，隔几页全刷一次。
9. **触摸、前光、Wi‑Fi**，按第 4 步查到的芯片做。

## 已经知道的数字

- 整个系统用 48 MB 左右。这台有 256 MB。
- Pulley 下纯计算慢 15 到 38 倍。七场景彩排里九个卡片 app 合计只慢 2 倍多。整屏 app 没量。
- 这台的核（Cortex-A8，800 MHz）上的绝对速度没量。

## 没验证的

- 硬件的数（i.MX508、256 MB、屏 758×1024）来自公开资料，没对着设备核对。第 4 步核对。
- 设备上从 `.wasm` 编字节码（集市来的 app）。
- 工作区在 armv7 上只编得过。

## 这个分支上看到的旧问题，没改

- `image/smoke.sh` 还在等「[family] tick 1」，家庭时光屏已搬出仓库。armv7 的验收因此有 1 项没过。
- Mac 上 `cargo test --workspace` 要去掉 `qinit`、`qmotion`、`qcaps` 才过。
- `boundary-lint` 报 4 处，`language-lint` 报 125 处，都不在这个分支改的文件里。

## 在另一台机器上开始

```sh
git fetch origin
git checkout claude/awesome-bouman-523a21
ARCH=armv7 image/docker/build.sh    # 要 Docker；第一次要取内核源码，时间长
ARCH=armv7 image/smoke.sh
```
