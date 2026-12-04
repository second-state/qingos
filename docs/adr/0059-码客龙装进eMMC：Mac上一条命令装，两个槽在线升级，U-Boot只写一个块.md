---
status: accepted（2026-11-28，dragon 定）
---
# 码客龙装进 eMMC：Mac 上一条命令装，两个槽在线升级，U-Boot 只写一个块

## 背景

dragon 的同事也有码客龙 Long Mini（板子 `musepipro`，机型 `longmini`），要装 orakimini。dragon 定的（2026-11-28）：

- 同事装的是我们发布的镜像，在 Mac 上跑一条命令装。不用 Docker，不用拿我们的代码。
- 升级和 VibePlay 一样（VibePlay 的 ADR 0001）：清单放在 R2，两条通道，下完再问重启。
- 模型的 key 用户自己在系统里填（屏上的设置或者控制台），镜像里不带。
- 配网热点要调通：用户先连板子的热点，在控制台里设 Wi‑Fi，再填 key。这一条另做，不在这份里。

现在的情况：

- 这块板子从 SD 卡开不了（厂商 U-Boot 打不开卡，orakimini 的 docs/handoff.md 11-23）。所以不能像 VibePlay 那样写卡，只能装进 eMMC。
- `image/board/musepipro/emmc-boot.sh` 已经能经 adb 往 eMMC 的启动分区（出厂系统的 `/boot`，ext4，256 MiB）放 `qing/`，加钩子。
  只有一个槽：启动参数写死 `qing.slot=a`。
- 厂商 U-Boot 只读这个分区，不写：U-Boot 的 ext4 写不可靠。
- 升级的代码在 qingos 里是通用的（`crates/qconsole/src/ota.rs`、`release.rs`）。它认两种开机：systemd-boot，和 U-Boot 的环境存在 FAT 上的 `uboot.env`（rg34xxsp）。
  两种都靠「开机的那一层记次数」：新槽试三次都没站住，退回老槽。
- 照搬 `uboot.env` 的做法要 `saveenv`。码客龙上的环境是厂商的，而且钩子在内存里改了 `bootcmd`：`saveenv` 会把改过的整份环境存进厂商的环境区。
  以后去掉钩子，出厂系统也回不到原样。所以不用 `saveenv`。

## 决定

### 1. Mac 上一条命令装

`install.sh`（放在 R2 上，和发布在一起；也在仓库的 `image/board/musepipro/` 里）：

```sh
curl -fsSL https://updates.korekore.ai/orakimini/install.sh | bash
```

1. 查 adb：要看到正好一台出厂系统（板名对得上）。没有 adb 就说 `brew install android-platform-tools`。
2. 取 `longmini/stable.json` 和签名，用脚本里写死的公钥验。验不过就不装。
3. 下清单里的文件，验 sha256。
4. 照现在的 `emmc-boot.sh install` 放进 eMMC：文件放进 `qing/a/`，`qing/good` 写 `a`，加钩子，`mode` 写 `1`。
   原来的 `env_k1-x.txt` 备份在板子上和 Mac 上。
5. `adb reboot`。屏上出 QingOS，没配 Wi‑Fi 就开配网热点。

再跑一次是重装：问一句「板子上已经有 QingOS，重装会清掉它的数据吗」，人答了才往下走。
回出厂系统：按住返回键上电（这一次），或者 `install.sh factory`（以后都开出厂系统，要出厂系统开着，所以先按返回键进去）。

### 2. 两个槽，U-Boot 只写一个块

启动分区上：

```
qing/a/{Image, initramfs.cpio.gz, k1-musepi-pro.dtb, qing-data.squashfs}
qing/b/{…}                   数据盘（字体）跟着槽走
qing/good     好的槽：a 或者 b。Linux 写
qing/next     要试的槽和一个编号：「b 1732771200」。Linux 写，升级时写
qing/mode     1 开 QingOS，别的开出厂系统（和现在一样）
qing/qing.scr
```

U-Boot 写的只有一个 512 字节的块（「试次块」，位置见第 5 条）：里面是一个魔数、正在试的编号、试了几次。

`qing.scr` 这样选：

1. 读 `good`、`next`、试次块。
2. `next` 没有、或者槽和 `good` 一样：开 `good`。
3. `next` 的编号和试次块里的不一样：新的一次试，次数记 1，写回试次块，开 `next` 的槽。
4. 编号一样、次数不到 3：次数加 1，写回，开 `next` 的槽。
5. 次数到了 3：开 `good`。
6. 开哪个槽都写进启动参数（`qing.slot=a` 或者 `b`）。槽里的文件缺了、`booti` 不认：试 `good`；`good` 也不行，开出厂系统（和现在一样）。

Linux 这边（qinit）：

- 新槽起来跑满 20 秒没崩：`good` 改成这个槽，删掉 `next`。写法是先写 `.new`，同步，再改名。
- 退回到老槽起来：`next` 还在，槽不是自己。删掉 `next`，日志里写「新的槽试了三次没起来，退回了」。屏上不写（以后要写再加）。
- 升级（`ota.rs` 加第三种开机：`qing.scr`）：写不在用的那个槽，验过，再写 `next`。

为什么这样分：U-Boot 写裸的块用 `mmc write`，不经过文件系统，可靠；Linux 写 ext4 可靠。两边都不碰厂商的环境。
断电的情况：U-Boot 写试次块时断电，块坏了（魔数不对）就当没有，算新的一次试，最多多试一次。Linux 改名是原子的。

### 3. 发布：和 VibePlay 一样

- orakimini 的 `product/qing.toml` 加 `[update]`：`url = "https://updates.korekore.ai/orakimini"`、`product = "orakimini"`、`machine = "longmini"`、`version = "1.0.0"`、`channel = "stable"`。
- 清单和文件放在 R2 的 `korekore-updates` 桶的 `orakimini/` 下面，令牌用 VibePlay 那份（`~/.config/qing/r2-updates.env`）。
- 签名的私钥在 dragon 的 Mac：`~/.config/qing/orakimini-update.key`。公钥在 orakimini 的 `product/update-keys/`，出镜像时放进 `/etc/qing-ota/`，也写进 `install.sh`。
- orakimini 加 `product/release.sh`，照 VibePlay 的写：出镜像，`qing ota release` 写清单、签名，传到 R2，从线上取回来比。默认发 `beta`，`promote` 放到 `stable`。
- 发布的镜像不带模型：没有 key，也不替用户定用哪家。用哪家、型号、地址、key 都是用户自己在设置里填（屏上的设置或者控制台）。
  出镜像用 `env -u QING_MODEL_KEY`，`release.sh` 查镜像里没有 key 文件。没填以前首屏写「没有 key。点这里去填。」（已经有了）。
- 发布的镜像不带 Wi‑Fi 的名字和口令。

### 4. 状态盘先留在启动分区

QingOS 的状态（设置、记忆、照片、key、Wi‑Fi 口令）现在在启动分区的 `qing-log/`（`qing.state=bootfs:qing-log`）。先不动。
启动分区 256 MiB：出厂系统用了约 56 MB，两个槽约 120 MB（一个槽：内核 32 MB、initramfs 约 12 MB、数据盘约 16 MB），剩约 80 MB 给状态。
照片 app 会先满。满了的时候，照片 app 说「存不下了」，别的照常。以后要大的：在出厂系统的根分区（p6，58 GB）上放一个文件当状态盘，另写一份。

### 5. 要先上板查的

- **试次块放在哪。** 候选是 eMMC 的 `env` 分区（p2，64 KiB）的最后一个块。出厂 Linux 的 `/etc/fw_env.config` 说环境在 SPI 闪存（`/dev/mtd3`），从 eMMC 开机的 U-Boot 可能用 p2 的头 16 KiB。
  上板查：p2 整个读出来看哪些块是空的；U-Boot 里 `env info` 看环境存在哪。最后一个块不空就不用它，再找。
- 厂商 U-Boot 有没有 `mmc write`、`setexpr`，`mmc write` 写进去重启后读得回来。
- 按住返回键上电回出厂系统（`gpio input 72`）：现在的钩子写了，没验过。装给同事以前要验过，这是同事自己回出厂系统的唯一办法。

## 代价

- 每台都要用 `install.sh` 装一次。以后钩子、`qing.scr`、试次块的格式不在线升级（和 VibeBuddy 的 ADR 0013、VibePlay 的 ADR 0001 第 11 条一样）。
  所以这一版定下来以前不给同事装：装了现在的单槽，以后只能重装。
- 升级的代码多一种开机要维护、要测。QEMU 的 U-Boot（`image/out/quboot-emmc/`，11-24 验钩子用的）照样能测 `qing.scr` 选槽和退回。
- 新槽内核起来以前就崩（qinit 都没跑），也照样数次数退回：次数是 U-Boot 数的，不靠 Linux。
- 同事的 Mac 要装 adb。

## 没做的

- 配网热点（握手后数据不通）：另做。不通的话，同事只能用 `install.sh` 把 Wi‑Fi 写进去（口令就存在 eMMC 上），dragon 要另外点头。
- Linux 和 Windows 上的 `install.sh`。
- U-Boot、出厂系统本身的升级。

## 做到哪了（2026-11-28）

| 步 | 做了什么 | 验到哪 |
|---|---|---|
| U-Boot 选槽 | `image/board/musepipro/emmc-boot.cmd` | QEMU virt 的 U-Boot（2025.01）里 11 种情况全过：`image/board/musepipro/qing-scr-test.py`。厂商 U-Boot（2022.10）上没跑过 |
| qinit 记成功 | `crates/qinit`：第三种开机 `QingScr`，挂卷标 bootfs 的 ext4，写 good、删 next；数据盘多找 `qing/<槽>/` | 单元测试 |
| 升级写槽 | `crates/qconsole/src/ota.rs`：写 `qing/<槽>/`，写 next；`/factory` 改 `qing/mode` | 单元测试 |
| Mac 上装 | `image/board/musepipro/install.sh`（模板，产品的 release.sh 填地址、公钥、编好的 qing.scr） | 签名校验对 `qing ota` 签的验过（macOS 自带的 python3 也行）。没在板子上跑过 |
| 开发时装 | `emmc-boot.sh install` 改成装进 `qing/a/` | 没在板子上跑过 |
