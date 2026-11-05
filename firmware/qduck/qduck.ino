// 擎 · 小黄鸭（VibeDuck）的 MCU 固件（Arduino UNO Q 上的 STM32U585），docs/adr/0021。
//
// 它只做实时的读写，不做决定：每 10 毫秒读 15 个舵机和 IMU，发一帧传感器给鸭子 app；
// 收鸭子 app 的目标角度，写给舵机。策略、滤波、摔倒爬起都在 app 里。
// 500 毫秒没收到目标（收到第一个之后才算），或者 IMU 读不到，舵机放松。
//
// 线：
//   MPU（Linux，/dev/ttyHS1）↔ Serial2（lpuart1），2 Mbps，二进制帧（crates/qbridge/src/frame.rs）：
//     A5 5A | 通道 u8 | 长度 u16 | 内容 | CRC-16/CCITT-FALSE u16，小端
//     通道 1（app）：鸭子 app 的传感器帧、目标帧、中位校准、舵机的体况、测距（apps/duck/src/wire.rs）
//     通道 0（系统）：一帧一行桥协议的字（crates/qbridge/src/lib.rs）：键、全部停下、灯、日志
//   舵机：Serial1（usart1，D0/D1），1 Mbps，飞特 SCS 协议，15 个舵机（号 10–14 左腿，20–24 右腿，30–33 脖子和头，34 嘴）
//   IMU：QMI8658，Wire（D20/D21），400 kHz，地址 0x6A 或 0x6B。后面的测距 VL6180X（TOF050C，0x29）也在这条线上，可选
//   Qwiic 口（Wire1）：Modulino Buttons（实体键）、Pixels（灯）、前面的测距 VL53L1X（TOF400C，0x29）。都可选
//
// 换算照 XGO 的运行时（舵机中位 2047，4095 步一圈，15 个舵机的方向都是负的；IMU 怎么装的见 readImu）。
// 角度是弧度，关节顺序是策略的顺序（左腿 5、脖子和头 4、右腿 5），第 15 个是嘴。
//
// 编、刷：看 README。要 wait_linux_boot=no。setup() 和 loop() 里不用 delay()（firmware/qmcu/README.md「坑」）。
//
// 代码在 duck.cpp。
