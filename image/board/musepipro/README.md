# 板子 musepipro（SpacemiT MUSE Pi Pro）

SpacemiT M1（8 个 X60 核，riscv64，RVA22 + RVV 1.0；K1 的高频版）、8 或 16 GB 内存、eMMC、千兆网口、4 个 USB 3.0。
这是 QingOS 的第一块 riscv64 板子。机型默认用参考机型 `musepi`（`image/machine/musepi`）。

**状态（2026-11-20）：** 镜像出得来，在 QEMU 的 riscv64 virt 里能开机。还没上过真板子。
真板子上第一次开机，先看串口（见下面「第一次上板」）。

## 主线内核上有什么

内核用主线 7.3（kernel.org 的原版，不打补丁）。这块板的设备树 `k1-musepi-pro.dts` 在主线里。

| 有 | 主线还没有 |
|---|---|
| 串口、eMMC、SD 卡、千兆网口、USB 3.0、PCIe（M.2）、电源芯片 P1、温度 | Wi‑Fi、蓝牙、HDMI、GPU、声卡、摄像头、视频编解码、AI 加速 |
| 我们的补丁（`patches/`，还没上板）：板载声卡、Wi‑Fi 模组的 SDIO 和上电 | |

所以先这样用：联网走网线，声音走 USB 声卡（`[audio] alsa` 写它在 `/proc/asound/cards` 里的名字），没有屏。
**只用主线内核，不用厂商的 6.6（dragon 11-21 定）。** 主线没有的 Wi‑Fi、HDMI、板载声卡，我们自己写、往主线提。
计划和顺序在 docs/research/musepipro-mainline-2026-11-21.md。补好的补丁放 `patches/`。

## 出镜像

```sh
ARCH=riscv64 image/docker/build.sh            # BOARD 默认 musepipro，机型默认 musepi
```

产物在 `image/out/musepipro/`：

| 文件 | 是什么 |
|---|---|
| `Image`、`k1-musepi-pro.dtb` | 内核和设备树（`build.sh`）。驱动都编在里面（`kernel.config`），不装模块 |
| `bootinfo_sd.bin`、`FSBL.bin`、`fw_dynamic.itb`、`u-boot.itb` | 厂商的引导链，从源码编（`versions.sh` 钉着提交） |
| `initramfs.cpio.gz`、`qing-data.squashfs` | QingOS 自己（`image/build.sh` 出的） |
| `qing-musepipro.img` | 拼好的 SD 卡镜像（`mk-sd.sh`） |

源码树在 `image/out/musepipro-src/`。第二次只增量。两核的机器上内核要半小时。

在 QEMU 里验（同一个内核、同一个 initramfs，固件用 QEMU 自带的 OpenSBI）：

```sh
ARCH=riscv64 image/run.sh
ARCH=riscv64 image/smoke.sh
```

## 写卡

**只写 SD 卡，不动 eMMC。** 板载 eMMC 上的 Bianbu 留着：拔卡重启就回到 Bianbu。

```sh
diskutil list                                          # 看清卡是哪块，别写错盘
diskutil unmountDisk /dev/diskN
sudo dd if=image/out/musepipro/qing-musepipro.img of=/dev/rdiskN bs=4m
```

## 第一次上板

1. 串口（板子上的 CH343，Mac 上是 `/dev/cu.wchusbserial*` 或 `/dev/cu.usbmodem*`）开 115200：
   `screen /dev/cu.wchusbserial* 115200`。
2. 插网线，插卡，上电。
3. 照这个顺序看串口：
   - BROM 和 FSBL 的几行（`try sd...`），然后 OpenSBI 的字符画。没有：BROM 没从卡上起，板子会照旧起 Bianbu。见下面「起不来时」。
   - U-Boot 打 `qing: 读 boot.scr`，再打 `qing: 起槽 a`。
   - 内核日志，然后 `[init] qinit · PID 1`。
   - `online: eth0 …`、`[console] http://<地址>/` 和 `password …`。手机或 Mac 的浏览器开那个地址。

## 卡上的样子

GPT。厂商的 SPL 按分区名找 `opensbi` 和 `uboot`，厂商的 U-Boot 按分区名找 `bootfs`。

| 位置 | 分区 | 内容 |
|---|---|---|
| 0 | （保护 MBR 的引导代码区） | `bootinfo_sd.bin`，80 字节，告诉 BROM FSBL 在 128 KiB 处 |
| 128 KiB | `fsbl` | `FSBL.bin` |
| 384 KiB | `env` | 厂商 U-Boot 存环境的地方。空着，U-Boot 用编进去的默认环境 |
| 1 MiB | `opensbi` | `fw_dynamic.itb` |
| 2 MiB | `uboot` | `u-boot.itb` |
| 8 MiB | `bootfs`（FAT32，卷标 QING） | `env_k1-x.txt`、`boot.scr`、`a/`、`b/` |
| 紧接着 | `state`（ext4，卷标 qing-state） | 状态盘 |

## 怎么开机、两个槽

- 厂商 U-Boot 开机从 `bootfs` 导入 `env_k1-x.txt`（厂商自己就这样用）。我们在那里把 `bootcmd` 换成「读 `boot.scr`、执行」。
  厂商 U-Boot 的其它东西都不改，只打开了 FAT 写（`CONFIG_FAT_WRITE`）。
- `boot.scr`（`boot.cmd` 编的）选槽，做法和板子 rg34xxsp 一样（ADR 0053 第 7 条）。
  不同的是次数存在哪：厂商 U-Boot 的环境在卡上的 `env` 分区，qinit 不知道它在哪。
  所以 `boot.scr` 只把 `BOOT_ORDER`、`BOOT_a_LEFT`、`BOOT_b_LEFT` 导出成 `bootfs` 上的 `uboot.env`（`env export -c`，带 CRC），用 `fatwrite` 写回。
  这个格式和 `qbootenv` 读写的一样：qinit 跑满 20 秒把槽的次数改回 3，不用改 qinit。
- `bootfs` 上不放 `partition_universal.json`：厂商 U-Boot 在卡上见到它，会照它刷 eMMC（厂商的卡刷）。

## 为什么这样

- **引导链用厂商的。** 主线 U-Boot 的 SPL 在 K1 上只到 DDR 初始化（2026-11），起不了 U-Boot 本体。
  厂商的 OpenSBI 走标准的 SBI 接口，主线内核能用。
- **内核只用主线，不用厂商的 6.6**（dragon 11-21 定）。和别的板子一样从 kernel.org 的源码编、驱动全 =y。
  厂商 6.6 要带一堆模块和闭源的用户态驱动。主线升了版本，这块板多出来的驱动跟着用（改 `versions.sh`）。
- **用户态的 libc 要打补丁**：见 `image/rv64-libc/README.md`。

## 起不来时

- **串口上什么都没有**：先确认串口线接的是调试口。还是没有，拔卡开机，看 Bianbu 起不起来：起来了说明板子好的、BROM 没认卡。
  有的 K1 板子 BROM 只在启动选择是 SD 时先试卡。查板子上有没有启动选择的拨码或按键。
- **停在 U-Boot**：串口上敲回车进 U-Boot 的命令行，跑 `printenv bootcmd bootfs_part boot_devnum`，看 `env_k1-x.txt` 导进来没有。
- **内核起来了，qinit 找不到状态盘**：串口上看 `[init]` 那几行。qinit 等 eMMC 的分区出来就往下走，SD 卡比 eMMC 晚太多时会错过。

## 还没做的

- 还没上真板子：上面每一步都没在真机上看过。
- 两个槽的退回（坏槽三次后起另一个、写 `uboot.env` 时断电）。
- 板子的看门狗：主线的设备树里没有，qinit 找不到 `/dev/watchdog0` 就不喂。
- MAC 地址：主线 7.3 的内核不从板上的 EEPROM 读。设备树里有 `ethernet0` 的别名，厂商 U-Boot 应该会把它的 MAC 写进去，到板子上确认每次开机一样。
- 在线升级包（`qing ota`）没给 riscv64 试过。
