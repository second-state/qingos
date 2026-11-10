# qeye · 门口的眼睛

ESP32-CAM（AI-Thinker）上的一个小程序：**只报“门口有人”，不传画面**。前后两帧灰度图一比，动得够多就
通过局域网 `POST /api/event` 告诉 QingOS，QingOS 念出来（方案里 12:00 那个场景）。画面不出门，不上云。

填 `qeye.ino` 里的四个常量（Wi‑Fi、QingOS 的地址、控制台口令），Arduino IDE 选 AI Thinker ESP32-CAM 烧。

报事的接口就是控制台的接口，任何能发 HTTP 的东西都能照着来——门铃、温度计、另一块板子：

```sh
curl -X POST http://<QingOS 的地址>/api/event -H 'X-Qing-Code: 1234' \
     -H 'Content-Type: application/json' -d '{"source":"门口摄像头","text":"门口有人"}'
```

没有板子也能看效果：开发机上 `/notice 门口有人`，或者 QEMU 里对着控制台 curl 一下。

之后：把它注册成一个能力（`camera.look` 给一张图让远端看看是谁），和“有人”事件分开——看画面是远端的事，要经守门人问过你。
