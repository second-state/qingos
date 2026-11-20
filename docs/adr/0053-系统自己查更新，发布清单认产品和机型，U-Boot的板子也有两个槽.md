# 系统自己查更新，发布清单认产品和机型，U-Boot 的板子也有两个槽

状态：2026-11-20 提议。dragon 看了方案，说先写 ADR。还没做。
产品那头的选择（地址、通道、钥匙、发布脚本）写在产品仓库，第一个是 VibePlay 的 `docs/adr/0001`。
这一份接着 ADR 0020（板子、机型、产品分开）第「先不做的」里的「升级包认产品」，和 ADR 0047。

## 背景

**已经有的**（`crates/qconsole/src/ota.rs`、`crates/qinit`、`scripts/ota-pack.sh`）：

- 桌屏的启动分区上有两个槽：`/qing/a/`、`/qing/b/`。槽里是内核、initramfs、设备树。
- 升级包是一个目录：`SHA256SUMS`、`SHA256SUMS.sig`，加上列到的文件。签名是 Ed25519，公钥在 `/etc/qing-ota/`。
- 升级写进不在用的槽。systemd-boot 给新槽三次机会。运行时跑满 20 秒，qinit 记下「启动成功」。三次都没成功，systemd-boot 退回旧槽。
  `image/boot-fallback-test.sh` 在 QEMU 里验过退回。

**缺的**：

1. 设备不自己查新版本。人要在控制台填一个网址（`POST /api/ota`）。
2. 升级包不写给哪个产品、哪个机型。别的产品的包，签名对就能装上。
3. 板子 `rg34xxsp` 用 U-Boot 读 `extlinux/extlinux.conf`，卡上只有一份系统。extlinux 不数启动次数，新系统坏了退不回去。
4. 数据盘 `qing-data.squashfs` 写在状态盘上，两个槽共用。退回旧槽以后，旧系统用的是新数据盘。
5. 版本只有 qingos 的 `0.1.0（日期 提交）`。一个镜像里还有产品仓库的东西（机型配置、主题、预装的 app），这个版本号说不清。
6. 版本号有三个，互相对不上：qingos 0.1.0，qingos-sdk 0.3.0，vibeplay-sdk 0.4.0。集市列表的 `system`（ADR 0038）比的是 qingos 的版本，可是没有人写过它。

**VibeBuddy 怎么做**（它的 ADR 0010、0013）：一份签名的更新清单放在 R2 的固定地址上。daemon 开机查、每天查、人按按钮查，只发平台和版本。
清单带 `generated_at`，比上次旧的不收。每次更新都要人确认。固件两个槽，新固件开机自己确认，没确认就退回。

**业界**：

| 做法 | 认目标 | 退回 | 从哪拿 |
|---|---|---|---|
| Android A/B | 包里写 `ro.product.device`，对不上不装 | 槽有试的次数 | 服务器，能分批放 |
| ChromeOS | 设备发 board、通道、版本 | GPT 里的 priority、tries、successful | Omaha 协议 |
| RAUC（Steam Deck 用） | 包的 `compatible` 要和设备的一样 | U-Boot bootchooser：`BOOT_ORDER`、`BOOT_A_LEFT` | 静态文件或 hawkBit |
| Mender | 包里列 `device_type` | U-Boot `bootcount`、`altbootcmd` | 服务器按设备组发 |
| TUF / Uptane | 签名的元数据 | 不管 | 防旧元数据、防降级、元数据过期、能换钥匙 |

共同点：包写给谁用，设备自己查；两个槽加试的次数加开机后确认；签名的元数据，旧的不收，低的版本不装；有通道。

## 决定

### 1. 词

写进 CONTEXT.md：

- **发布**：一个产品、一个机型的一版镜像。能装的单位是发布，不是 qingos。qingos 自己装不上设备。
- **发布清单**：一个通道上最新的那个发布，签过名。
- **通道**：发布的一条线，比如 `stable`、`beta`。产品定有哪几条。
- **槽**：启动分区上的一份系统。设备有两个：`a`、`b`。

### 2. 作者和人只看产品版本

2026-11-20 和 dragon 讨论后定。

- **产品版本**：产品定的 semver。它给发布排先后，设备只装比自己新的。设备的「系统」页写它，加上两个仓库的提交。
- **集市的 app 写「最低产品版本」**，不写 qingos 的版本：
  - 集市只给一个产品的设备用（ADR 0037）。作者要知道的是「这个产品哪一版能跑我的游戏」，人要知道的是「我的设备要不要升级」。
  - 能不能跑不只看 qingos 的接口，还看这个产品开没开那项能力。只有产品版本说得清。
  - 作者不手写。产品的 SDK 打包时自动写（VibePlay 是 `vibeplay pack`，见 VibePlay ADR 0001）。
- **集市列表的字段改名**：ADR 0038 的 `system` 改成 `min_version`，意思是最低产品版本。设备两个都读，`min_version` 优先。
  vibeplay-sdk 的 `pack` 不写 `system`，所以改名多半不用迁移。做之前查一遍线上的集市列表，有写了的再说。
- **设备比的是自己的产品版本**（`[update] version`）。没有 `[update]` 的镜像（参考机型、开发）和 qingos 自己的版本比。
- **qingos 的接口版本**：qingos-sdk（`qapp`、`qfull`）的版本，现在是 0.3.0。只在两个地方用，作者和人都看不到：
  - 产品的 SDK 钉一个 qingos-sdk 版本，记下这版接口从产品哪一版开始有。
  - 发布清单写 `interface`。出发布时检查它不比上一个发布低。低了，产品版本升了接口反而少了，SDK 记的那个对应就错了。
  - qingos 的运行时要写明自己给的是哪一版接口（`qcore::INTERFACE`），和 qingos-sdk 的版本一起加。qingos 的 `Cargo.toml` 版本（0.1.0）以后只当构建号看。
- **集市页的提示**：游戏要的 `min_version` 比设备新时，设备拿它对发布清单的 `version`：
  - 最新的发布够了：「更新到 VibePlay 1.2.0 就能装」，有一个「更新」按钮。
  - 最新的发布也不够：「这台设备还不能装这个游戏」。

### 3. 设备怎么认自己

产品的 qing.toml 写 `[update]`：

```toml
[update]
url = "https://updates.example.com/<产品>"   # 发布清单的根
product = "vibeplay"
machine = "game"
version = "1.0.0"                            # 产品版本
channel = "stable"                           # 出厂的通道
```

- 一个机型只给一个产品用（ADR 0047），所以 `machine` 也写在产品这里。
- 出镜像时 `image/build.sh` 往这张表里加一行 `build`：qingos 和产品仓库的提交。
- 公钥照旧放 `/etc/qing-ota/`。出镜像时从产品写的目录拷（`[update] keys`，从写它的文件算），不写还是 `image/ota-keys/`。
- 没有 `[update]` 的镜像（参考机型、开发）不自己查，控制台推的照旧能装。

### 4. 发布清单

设备取 `<url>/<machine>/<channel>.json` 和 `<url>/<machine>/<channel>.json.sig`。签名的做法和集市列表一样：签 JSON 的原样字节，base64（ADR 0038）。

```json
{
  "format": 1,
  "product": "vibeplay",
  "machine": "game",
  "channel": "stable",
  "published": "2026-11-21T10:00:00Z",
  "version": "1.2.0",
  "interface": "0.3.0",
  "build": "qingos 0902a3d · vibeplay 1df9b99",
  "files": [
    { "name": "Image", "path": "files/1.2.0/Image", "sha256": "…", "size": 12345678 }
  ],
  "card": { "path": "files/1.2.0/qing-rg34xxsp.img.gz", "sha256": "…", "size": 123456789,
            "extract_sha256": "…", "extract_size": 1358954496 },
  "notes": { "en": "…", "zh": "…" }
}
```

- `product`、`machine` 要和设备的一样，不一样整份不收。`channel` 也要和取的那条一样。
- `published` 比设备上次收下的旧，不收。这样别人拿旧清单重放，藏不住新版本。
- `version` 不比设备的新，不装。要退回旧代码，就发一个版本号更高的发布。
- `path` 从 `<url>` 算。文件放在 `files/<版本>/`，几条通道共用。
- 一条通道只写最新的一个发布：每个发布都是整包，从哪一版都能直接到最新的。以后要「先升到某一版」，加一个 `min_from` 字段。
- `notes` 照集市的取法：先取界面的语言，没有取 `en`。
- `card` 是这个发布的整卡镜像，给出厂写卡用（dragon 11-20 定）。设备不下载它，也不读这个字段。
  - 和 `files` 是同一次构建，版本号一样。所以出厂的每一台都是一个正式发布，装完开机就是这条通道最新的版本。
  - gzip 压缩：浏览器自带 gzip 解压（`DecompressionStream`），写卡页面不用另外带库。
  - `sha256`、`size` 是 `.gz` 文件本身的；`extract_sha256`、`extract_size` 是解压以后的整卡镜像的。
  - 写卡的工具由产品定。产品要别的格式的清单（比如 Raspberry Pi Imager 的），由产品的发布脚本从 `card` 生成。
  - 镜像里只有公钥，没有秘密，和 `files` 一样放在公开的地址下。
  - 没有整卡镜像的板子（UNO Q 装在出厂系统旁边）不写这个字段。
- 设备不认的字段跳过。`format` 不认，整份不收。
- **一个机型现在只支持一种硬件组合**（dragon 11-20 定）。`rg34xxsp` 只支持手上这台的样子：内存 LPDDR3、屏 v2。
  - 内存类型定了 U-Boot 的 SPL 怎么初始化内存，也定了 dcdc3 的电压（LPDDR3 1.2 V，LPDDR4 1.1 V），U-Boot 和设备树里都有。屏的版本定了用哪份设备树。
  - 别的组合我们没见过，出了也没法验。所以一个发布只带这一份设备树，出厂的卡也只有这一种。
  - `mk-sd.sh` 的 `DDR=`、`PANEL=` 留着，默认改成 `lpddr3`、`v2`。别的组合能出卡，不发。
  - 以后真出现别的组合：一个发布带上几份设备树（或者像 ROCKNIX 那样用 overlay 改电压），设备留着自己选的那份（第 7 条的 `FDT_FILE`），不分发布。
  - 内存不对时 SPL 起不来，屏是黑的，系统报不了错。所以每批货先拿一台开机试，亮了再批量写卡。

### 5. 查、下载、装

- **什么时候查**：联网以后查一次，以后每天一次，「设置 → 系统」里有「检查更新」。只发一个 GET，路径里有机型和通道，不发设备的 ID。
  设置里能关掉自动查。
- **下载**：只在 Wi‑Fi 上，后台下到状态盘上的临时目录，一个文件一个文件验 sha256。状态盘空间不够，不下，屏上说。
- **写槽**：全验过才写进不在用的槽，再改启动的顺序（第 7 条）。有电池的机型：电量低于 30% 而且没插电，不写，等充电。
- **重启要人点**。系统不自己重启：前台可能在玩游戏，可能有 agent 在叫人。屏上说「新版本装好了，重启以后用」，有一个「重启」按钮。
  前台是整屏 app 时不弹，回家时再说。产品可以选「先问再下载」（`[update] ask = "download"`），不写是「下完再问重启」。
- **退回以后**：设备起来发现自己在旧槽，而上次写的是新槽，就在「系统」页说「这一版起不来，退回了」，并记下这一版。同一版不再给，等更新的版本。
- **控制台推的升级照旧**（`POST /api/ota`），给开发用。它也要过第 4 条的检查：签名、产品、机型。推的可以不比现在新（开发要装旧的）。

### 6. 槽里放什么

- 一个槽是一个完整的系统：内核、initramfs、设备树、数据盘。
- 数据盘跟着槽走，修背景第 4 条：
  - 启动分区是我们自己的（`rg34xxsp`）：放在槽里，`/qing/<槽>/qing-data.squashfs`。
  - 启动分区和出厂系统共用、空间小（UNO Q）：放在状态盘的 `/var/qing/slot-<槽>/qing-data.squashfs`。
  - qinit 按 `qing.slot` 挂对应的那份。旧位置（`/var/qing/qing-data.squashfs`）留着当最后的退路，一个版本以后去掉。

### 7. U-Boot 的板子也有两个槽（先做 `rg34xxsp`）

照 RAUC 的 bootchooser 做，变量名也照它：

- FAT 分区上：`a/`、`b/` 两个槽，`boot.scr`，`uboot.env`。不再用 `extlinux/extlinux.conf`。
- U-Boot 的环境存在 FAT 上（`CONFIG_ENV_IS_IN_FAT`）。变量：
  - `BOOT_ORDER="a b"`：先试谁。
  - `BOOT_a_LEFT=3`、`BOOT_b_LEFT=3`：还剩几次。
  - `FDT_FILE=qing-rg34xx-sp-v2.dtb`：用哪份设备树。现在只有这一份；留着这个变量，以后有别的硬件组合时用（第 4 条）。
- `boot.scr`：照 `BOOT_ORDER` 找第一个还剩次数的槽，次数减一，存环境，从这个槽起，命令行加 `qing.slot=<槽>`。
  两个都用完了，两个都重置成 3，从 `BOOT_ORDER` 的第一个起（和 RAUC 一样：总要起一个）。
- **记成功**：qinit 跑满 20 秒把 `BOOT_<槽>_LEFT` 改回 3。它自己读写 `uboot.env`（CRC32 加 `键=值\0`），不带 `fw_setenv`。
- **升级**：写好新槽，把 `BOOT_ORDER` 改成「新 旧」，`BOOT_<新>_LEFT=3`。
- **卡死也要算一次**：内核命令行加 `panic=5`。qinit 已经喂 `/dev/watchdog`，停喂 30 秒硬件重启。
  可是 `rg34xxsp` 的 kernel.config 现在只开了 QEMU 的 `I6300ESB_WDT`，要加 H700 的 `SUNXI_WATCHDOG`。
- **写环境时断电**：CRC 对不上，U-Boot 用编进去的默认环境。默认环境里没有这几个变量，`boot.scr` 开头补上：`BOOT_ORDER="a b"`，两个都是 3。最坏是起槽 a。
  qinit 和升级写 `uboot.env` 时先写 `uboot.env.new`，同步，再改名。不能从零造一份 `uboot.env`：U-Boot 认了它就不用默认环境，少了 `bootcmd` 就停在 U-Boot 里。所以只改已有的那份，没有就等 `boot.scr` 第一次开机存。
- **代价**：卡要重写一次。U-Boot 不用重编：全志的默认配置已经有 `ENV_IS_IN_FAT`（`uboot.env`，64 KiB）、`setexpr`、`saveenv`、看门狗，distro boot 找不到 extlinux 就跑 `boot.scr`（2026-11-20 查的）。以后 U-Boot、分区表、`boot.scr` 不在线升级（和 VibeBuddy 的 ADR 0013 一样）。现在只有 dragon 一台真机。
- **这一条做完以前不出货。** 按现在的卡（一个槽、extlinux）出去的机器，以后只能重写卡才能在线升级。

systemd-boot 的板子（UNO Q、QEMU）照旧用启动项的试次数，代码分两种写法，上面的检查和下载共用。

### 8. 出发布

- `scripts/ota-pack.sh` 改成 qdevice 的一个命令：`qing ota release <镜像目录> <输出目录> --channel <通道>`。
  它读镜像的 `[update]`，拷文件到 `files/<版本>/`，写发布清单，用私钥签。
  板子出了整卡镜像（`rg34xxsp` 的 `mk-sd.sh`），也压成 `.img.gz` 拷进去，写进 `card`。
- `qing ota promote <输出目录> --from beta --to stable`：同一个发布换一条通道，重写清单、重签，文件不动。
- 传到哪、用哪把钥匙由产品的脚本定。顺序：先传文件，再传清单，再从线上取回来验签名、比字节（照 VibeBuddy 的 `update-manifest.yml`）。

## 不做

- **差分包**：一个发布几十 MB，先发整包。
- **按比例分批放**：先用通道代替。以后在同一个地址后面放一个 Worker，设备不用改。
- **清单过期、几把钥匙一起签**（TUF 有）：先不做。`/etc/qing-ota/` 能放几把公钥，换钥匙时先发一个带新公钥的发布，再停用旧的。
- **MCU 的固件**（UNO Q 上的 STM32、小黄鸭的舵机板）：不在这一份里。
- **U-Boot 在线升级**：见第 7 条。
- **安全启动**：板子没有。拿到卡的人什么都能改。签名只防网络上和服务器上的人。

## 考虑过的

- **直接用 RAUC 或 SWUpdate**：要带 glib 这些 C 库，和 musl 静态链接（ADR 0015）、只有 initramfs 的系统不合。已经有八成，只借 bootchooser 的写法。
- **Mender、hawkBit 这类服务器**：现在只要一个静态文件。
- **extlinux 写两个 LABEL**：能选槽，但不数次数，新系统起不来就一直起不来。
- **像 VibeBuddy 那样列出全部发布**：它要按 App 版本挑固件。我们一个发布就是整个系统，只要最新的。
- **集市的 app 写 qingos 的接口版本**（11-20 先这样提，讨论后改了）：作者和人就要认两个号。人在掌机上只看得到产品版本，
  「要系统 0.3.0」看不懂。作者也不用知道接口版本，SDK 替他写。

## 代价

- 产品要维护自己的版本号、钥匙、发布地址，还要让 SDK 记的「接口从哪一版开始有」一直对。
- qingos-sdk 加版本时，qingos 的 `qcore::INTERFACE` 要一起加。
- 集市服务端（产品的）要收 `min_version`。
- 每个槽多一份数据盘：状态盘或启动分区多占一份（字体，要出了镜像量）。
- `rg34xxsp` 的卡要重写一次。
- systemd-boot 和 U-Boot 两种记次数的写法都要维护、都要测。

## 要验的

- qconsole：清单的检查（产品、机型、通道、`published`、版本、签名）的单元测试；集市的 `min_version` 和产品版本比、没有 `[update]` 时和 qingos 版本比；
  qinit：读写 `uboot.env` 的单元测试。
- QEMU：用 U-Boot 的 `qemu_arm64` 跑 `boot.scr`，坏槽三次后退回；`image/boot-fallback-test.sh` 加上数据盘跟槽走；
  假的发布地址走一遍：查到、下载、写槽、点重启、起来是新版本。
- 真机 `rg34xxsp`：装一个起不来的发布，看三次以后回旧槽；写环境时拔电池，看能起来。
