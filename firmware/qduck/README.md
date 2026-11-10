# qduck · 小黄鸭的 MCU 固件

跑在 UNO Q 的 STM32U585 上（机型 VibeDuck，docs/adr/0021）。它只做实时的读写：
每 10 毫秒读 15 个舵机和 IMU，发一帧传感器给鸭子 app（`apps/duck`）；收 app 的目标角度，写给舵机。
策略、滤波、摔倒爬起都在 app 里。

## 线

| 哪头 | 设备 | 备注 |
|---|---|---|
| MPU ↔ MCU | `/dev/ttyHS1` ↔ `Serial2`（lpuart1） | 2 Mbps，二进制帧（`crates/qbridge/src/frame.rs`），开了 UART 的 FIFO |
| 舵机 | `Serial1`（usart1，D0/D1） | 1 Mbps，飞特 SCS 协议。号 10–14 左腿，20–24 右腿，30–33 脖子和头，34 嘴 |
| IMU | `Wire`（D20/D21） | QMI8658，400 kHz，地址 0x6A 或 0x6B |
| 键和灯 | `Wire1`（Qwiic） | Modulino Buttons、Pixels，都可选 |

帧的两个通道：

- 通道 1（app）：传感器帧、目标帧、中位校准和它的结果、舵机的体况，格式在 `apps/duck/src/wire.rs`。
- 通道 0（系统）：一帧一行桥协议的字（`crates/qbridge/src/lib.rs`）。MCU 发 `HELLO`、`BTN A DOWN`、`HALT`、`LOG …`；
  运行时发 `HELLO`、`RING …`、`BLINK`。键走实体键的通道，`HALT` 是全部停下。

## 做什么

| 什么时候 | 做什么 |
|---|---|
| 收到目标，模式 1 | 写目标角度（第一次用力时把嘴的增益设成 KP 10、KD 20） |
| 模式 0，或者 500 毫秒没新目标（收到第一个之后才算），或者 IMU 0.1 秒没新数 | 舵机放松 |
| IMU 读不到 | 不发传感器帧（app 0.15 秒收不到就自己停）；一秒试一次重新配，报 `LOG` |
| 舵机有没回话的 | 报 `LOG 舵机只回了 n 个（位图）` |
| 每秒 | 发一帧体况：每个舵机的温度、电压、错误字节 |
| 有舵机到 65°C | 舵机放松，传感器帧的标记带上「太热」；都凉到 55°C 以下再听目标。鸭子 app 在 60°C 就先坐下了 |
| 按住一个键三秒 | 报 `HALT`，那次松手不再报键 |
| 收到舵机工具（类型 6） | 查总线、改号、改增益、设保护，做完回类型 7（`apps/duck/src/wire.rs`）。除了这次开机的增益，都只在放松时做 |

舵机工具照 XGO 的 `sketch/scs_bus.h` 和飞特 STS 的寄存器表：
- 查总线：ping 0–253 号，一个周期六个，一个号等 1 毫秒；回了话的再读型号（3–4）、电压和温度（62–63）。XGO 一个号等 6 毫秒、不读别的。
- 写 EEPROM（号 5、增益 21–22、卸载条件 19、保护电流 28–29）：先把锁 55 写成 0，写完写回 1。XGO 不写回 1，飞特的说明要写回。
- 这次开机的增益写 50、51：飞特的表里这两个是空的，XGO 这么用。到货用读回来的数对一下。
- 保护：开是卸载条件 0x0D（电压、过热、过流），关是 0x04（只管过热），和 XGO 一样。XGO 用广播写，这里一个一个写、读回来对。

换算照 XGO 的运行时：舵机中位 2047，4095 步一圈，15 个舵机方向都是负的；
IMU 芯片的 y、z、x 是躯干的前、左、上。角度是弧度，加速度是比力（站着 +9.8 朝上），角速度是弧度/秒。

## 编和刷

```sh
firmware/qduck/build.sh        # 编，放到 image/out/mcu/（qduck.bin 和 loader.bin）
```

代码在 `duck.cpp`，`qduck.ino` 只有说明：Arduino 的构建器只给 `.ino` 生成函数原型，Mac 上它生成错（`firmware/qmcu/README.md`）。

**QingOS 自己刷**（`crates/qbridge/src/swd.rs`）：鸭子的镜像（`MACHINE=vibeduck`）把 `image/out/mcu/` 放进数据盘。
开机时运行时比数据盘上的固件和状态盘上记的（`/var/qing/mcu-flashed.bin`）：一样就不动；不一样就用 TLMM 的
gpio26（SWCLK）、gpio25（SWDIO）、gpio38（复位）模拟 SWD，拉着复位连上、停住 CPU，读回来比，不一样的擦了写、
再读回来比，最后复位跑起来。loader 在 0x0800_0000，程序在 0x0810_0000，和 Arduino 的上传一样。
日志里是 `[mcu] 刷固件：…`。

也能在出厂系统里用 Arduino 的路刷（`arduino-cli upload`，和 `firmware/qmcu` 一样，要带 `wait_linux_boot=no`）。

## 硬件到了要对的

- 关节的方向和零点：先不装腿，看 `LOG` 里舵机都在，再让 app 发站姿，对照 XGO 的图看姿势。
- IMU 的轴：躺平、竖起来，看 app 算的重力方向对不对（`sim/vibeduck` 里同一套 app 是对的）。
- SWD 的三根线和速度：`[mcu] 刷固件` 那几行。连不上先查出厂系统的 `/opt/openocd/openocd_gpiod.cfg`。
- 舵机工具的寄存器：真舵机的型号（3–4 号）读出来是多少；改了这次开机的增益，50、51 号读回来对不对；一个号等 1 毫秒够不够。
