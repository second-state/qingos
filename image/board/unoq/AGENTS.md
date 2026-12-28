# 板子 UNO Q：动它之前要知道的

会话读到这个目录里的文件时才加载这一页。部件、坑和每次上板的记录在 hardware.md，装法在 README.md。

## 现在的样子

- 板子开机默认进 QingOS（10-21）。USB 是主机模式（10-26），没有 USB 串口。
- 调试串口接在 JCTL 上（11-02）：1.8 V 转接头，Mac 上是 `/dev/cu.usbmodem*`，115200。QingOS 的终端在上面，开发者模式下 `/sh` 进 shell。
  接法见 hardware.md「2026-11-02 调试串口」。Mac 上的 VibeBuddy 会抢这个口，用之前先退出它。
- 装新版、看日志、重启也能走 Wi‑Fi：
  - 日志：`QING_CODE=123456 scripts/board-log.sh [now|all|prev|days|YYYY-MM-DD|state] [词]`，只读。`prev` 是上次开机的，`days` 列出按天存的日志，`state` 是远程处理器、驱动、声卡、网卡的快照。
  - 在线升级：`scripts/ota-pack.sh` 出包，Mac 上 `python3 -m http.server` 递出去，控制台 `/api/ota` 再 `/api/reboot`。
    包要带 `VERSION`；`desk` 没写 `[update] version`，只在开发者模式下装得上（ADR 0080 第 5 条）。
- 内核是主线 7.3 加 `patches/`（11-28 从 `qcom-7.2` 换的，ADR 0059）。**还没上板**：上板顺序和退回在 README.md「换到主线以后上板验」。板子上现在跑的还是 `qcom-7.2` 出的镜像。
- 声音：载板的 Line out 能放，耳麦口录不到（先放着）。录音和摄像头用 M5 Atom，声卡按名字写 `qatom,0`。
- 不可逆的确认：`[console] keys = true`，控制台网页的 A/B/C 算实体键。
- 出厂系统里放文件用 /home/arduino/qing。`/etc/sudoers.d/qing` 让 arduino 免密码跑 install.sh 和 reboot（dragon 同意的）。

## 规矩

- **动启动项之前，先看板子现在从哪个槽开机**（`/proc/cmdline` 的 `qing.slot`）和两个槽各是什么时候写的。
  从出厂系统回 QingOS 只用 `install.sh --back`。只有确认要装的文件比槽里的新，才用 `--default`。
  为什么：10-23 用 `--default` 把旧文件装进 a 槽，盖过了在线升级到 b 槽的新版本。
- **要跨重启用的文件放持久的目录**（/home/arduino/qing），不放 /tmp。
- **开机早期要固件的部件可能要不到一次**：固件在状态盘上，状态盘挂得晚。新接一个要固件的部件，先在 trial.log 里查 `Direct firmware load ... failed`。
- **往 `/dev/console` 写一律不阻塞**（qinit 的 `write_console`）。修一类卡住的问题，把同一类写法全找一遍（`println!`、`Stdio::inherit`），不只修报出来的那一处。
- **验新版本，要有一次只插电源、不接电脑开机。** 为什么：没电脑连着时写 USB 串口会卡死，之前一直接着 Mac 没发现。
- 换板子的镜像或刷 MCU 固件，先问 dragon。

## 还没在板子上验的

- 恢复出厂（QEMU 里验过）。
- 掉线重连只自然发生过一次，还要拔一次真路由器看。
- 屏的调暗（PR longzhi/qingos#12）：回家、白天调暗（38）、暗着点亮 11-02 验过。
  还要验：夜里 5%（13）看着行不行、会不会闪；暗着点按钮那一下不执行。
- POWER 键（USB‑C 口旁边的白按钮）：屏读 `pm8941_pwrkey` 的 KEY_POWER，按一下问关不关。
  11-03 验过：认到 event0，按下去问，取消、十秒收起、点关机都对。
  **关机断不了电**：屏黑以后约 30 秒又开机。看门狗在跑，说明电没断，CPU 停住后被看门狗重启。
  agatti.dtsi 没有 `qcom,pshold` 节点，msm-poweroff 不挂，断电只靠 PSCI SYSTEM_OFF，看起来没起作用。
  下一步：插上串口录关机那一刻内核说了什么（有没有 `reboot: Power down`）。再看 PS_HOLD 的地址能不能加进 qing-board.dtsi。
  按 POWER 能不能从关机开机还没验，因为一直没真关掉。别按住不放：PMIC 按久了会强制断电。
