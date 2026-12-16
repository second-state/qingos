# qmcu · MCU 端固件

跑在 Arduino UNO Q 的 STM32U585 上。管灯环、按键、旋钮、静音开关、距离传感器；
Linux 那边的核心（`qing`）通过串口告诉它状态，它自己画灯。协议见
[`crates/qbridge/src/lib.rs`](../../crates/qbridge/src/lib.rs)，一行一条、人眼能读。

## 线

| 哪头 | 设备 | 备注 |
|---|---|---|
| Linux（MPU，QRB2210） | `/dev/ttyHS1` | Qualcomm GENI 串口（内核 `CONFIG_SERIAL_QCOM_GENI`） |
| MCU（STM32U585） | `Serial2`（LPUART1） | 官方 Linux 上被 Router Bridge 占着；我们自己的系统里它就是桥 |

115200 波特。`image/machine/desk/qing.toml` 里 `[bridge] serial = "/dev/ttyHS1"`（QEMU 里是 `/dev/ttyS1`）。

## 接什么

Qwiic 口一块接一块串起来，顺序随便：Modulino **Pixels**（8 颗灯 = 灯环）、**Buttons**（A B C）、
**Knob**（旋钮）、**Distance**（ToF，报“有人走近”）。都是可选的：没接上的，`HELLO` 里 `buttons=0`、`knob=0`，
距离就不报。静音开关接 **D2 → GND**（拨到地 = 静音），没接就当没静音。

怎么用（2026-10-23 dragon 定的）：

| 动作 | 结果 | 谁管 |
|---|---|---|
| 短按 A / B / C | 核心的实体键：确认 / 以后都允许 / 取消·静音。松手时报 | 核心 |
| 长按 A / B / C 一秒 | 氛围灯换成风格 1 暖光呼吸 / 2 彩虹慢转 / 3 烛光摇曳，白闪一下 | MCU |
| 转旋钮 | 喇叭音量，一格 5%（报 `KNOB +n` / `KNOB -n`，2026-10-27 改） | 核心 |
| 点一下旋钮 | 开始听（和按 A 一样）；在听的时候再点是「说完了」（报 `KNOB CLICK`） | 核心 |
| 按住旋钮三秒 | 全部停下（报 `KNOB HOLD`） | 核心 |

风格只在 MCU 的内存里，断电回到风格 1。灯的亮度固定 40%。音量存在核心的设置 `audio.volume` 里，重启还在。

## 烧

- Arduino IDE / App Lab 选 UNO Q，库管理器装 **Arduino_Modulino**，打开 `qmcu.ino` 烧。
- 或者 `arduino-cli`。核是 `arduino:zephyr`，板是 `arduino:zephyr:unoq`：

```sh
brew install arduino-cli
arduino-cli core update-index && arduino-cli core install arduino:zephyr
arduino-cli lib install Arduino_Modulino
arduino-cli compile -b arduino:zephyr:unoq --board-options wait_linux_boot=no firmware/qmcu
arduino-cli upload  -b arduino:zephyr:unoq --board-options wait_linux_boot=no -p <串口> firmware/qmcu
```

Apple Silicon 的 Mac 上，Arduino 自带的 ctags 是 x86 的，没装 Rosetta 就报 `bad CPU type`。
`brew install universal-ctags`，把 `~/Library/Arduino15/packages/builtin/tools/ctags/5.8-arduino11/ctags`
换成指向它的链接。它不给返回类型，所以 `qmcu.ino` 自己写了函数原型。

`-p` 是出厂系统起来以后 `arduino-cli board list` 里的那个口：上传走 adb，让板子上的 openocd 经 SWD 刷 STM32。
所以要在出厂系统里刷（QingOS 里没有 adb 和 openocd）。刷完回 QingOS，桥的日志里应有 `MCU online v1, 8 LEDs, 3 buttons, knob`。

## 坑（2026-10-23 上板踩的）

- **`wait_linux_boot=no` 一定要带。** 默认是「等 Linux」：loader 等 MCU 的 PG13 被 Linux 拉高才跑程序。
  出厂系统里有服务拉它，QingOS 不拉，程序就永远不跑：灯不亮，桥收不到一个字。
- **不用 `delay()`。** 旧固件在 `setup()` 里有一个 `delay(50)`，一直停在初始化，进不了主循环。
  同样的初始化放进一个只数数的小程序，`delay(100)` 又是好的。原因没查到。
  去掉所有 `delay`、要等就比 `millis()` 以后，固件就跑起来了。
- 上板查问题：出厂系统里 `/opt/openocd/bin/openocd -s /opt/openocd/share/openocd/scripts -s /opt/openocd -f openocd_gpiod.cfg -c "init; ..."`
  不停 CPU 也能 `read_memory` 读全局变量。编的时候加 `link_mode=static`，全局变量的地址用 `arm-zephyr-eabi-nm` 查。

## 先在电脑上看

没板子也能看整条链路：`qmcu-sim` 是同一份协议的模拟 MCU，灯环画成一行字。

```sh
# 开发机：模拟 MCU 开个 socket，qing 连上去
target/debug/qmcu-sim --listen /tmp/mcu.sock
# 另一个终端；qing.toml 里 [bridge] serial = "/tmp/mcu.sock"
cargo run --bin qing

# QEMU：第二个串口已经接到 image/out/mcu.sock
image/run.sh
target/debug/qmcu-sim --socket image/out/mcu.sock          # 另一个终端
target/debug/qmcu-sim --socket image/out/mcu.sock --script "wait needsyou;press A"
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
