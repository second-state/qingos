# 机型 VibeDuck（小黄鸭）

照 XGO-Duck 的硬件：Arduino UNO Q、Luwu 扩展板、15 个飞特舵机、QMI8658 姿态传感器、USB 声卡。没屏。
方案在 docs/adr/0021。这一页是硬件到了那天照着做的事。

## 到货前已经做好的

| 什么 | 在哪 | 怎么验过 |
|---|---|---|
| 机型的配置：没屏、MCU 走二进制帧、配网热点 | `qing.toml` | `MACHINE=vibeduck ARCH=arm64 image/docker/build.sh` |
| 鸭子 app：七个策略、控制回路 | `apps/duck` | `sim/vibeduck/e2e.sh`（开发机上对着仿真） |
| MCU 固件：舵机、IMU、超时放松、键、日志 | `firmware/qduck` | 编过（98 KB）；没上板 |
| 擎自己刷 STM32（三根 GPIO 模拟 SWD） | `crates/qbridge/src/swd.rs` | 按位模拟的芯片（`cargo test -p qbridge`）；没上板 |
| 镜像在 QEMU 里对着仿真走 | `image/duck-test.sh` | 七项都过 |
| 配网热点：手机连上来填家里的 Wi‑Fi | `crates/qnet/src/ap.rs` | `image/setup-ap-test.sh`（QEMU，模拟网卡）；没上板 |

## 到货那天

### 1. 出厂系统上先走一遍（ADR 0021 顺序第 3 步）

用 XGO 的程序装好、校准、走起来。先确认硬件没问题，再换擎。顺手抄下这些（擎要用）：

```sh
cat /proc/asound/cards                          # USB 声卡叫什么、排第几
ls /dev/ttyHS*                                  # MPU 和 MCU 之间那条线
cat /opt/openocd/openocd_gpiod.cfg              # SWD 的三根线：应该是 gpiochip 的 26、25、38
```

- XGO 的校准存在哪：舵机自己的 EEPROM（零点偏移），还是 XGO 程序的文件。存在文件里的要搬到擎（固件或 app）。
- 舵机号：10–14 左腿、20–24 右腿、30–33 脖子和头、34 嘴。和 `firmware/qduck/duck.cpp` 的 `IDS` 对一下。

### 2. 出擎的镜像，装上

```sh
firmware/qduck/build.sh                         # MCU 固件 → image/out/mcu/
sim/vibeduck/get.sh                             # 鸭子 app 要的策略文件
MACHINE=vibeduck ARCH=arm64 image/docker/build.sh
```

装法和桌屏一样（image/board/unoq/README.md），先 `install.sh --try --dev` 只试一次。
开发者模式下控制台口令是 `1234`（`dev_code`）。不开的话口令开机随机，没屏、没合成时念不出来。三处和桌屏不一样：

- 设备树用 USB 主机的那份：USB 声卡要插在板子的 USB‑C 上。`DTB=qrb2210-arduino-imola-host.dtb`。
  这样就没有 USB 串口了，日志走 Wi‑Fi（`scripts/board-log.sh`）。所以先连上 Wi‑Fi（下一步）。
- `[audio] alsa = "auto"`：板载声卡要是排在 USB 卡前面，写 USB 卡的名字。
- 实体键：接 Modulino Buttons 之前，控制台网页的 A、B、C 算实体键（`[console] keys = true`）。接上改成 false。

### 3. 开机看这几行

| 看什么 | 日志里是 | 不对的话 |
|---|---|---|
| 刷 MCU | `[mcu] 刷固件：…`，最后是写好、跑起来 | 连不上：对一下第 1 步抄的三根线，改 `[bridge] swd` |
| MCU 起来了 | `[mcu] …`（固件的 `LOG`）、桥的 `HELLO` | 帧对不上：`[bridge] baud` 两头都是 2 Mbps |
| 舵机都在 | 没有 `舵机只回了 n 个` | 位图里缺的那几个：查线、查号 |
| IMU | 没有 `IMU 读不到` | 地址 0x6A 还是 0x6B；线在 D20、D21 |
| 配网热点 | `[ap] 热点「VibeDuck」开了` | `没有无线网卡`：modem 没起来，看 `scripts/board-log.sh state` |

手机连「VibeDuck」（口令 `qing1234`），会弹出配网页；不弹就开 http://192.168.4.1/ 。
填家里的 Wi‑Fi。升上去两声是连上了，降下来两声是没连上（热点再开）。连上以后手机回到家里的网，开 http://qing.local/ 。

### 4. 先不装腿，对方向和零点

- 发站姿（控制台里说「站起来」），对照 XGO 的图看每个关节。方向反了的改 `SIGN`（现在 15 个都是 −1），零点偏了的看第 1 步的校准。
- 躺平、竖起来，看 app 算的重力方向（`状态` 能力）。IMU 的轴在 `readImu` 里换。
- 嘴的增益是临时的（KP 10、KD 20），夹太紧就调小。

### 5. 装上腿，量

- 定频一次算多久：每五分钟一行 `[wasm] duck：一次平均 … 毫秒，最长 … 毫秒`。一个周期 20 毫秒，最长要明显小于它。
- 走一段，和仿真比：仿真里要 0.15 米/秒，走出 0.10 米/秒。
- 按住一个实体键三秒：全部停下。拔掉 MPU 和 MCU 之间的线（或者 `/quit`）：0.5 秒内舵机放松。
