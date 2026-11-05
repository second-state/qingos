#!/usr/bin/env bash
# 编小黄鸭的 MCU 固件，放到 image/out/mcu/：qduck.bin（程序）和 loader.bin（Arduino 的 loader）。
# 出鸭子的镜像时 image/build.sh 把这个目录放进数据盘，擎开机对一遍、不一样就刷（crates/qbridge/src/swd.rs）。
#
#   firmware/qduck/build.sh        # 要 arduino-cli 和 arduino:zephyr 核（firmware/qmcu/README.md），
#                                  # 还要 Pololu 的 VL53L1X 库：arduino-cli lib install "VL53L1X@1.3.1"
set -euo pipefail
cd "$(dirname "$0")/../.."
OUT=image/out/mcu
B=$(mktemp -d)
trap 'rm -rf "$B"' EXIT
arduino-cli compile -b arduino:zephyr:unoq --board-options wait_linux_boot=no --output-dir "$B" firmware/qduck
mkdir -p "$OUT"
cp "$B/qduck.ino.elf-zsk.bin" "$OUT/qduck.bin"
CORE=$(arduino-cli config get directories.data)/packages/arduino/hardware/zephyr
cp "$(ls -d "$CORE"/*/ | tail -1)firmwares/zephyr-arduino_uno_q_stm32u585xx.bin" "$OUT/loader.bin"
ls -l "$OUT"
