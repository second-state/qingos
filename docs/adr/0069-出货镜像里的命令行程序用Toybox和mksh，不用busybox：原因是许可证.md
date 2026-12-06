# 出货镜像里的命令行程序用 Toybox 和 mksh，不用 busybox：原因是许可证

状态：2026-12-06 dragon 定（换成 Toybox），同一天做了。`sh` 用 mksh 是做的时候定的，理由在「做的时候定的」。

## 背景

镜像里有三处带命令行程序，都随设备出货：

1. 工具盘（ADR 0054）：`image/get-tools.sh` 编。产品配置写了 `[workspace]`，它就进 initramfs 的 `/tools`。
2. 开发盘（ADR 0010）：`image/get-devtools.sh` 编。`ARCH=arm64 image/docker/build.sh` 每次都编它。
   install.sh 把 `qing-dev.squashfs` 拷进状态盘。开发者模式关着时它不挂，可是文件已经在设备上了。
3. 板子 kindlepw1 的第一段引导（`image/board/kindlepw1/build.sh`）。它编进 `boot.img`，装在 Kindle 的用户盘上，随 VibePaper 出货。

以前三处都是 busybox。busybox 的许可证是 GPLv2。GPL 管分发，不管程序跑不跑。
所以每个出货版本都要做 GPL 合规：附源码或者书面承诺，记下版本和配置。

## 决定

1. **命令用 Toybox。** 许可证是 0BSD，没有附源码、附声明的义务。版本钉在 `image/get-tools.sh`，现在是 0.8.15。
2. **`sh` 用 mksh。** 版本 R59c。许可证是 MirOS，属于 BSD 一类：随二进制附上版权声明就行。
   声明放在 `/tools/share/licenses/mksh`。`get-tools.sh` 从 mksh 的源码里抠出来，抠不到就停。
3. **用 musl 静态编**（容器里 zig 的 musl-cc）。不静态链 glibc：glibc 是 LGPL，静态链进去要给人重新链接的办法。
4. **strace 留在开发盘上。** 它的许可证是 LGPL-2.1。出货时附上它的源码地址。它也改成用 musl 静态编。
5. **三处用同一份 Toybox 和 mksh。** `get-devtools.sh` 调 `get-tools.sh`，再拷过去。kindlepw1 用 armv7 的那份，只链 `stage1/init` 用到的命令。
6. **运行时只认 `/tools/bin/sh`，不认程序的名字。** 给模型看的描述写「多半是 Toybox 的命令，sh 是 mksh，没有 bash」。
7. **工具盘和开发盘是同一份配置。** Toybox 的 defconfig，加上 `toys/pending` 里的 awk、tr、expr、diff、bc、xzcat、hexdump、ip、route、lsof、vi、more、stty、dhcpd，
   再加 defconfig 不带的 gzip（`tar -z` 要它）。`get-tools.sh` 编完核对要的命令，缺一个就停。
   交叉编的 Toybox 在容器里跑不了。链接的名单用 Toybox 自己的 `scripts/install.sh`：它用宿主机的编译器编出名单。

## 做的时候定的

- **没用 toysh。** toysh 是 Toybox 自己的 sh，还在 `toys/pending` 里。0.8.15 和 10-05 的 master 一样：
  没有 `read`、`getopts`；`set` 只认 `-B -C -x -u -o`，不认 `--` 和 `-e`；`trap ... EXIT` 不跑；没有数组。
  工作区的 `tar_app` 用 `set --`，模型常写 `while read`、`set -e`。用 toysh，这些都失败。
- **选 mksh。** Android 就是 Toybox 加 mksh。mksh 有 POSIX sh 的全部内建命令，`workspace.rs` 里的七段脚本在它上面都对。
- **补了 Toybox 一处。** 设备没有 `/etc/passwd`。Toybox 的 `id`、`whoami` 查不到用户就报错退出，busybox 印数字。
  模型常跑这两个，所以照 busybox 改：查不到时把数字当名字。补丁在 `image/toybox/`，`get-tools.sh` 编之前打上。
- **源码用 git 取，核对提交号。** landley.net 和 mirbsd.org 的源码包在云端会话里取不到。GitHub 上的 git 取得到。
- **板子 musepipro 的 usbboot 不换。** `usbboot.sh` 送的 initramfs（`image/out/usbboot-test/`）是开发机上手做的救急盘。它不在仓库里，也不出货。
- **kindlepw1 的 `kexec/boot.sh`、`kexec/auto.sh` 不换。** 它们在出厂系统里跑，用 Kindle 出厂自带的 busybox。那份不是我们分发的。
- **验 Wi‑Fi 重连的脚本换了命令。** `image/wifi-reconnect-test.sh` 以前在开发盘上起 busybox 的 udhcpd，现在起 Toybox 的 dhcpd。配置文件的格式一样：宿主机上两个网络命名空间里验过，租约发得出来。

## 代价

- 出货时还要附两样：mksh 的版权声明（镜像里已经带着），strace 的源码地址（只有开发盘上有 strace）。
- Toybox 的 pending 命令没写完。ip、dhcpd、vi 的行为可能和 busybox 不一样。
- 大小：Toybox 约 1 MB，mksh 约 300 KB。以前的 busybox 约 2 MB。
