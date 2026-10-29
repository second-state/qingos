# qatom · Atom 摄像头和声卡

跑在 M5Stack **AtomS3R‑CAM**（ESP32‑S3，GC0308 摄像头）上，下面叠 **Atomic Voice Base**（ES8311 编解码、NS4150B 功放、一个模拟麦克风、一个喇叭）。
它让这一块东西在 USB 上成为一个标准设备。主机不用装驱动：

| 主机看到的 | 规格 |
|---|---|
| qatom camera（UVC） | MJPEG 640×480，bulk 传输，约 12 帧/秒 |
| qatom audio（UAC2） | 麦克风 1 路、喇叭 1 路，48 kHz 16 位 |

用途：插到 UNO Q 的扩展坞上，内核用 `uvcvideo` 和 `snd-usb-audio` 认它（板子内核两个都编进去了）。
qaudio 用 `[audio] capture` 单独配录音端。这样可以不靠载板上录不到音的耳麦口。

## 编和刷

```sh
source ~/.espressif/tools/activate_idf_v5.5.3.sh
idf.py build
idf.py -p /dev/cu.usbmodem1401 flash
```

刷了这个固件以后，USB 口就是摄像头加声卡，原来的 USB 串口没有了。再要刷：

1. 按住 Atom 侧面的复位键约 2 秒，它进下载模式，Mac 上出现 `/dev/cu.usbmodem*`。
2. 刷完以后**拔线再插**。只靠软件复位它会停在下载模式。

出厂固件的备份在 dragon 的 Mac 上：`~/m5-backup/atoms3r-cam-orig-8MB.bin`（整片 8 MB）。
恢复用 `esptool -p <口> write-flash 0 ~/m5-backup/atoms3r-cam-orig-8MB.bin`。

## 看它在做什么

USB 口被占了，串口看不到。有两个办法：

- **运行记录**：`ESP_LOG` 的输出另存一份，开机后第 10、20、40 秒写进 `diag` 分区（0x110000，16 KB）。
  进下载模式后读出来：

  ```sh
  esptool -p /dev/cu.usbmodem1401 --after no-reset read-flash 0x110000 0x4000 diag.bin
  tr -d '\000\377' < diag.bin
  ```

- **自检版**：不起 USB，串口留着。开机喇叭响 1 秒 1 kHz，之后每秒打一行摄像头的取帧和编码用时、一行麦克风峰值。

  ```sh
  QATOM_SELFTEST=1 idf.py -B build-selftest build
  idf.py -B build-selftest -p /dev/cu.usbmodem1401 flash
  ```

## 怎么拼起来的

- **USB**：声音用 `espressif/usb_device_uac` 的 `AS_PART` 模式：它管声音的类请求，也负责起 TinyUSB。
  摄像头直接用 TinyUSB 的 video 类。`usb_device_uvc` 组件只能独占一个设备，所以没用它。
  配置在 `main/tusb/tusb_config.h`，描述符在 `main/usb_descriptors.c`。接口 0–2 是声音，3–4 是摄像头。
  描述符要编进 TinyUSB 的库里（见 `main/CMakeLists.txt`），放在 main 里链接时会被漏掉。
- **画面**：GC0308 自己不出 JPEG。它出 YUV422，`esp_new_jpeg` 软件编码，一帧约 75 ms。
- **麦克风增益**：42 dB（ES8311 的最大）。30 dB 时在板子上一臂远说话太小，断句不开口（2026-10-26 量的，hardware.md）；36 dB 近处说话也过不了门限（2026-10-29）。
- **声音**：底座没有接 MCLK，ES8311 拿 BCLK 当时钟。I2S 是双声道 16 位，BCLK 是 32 倍采样率。
  左声道是麦克风，右声道是 ES8311 回送的放音，USB 那头只给左声道。
  功放的开关在 I/O 扩展芯片 PI4IOE5V6408（0x43）的 P0 上，寄存器照 M5 的库写。

引脚、I2C 地址、出处在源文件开头。

## 验过的

- 2026‑10‑23 在 Mac 上：系统认出 qatom camera 和 qatom audio；Photo Booth 有画面；
  声音设置里麦克风有音量，喇叭响；运行记录里 Mac 一连上就开始推流，每秒约 12 帧，没有失败。
- 还没在 UNO Q 上插过：要等板子的 USB 口换成主机模式。
