# 板子 kindlepw1：Kindle Paperwhite 第一代

2012 年的 Kindle Paperwhite（机身印 `EY21`，板名 YOSHIME，i.MX50，256 MB）。
内核是主线 7.3 加四个补丁，不用厂商内核。和板子 musepipro 是同一个版本。
主线没有 i.MX 电子纸控制器的驱动。`patches/0001` 是 Andreas Kemnade 的那一份，从他的树 `akemnade/linux` 的 `kobo/drm-merged-7.1` 原样取出来。
2026-11-28 在真机上起来（先用 7.1 调通，同一天挪到 7.3，补丁没改就编过了）：电子纸、触摸、Wi‑Fi 芯片、eMMC、USB 调试线都认到，QingOS 画出了家和 app 的页。
产品是 VibePaper，在 longzhi/vibepaper。越狱、备份、芯片的记录在那个仓库的 docs/。

## 怎么起来

不写 eMMC。每次从出厂系统里跳进主线内核，重启就回到出厂系统。

1. 出厂系统（固件 5.3.3，越狱，装了 USBNetwork）开机。
2. 装载 kexec 模块 `kexec-mod.ko`。出厂内核 2.6.31 没开 kexec，模块来自 `katadelos/eink-emulator` 的 `kindle-kexec/module/linux-2.6.31`。
3. `kload boot.img -e` 把 `boot.img` 交给模块并启动。`boot.img` 是 zImage 加设备树，8 MB 左右。
4. 主线内核里的第一段引导（`stage1/init`）只读挂载用户盘，把 `/vp/rootfs.cpio.gz` 解到内存，切过去运行 qinit。

用户盘是 eMMC 的第 4 分区。FAT 从分区的第 8192 字节开始，挂载时要带这个偏移。

状态盘是用户盘上的一个镜像文件 `/vp/state.img`（ext4，卷标 `qing-state`，64 MB）。
有这个文件时，第一段引导把用户盘改成可写，把文件接成回环设备，qinit 照卷标挂它。只写这一个文件占的块。
没有这个文件时用户盘只读，账本和登录都在内存里。

## 两个槽和在线升级

在线升级（ADR 0053）在这块板上是第三种引导：没有 systemd-boot，也没有 U-Boot，选槽的是出厂系统里的脚本 `kexec/boot.sh`。
它做的事和 rg34xxsp 的 `boot.cmd` 一样。2026-11-28 在真机上验过升级和退回。

- 槽是用户盘上的 `vp/a/`、`vp/b/`，每个里面是 `boot.img` 和 `rootfs.cpio.gz`。
- 环境文件是 `vp/boot.env`，文字的（`qbootenv::text`）：出厂系统的 shell 算不了 U-Boot 环境的 CRC。
- 槽的名字怎么传给内核：设备树的 `bootargs` 里写着 `qing.slot=a`，`kload -s b` 在内存里把那一个字母改掉。
- 第一段引导照 `qing.slot` 取 `vp/<槽>/rootfs.cpio.gz`。没有槽的设备取 `vp/rootfs.cpio.gz`。
- 系统跑满 20 秒，qinit 把这个槽的次数改回 3。起不来时看门狗复位，回出厂系统，`boot.sh` 再选一次。
- 要有状态盘（`vp/state.img`）：有它用户盘才是可写的，才写得了槽。

## 开机自己进 QingOS

2026-11-30 在真机上验过。出厂系统开机后自己跑选槽的脚本，人不用从电脑上起。不写出厂的分区。

- 钩子是 `kexec/auto.sh`，装成用户盘的 `usbnet/bin/emergency.sh`。USBNetwork 的开机任务在 volumd 起来以后先看这个文件，有就只跑它。
- 钩子用 `QING_AUTO=1` 跑 `boot.sh`。从按重启到 QingOS 的调试线通，量到 73 秒；钩子在出厂系统开机后 13 到 36 秒时跑。
- 有两种情况不跳，留在出厂系统：用户盘上有文件 `vp/STAY`；两个槽的次数都用完了（连着 6 次没跑满 20 秒）。
- 留下以后，从电脑上跑一次 `kindle-boot.sh`（它不带 `QING_AUTO`），或者把 `vp/boot.env` 里的次数改回 3，才会再跳。
- 钩子的记录接在 `vp/auto.log` 后面，留最近 60 行。
- 关掉：删 `usbnet/bin/emergency.sh`。
- 钩子只在 `boot.sh` 认 `QING_AUTO` 时才跳。旧的 `boot.sh` 次数用完会重置再起，自动跑会一直重启。

坑：
- 出厂系统每次开机把 USBNetwork 的任务起两遍，钩子也就跑两遍（真机上是开机后 12 秒和 34 秒）。第一遍就跳走了，平时看不到第二遍。
  没跳的时候，`usbnetwork` 是来回切的，跑两遍可能切回 U 盘模式。钩子只在还没切到网络时跑它。
- 第一版钩子把「跳」写在「输出到 `vp/auto.log`」的那一段里。dragon 重启和关机再开机各一次，都没跳，日志也没写，选槽的脚本没跑到。
  那两次为什么这样没有查清（猜是用户盘那时写不了）。现在记录先写 `/tmp`，跳不取决于它；次数存不下去时自动模式不跳。
- 这时设备停在 U 盘模式，在电脑上能直接读 `vp/auto.log`、改 `vp/boot.env`。
- QingOS 里还没有「回出厂系统」的入口。调试版里用 telnet 建 `/us/vp/STAY` 再重启。
- 出厂系统里的 `reboot` 在 `/sbin`，USBNetwork 的 ssh 里 `PATH` 没有它。

## 文件

| 文件 | 是什么 |
|---|---|
| `imx50-amazon-celeste.dts` | 设备树 |
| `kernel.config` | 接在 `imx_v6_v7_defconfig` 后面的配置 |
| `patches/0001` | 电子纸驱动 mxc-epdc，akemnade 的原样。主线没有 |
| `patches/0002` | i.MX50 的电子纸时钟。主线的时钟驱动没有它们 |
| `patches/0003` | 电子纸驱动支持第一代控制器（i.MX50 的 EPDC v1） |
| `patches/0004` | 把内核日志写进出厂内核会打印的那块内存 |
| `patches/0005` | 触摸驱动 cyttsp 每帧补发「按下、抬起」。主线的驱动不发，用户态等不到按下 |
| `stage1/init` | 第一段引导 |
| `kexec/boot.sh` | 选槽的脚本，在出厂系统里跑，放在用户盘的 `vp/boot.sh` |
| `kexec/kload.c` | 把 `boot.img` 交给 kexec 模块的小程序。不带 C 库，用内核的 nolibc 编 |
| `build.sh` | 出 `boot.img` |

## 出 boot.img

在 qing-build 容器里（第一段引导的 Toybox 和 mksh 由 image/get-tools.sh 编，要容器里的 musl-cc）：

```sh
EPDC_FW=<这台的 .wrf> WIFI_FW=<固件目录> image/board/kindlepw1/build.sh <输出目录>
```

- 波形文件每台设备不一样。它在出厂系统的 `/var/local/eink/panel/*.wrf`，原样就是驱动要的格式。不进仓库。
- Wi‑Fi 的固件在出厂系统的 `/opt/ar6k/target/AR6003/hw2.1.1/bin/`。怎么改名见 vibepaper 的 docs/wifi.md。不进仓库。
- 根文件系统由产品仓库出（vibepaper 的 `product/pack-kindle.sh`），放到用户盘的 `vp/rootfs.cpio.gz`。

## 没有串口时怎么看日志

出厂内核把最后 16 KB 内存留作「看门狗复位后要打印的日志」。`patches/0004` 让主线内核也往那里写。
主线内核死了以后，看门狗复位，出厂系统开机时把这段日志打进 `/var/log/messages`，每行前面有 `# `。只有最后 168 行。

## 看门狗

出厂内核开着看门狗（127 秒），关不掉。跳进主线内核以后没人喂，板子就复位回出厂系统。
qinit 起来后自己喂。所以主线内核或 QingOS 卡死，设备会自己回到出厂系统。

## 电子纸驱动补了什么

原驱动只在第二代控制器（i.MX6）上用过。第一代差在这几处：

- 时钟：电子纸的两个时钟挂在处理器用的 PLL1 下面。内核要一直占着 PLL1，不然关电子纸的时钟时处理器也停。
- 16 个通道的完成位在 `EPDC_IRQ` 里，不在 `EPDC_IRQ1`。
- 没有行跨度的寄存器：要更新的区域拷到一块单独的缓冲里，左边和宽度对齐到 8。
- 不会自己选波形：只有黑白用 DU，有灰度用 GC16。整屏的更新用带闪的全刷。
- 没有碰撞范围的寄存器：碰撞后原样重交。

## 电量

电量计在 I2C 的 `0x55`（出厂内核里叫 Yoshi_Battery）。寄存器是 TI 老一代的 bq27200 那一套，用主线的 `bq27xxx` 驱动，设备树里写 `ti,bq27200`。
2026-11-29 真机上验过：`/sys/class/power_supply/bq27200-0` 报电量（99）、在充电、电压（4.19 伏）。写成 `ti,bq27541` 时电压对，电量是乱的数。

## 坑

- 驱动空闲时关电子纸控制器的时钟。这时用 `devmem` 读它的寄存器，总线卡死，整机停住。
- qinit 要有标准输入输出。第一段引导切过去时把它们接到 `/dev/kmsg`，不接它一起来就退出。
- macOS 锁屏时不给没见过的 USB 网卡起名字。内核命令行写 `qing.usbhost=<地址>` 把调试线的网卡地址固定下来。
- 面板是横着扫的 1024×758。竖着用要转 270 度（`qing.rotate=270`），转 90 度是倒的。
- 电子纸电源芯片的中断脚一直是低的，设备树里没接它。
- 触摸屏自己按竖着的 758×1024 报坐标，不跟着面板转：机型配置写 `touch_rotate = 0`。芯片要握手（设备树的 `use-handshake`），不握手只报头几次。
- 前光是好的（PWM1，25 kHz，和出厂内核一样）。11-28 以为它不亮，其实是小屏在夜里把背光调到了 5%。电子纸的前光五分钟没人碰才调暗到一成半，白天夜里一样（`qscreen` 的 `view::light`）。
- VCOM 是 2.50 V（出厂系统的 `papyrus_vcom_voltage`）。现在靠出厂系统留在芯片里的值，冷启动要自己写。

## 还没做

- Wi‑Fi：固件装上了，`wlan0` 有了。QingOS 自己的连接流程没在这块芯片上试过。MAC 地址用的是校准数据里的默认值。
- 电源键和关机（补丁 0006，11-29）：主线的按键驱动读设备树，电源芯片 MC13892 加了断电的处理。
  电源键在真机上验过：按一下，小屏问关不关。三个 PWRON 脚都报 `KEY_POWER`，按键时 1 号和 3 号脚的中断都响。
  断电的做法照出厂内核：清掉 `WDIRESET`，再让看门狗把 WDI 脚拉低。真机上电确实断了：
  出厂系统记的开机原因是 `reset=hard`，内存里的内核日志没了（平常的重启是 `reset=watchdog`，日志还在）。
  拔了 USB 线关机，设备一直关着（dragon 11-29 验的）。插着线时，断电以后设备马上又开机：电源芯片见到充电就开机。
  芯片的稳压、灯、充电驱动没开：电压是出厂的引导程序设的，这里不改。
- 电池电量、合盖：没驱动。
- 开机自己进 QingOS：现在要从出厂系统里手动跑 `vp/boot.sh`。升级后的重启也要这样起一次。
- 主电源芯片 MC13892 没接驱动，所有电源保持出厂系统留下的样子。
