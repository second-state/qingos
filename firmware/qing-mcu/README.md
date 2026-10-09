# qing-mcu · MCU 端固件

跑在 Arduino UNO Q 的 STM32U585 上。管灯环、按键、静音开关、距离传感器；
Linux 那边的核心（`qing`）通过串口告诉它状态，它自己画灯。协议见
[`crates/qing-bridge/src/lib.rs`](../../crates/qing-bridge/src/lib.rs)，一行一条、人眼能读。

## 线

| 哪头 | 设备 | 备注 |
|---|---|---|
| Linux（MPU，QRB2210） | `/dev/ttyHS1` | Qualcomm GENI 串口（内核 `CONFIG_SERIAL_QCOM_GENI`） |
| MCU（STM32U585） | `Serial2`（LPUART1） | 官方 Linux 上被 Router Bridge 占着；我们自己的系统里它就是桥 |

115200 波特。`image/qing.toml` 里 `[bridge] serial = "/dev/ttyHS1"`（QEMU 里是 `/dev/ttyS1`）。

## 接什么

Qwiic 口串起来：Modulino **Pixels**（8 颗灯 = 灯环）、Modulino **Buttons**（A 确认 / B 常设 / C 取消·静音）、
Modulino **Distance**（ToF，报“有人走近”）。都是可选的：没接上的，`HELLO` 里 `buttons=0`，
距离就不报。静音开关接 **D2 → GND**（拨到地 = 静音），没接就当没静音。

## 烧

- Arduino IDE / App Lab 选 UNO Q，库管理器装 **Arduino_Modulino**，打开 `qing-mcu.ino` 烧。
- 或者 `arduino-cli`。核是 `arduino:zephyr`，板是 `arduino:zephyr:unoq`：

```sh
brew install arduino-cli
arduino-cli core update-index && arduino-cli core install arduino:zephyr
arduino-cli lib install Arduino_Modulino
arduino-cli compile -b arduino:zephyr:unoq firmware/qing-mcu      # 2026-10-09 在 Mac 上编过：106 KB，13%
arduino-cli upload  -b arduino:zephyr:unoq -p <串口> firmware/qing-mcu
```

Apple Silicon 的 Mac 上，Arduino 自带的 ctags 是 x86 的，没装 Rosetta 就报 `bad CPU type`。
`brew install universal-ctags`，把 `~/Library/Arduino15/packages/builtin/tools/ctags/5.8-arduino11/ctags`
换成指向它的链接。它不给返回类型，所以 `qing-mcu.ino` 自己写了函数原型。

烧完串口助手连 Serial2 那条线发 `HELLO`，应回 `HELLO v1 leds=8 buttons=3`；发 `RING needsyou` 灯环变黄闪。

## 先在电脑上看

没板子也能看整条链路：`qing-mcu-sim` 是同一份协议的模拟 MCU，灯环画成一行字。

```sh
# 开发机：模拟 MCU 开个 socket，qing 连上去
target/debug/qing-mcu-sim --listen /tmp/mcu.sock
# 另一个终端；qing.toml 里 [bridge] serial = "/tmp/mcu.sock"
cargo run --bin qing

# QEMU：第二个串口已经接到 image/out/mcu.sock
image/run.sh
target/debug/qing-mcu-sim --socket image/out/mcu.sock          # 另一个终端
target/debug/qing-mcu-sim --socket image/out/mcu.sock --script "wait needsyou;press A"
```

`image/smoke.sh` 就是这么验的：两次确认都是模拟 MCU 按的键。

## 灯怎么画

| 状态 | 样子 |
|---|---|
| idle 息 | 一颗暖灯慢呼吸 |
| listening 听 | 全白轻呼吸 |
| thinking 想 | 蓝点转圈 |
| working 做 | 青色两点对转 |
| needsyou 问 | 全黄明显闪：要你按键了 |
| muted 静 | 一颗红灯常亮 |
| BLINK | 全白闪 150 ms（本地的事做完了，不说话） |
