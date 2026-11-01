# 板子 UNO Q：动它之前要知道的

会话读到这个目录里的文件时才加载这一页。部件、坑和每次上板的记录在 hardware.md，装法在 README.md。

## 现在的样子

- 板子开机默认进擎（10-21）。USB 是主机模式（10-26），**没有 USB 串口**，开发者模式的 shell 也进不去。
- 装新版、看日志、重启都走 Wi‑Fi：
  - 日志：`QING_CODE=1234 scripts/board-log.sh [now|all|prev|state] [词]`，只读。`prev` 是上次开机的，`state` 是远程处理器、驱动、声卡、网卡的快照。
  - 在线升级：`scripts/ota-pack.sh` 出包，Mac 上 `python3 -m http.server` 递出去，控制台 `/api/ota` 再 `/api/reboot`。
- 内核是 `qualcomm-linux/kernel` 的 `qcom-7.2`。
- 声音：载板的 Line out 能放，耳麦口录不到（先放着）。录音和摄像头用 M5 Atom，声卡按名字写 `qatom,0`。
- 不可逆的确认：`[console] keys = true`，控制台网页的 A/B/C 算实体键。
- 出厂系统里放文件用 /home/arduino/qing。`/etc/sudoers.d/qing` 让 arduino 免密码跑 install.sh 和 reboot（dragon 同意的）。

## 规矩

- **动启动项之前，先看板子现在从哪个槽开机**（`/proc/cmdline` 的 `qing.slot`）和两个槽各是什么时候写的。
  从出厂系统回擎只用 `install.sh --back`。只有确认要装的文件比槽里的新，才用 `--default`。
  为什么：10-23 用 `--default` 把旧文件装进 a 槽，盖过了在线升级到 b 槽的新版本。
- **要跨重启用的文件放持久的目录**（/home/arduino/qing），不放 /tmp。
- **开机早期要固件的部件可能要不到一次**：固件在状态盘上，状态盘挂得晚。新接一个要固件的部件，先在 trial.log 里查 `Direct firmware load ... failed`。
- **往 `/dev/console` 写一律不阻塞**（qinit 的 `write_console`）。修一类卡住的问题，把同一类写法全找一遍（`println!`、`Stdio::inherit`），不只修报出来的那一处。
- **验新版本，要有一次只插电源、不接电脑开机。** 为什么：没电脑连着时写 USB 串口会卡死，之前一直接着 Mac 没发现。
- 换板子的镜像或刷 MCU 固件，先问 dragon。

## 还没在板子上验的

- 恢复出厂（QEMU 里验过）。
- 掉线重连只自然发生过一次，还要拔一次真路由器看。
- 屏的回家和调暗（PR longzhi/qing#12，验完再合并）：背光 `0-0045` 和按住 3 秒进设置验过。
  还要验：60 秒回家、回家后 `/api/screen` 失败和控制台连不上的原因、白天调暗（亮度应是 179）、暗着第一下只点亮。
