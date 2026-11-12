# 机型 game（游戏机）

照 Anbernic RG 34XXSP：全志 H700（四个 A53）、1 GB 内存、3.4 寸 720×480 屏、翻盖。没有触摸，没有麦克风。
方案在 docs/adr/0030（游戏是占整屏的 app）和 0031（先在 QEMU 里出）。这一页是硬件到了那天照着做的事。

## 到货前已经做好的

| 什么 | 在哪 | 怎么验过 |
|---|---|---|
| 机型的配置：家只列整屏 app，没有触摸、没有麦克风 | `qing.toml` | `MACHINE=game ARCH=arm64 image/docker/build.sh` |
| 整屏页、逐帧画面、按键状态、音调 | `qfull`（在 qingos-sdk 里）、`crates/qscreen` | `image/game-test.sh` |
| 十字键选按钮，A 按，B 回；菜单键叠菜单层 | `crates/qscreen` | `image/game-test.sh` |
| 随时存档、关机前存、下次问接着玩 | `crates/qmcp`、`crates/qscreen` | `image/game-test.sh`（开两次机） |
| 截图键、音量键、亮度 | `crates/qscreen/src/input.rs` | 单元测试、`image/game-test.sh` |
| 像素主题 | 产品 `vibeplay` | `cargo test -p qscreen pixel_theme` |
| 合盖停，开盖接着（ADR 0030 第 22 条） | `crates/qscreen`（`SW_LID`） | `image/game-test.sh`，盖子用控制台 `/api/lid` 替 |
| 键码能在机型配置里改 | `[screen.keys]`、`crates/qscreen/src/input.rs` | `cargo test -p qscreen machine_keys` |
| 预装 VibeBuddy 的 app（ADR 0035）：从 second-state/vibebuddy 钉住的提交编进去 | `qing.toml` 的 `[[image.git]]`、`image/build.sh` | `image/git-app-test.sh` |
| 到货那天收硬件样子的脚本 | `scripts/game-arrival.py` | `--selftest` |
| 板子 `rg34xxsp`：内核（7.2 加 ROCKNIX 的 8 个补丁）、两版屏的设备树、两种内存的 U-Boot、SD 卡镜像 | `image/board/rg34xxsp/` | 编过（`BOARD=rg34xxsp`）；内核在 QEMU 里跑过 `image/game-test.sh`（`QING_KERNEL=image/out/rg34xxsp/Image`）；没上板 |

## 到货

照 ADR 0030 顺序第 7、8 步：先在 ROCKNIX 里看硬件和设备树写的一样不一样，再起 QingOS。

### 1. 装 ROCKNIX，开 SSH

- 出厂卡先留着（里面是 Anbernic 的系统），别格式化。另拿一张卡。
- 下 ROCKNIX 的 H700 镜像（RG34XXSP 在 H700 那一组里），写到卡上，插 TF1 开机。
- 设置里连家里的 Wi‑Fi，打开 SSH。SSH 的口令在 ROCKNIX 设置里改，不写进仓库。
- 开发机上 `ssh root@rocknix.local` 能进去，再往下走。可以先 `ssh-copy-id`，脚本就不用一次一次输口令。

### 2. 收一遍硬件的样子，录键码

```sh
scripts/game-arrival.py              # 收原文、一个一个让你按键、出报告
GAME_HOST=root@192.168.1.23 scripts/game-arrival.py   # 不叫 rocknix.local 时
```

它收 `lsmod`、`dmesg`、设备树、声卡、`/proc/bus/input/devices`、电池、背光、屏的模式、网卡、固件目录。
然后对 ADR 0030「验证结果」一项一项判：CPU、内存、Wi‑Fi（rtw88 的 8821cs）、面板驱动、屏是哪一版、720×480、
声卡只有放音、AXP717 的电池、背光、`SW_LID`、手柄键、摇杆。
录键码时说按哪个就按哪个，20 秒内。结果在 `image/out/arrival/game-日期-时分/`：

- `report.md`：一项一行。「不对」的那几项要先弄清楚，再做第 3 步。
- `keys.toml`：抄进 `qing.toml` 的 `[screen.keys]`。和默认一样的不用抄。照调研，应该全和默认一样。
- `raw.txt`：原文。以后改脚本，用 `--report raw.txt` 再出一次报告。

不对的话：

- **Wi‑Fi 不是 8821cs**：换了批次的板子换了网卡。`raw.txt` 的 `mmc` 一节有 SDIO 的厂商号和设备号，照它找驱动，改板子的内核配置。
- **面板驱动不是 panel-mipi-dpi-spi**：ROCKNIX 换了做法。看 `dmesg` 里 panel 的那几行，跟着改板子的补丁。
- **屏是 v2**：出 SD 卡镜像时用 `PANEL=v2`（见 image/board/rg34xxsp/README.md）。认不出版本时先试 v1，不亮换 v2。
- **没有 SW_LID**：合盖停就靠不住了。看 `input` 一节有没有霍尔开关报成别的键，有就在 `[screen.keys]` 之外另想办法。
- **键码和默认的不一样**：只写进 `[screen.keys]`，不改 `crates/qscreen/src/input.rs` 里的默认表。

### 3. 起 QingOS

照 `image/board/rg34xxsp/README.md` 出板子的镜像，写到另一张卡上。开机看这几行：

```
[screen] 按键状态 /dev/input/eventN
[screen] 电源键 /dev/input/eventN
控制台 http://<地址>/  口令 NNNN
```

- 家上按十字键出选中框，A 开一款游戏，菜单键叠菜单层，B 回家。
- 合上盖子屏黑，日志里有 `[screen] 盖子合上了`；打开接着玩。
- 音量键、菜单键加上下调亮度，菜单键加 A 截图（存在 `/var/qing/shots/`）。
- 量两样（ADR 0030「还验不了的」）：一帧加放大要多久，能不能稳 60 帧；键按下到画面变要多久，要在 50 毫秒以内。

### 4. 还没做、等硬件的

- 没电前自动存：电量低到关机线、合盖久了要关机时存 `auto.sav`（ADR 0030 第 20 条）。
- 摇杆当十字键用（`rocknix-singleadc-joypad`）。
- 在板子上连跑几天，看存档、Wi‑Fi、升级。
