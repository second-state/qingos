# QingOS 的版本

一个版本一段，新的在前。做法在 ADR 0089。

## v0.3.3（2026-12-28）

接着查掌机为什么加入不了手机热点，另外带上 Wi‑Fi 页的两样改进。给 VibePlay 1.0.37 的 beta 用，是试验版。从 `v0.3.2` 长出来，不含 main 上的蓝牙和新标记。

- **产品要改什么**：不用改。
- **改了**：
  - Wi‑Fi 页扫着的时候也能点「连接」（#354）。
  - 连过的 Wi‑Fi 再连不用输密码；没连上时能改密码（#355）。
  - 刚连上时要地址，单播和广播的回复轮着要。热点重发握手第 3 帧时，再答一次第 4 帧。
  - 开发者模式下，加入 Wi‑Fi 时录下无线帧的帧头，写进日志（`[wifi-tap]`）。
  - `POST /api/debug/wifi-join` 换成比七种加入请求。板子 rg34xxsp 的内核多一个开关（补丁 0165），默认不起作用。
- **Gloria**：`f76c9592`，和 `v0.3.0` 一样。
- **没修好的**：热点上已有别的设备时，掌机加入 iPhone 热点必定失败。这一版用来找原因。
- **验过的**：`qnet`、`qscreen`、`qconsole` 的测试，边界和日志的 lint。
- **没验的**：真机没上。补丁 0165 只核对过打得上，没编过。QEMU 里的脚本，发布前在 dragon 的 Mac 上跑。

## v0.3.2（2026-12-28）

查掌机为什么加入不了手机热点。给 VibePlay 1.0.36 的 beta 用，是试验版。从 `v0.3.1` 长出来，不含 main 上的蓝牙和新标记。

- **产品要改什么**：不用改。
- **改了**：
  - 没等到握手第 1 帧，两秒就重新关联，最多四遍。重发的握手帧不再当成口令错。
  - 刚连上 Wi‑Fi 时，每步 DHCP 最多等 16 秒，以前是 6 秒。
  - 板子 rg34xxsp 的内核：RTL8821CS 在 2.4 GHz 的 SIFS 从 16 微秒改成 10 微秒。
  - 开发者模式下多一个接口 `POST /api/debug/wifi-join`：反复加入一个存过的热点，比较八种做法。
- **Gloria**：`f76c9592`，和 `v0.3.0` 一样。
- **没修好的**：热点上已有别的设备时，掌机加入 iPhone 热点必定失败。这一版用来找原因。
- **验过的**：`qnet` 的测试，边界和日志的 lint。
- **没验的**：真机没上。QEMU 里的 Wi‑Fi 脚本，发布前在 dragon 的 Mac 上跑。

## v0.3.1（2026-12-28）

查休眠为什么会重启，扫 Wi‑Fi 等久一点。给 VibePlay 1.0.35 的 beta 用。

- **产品要改什么**：不用改。
- **改了**：
  - 屏上扫 Wi‑Fi 最多等 25 秒，以前是 10 秒。扫完马上回。连不上手机热点时，屏上的话说得更清楚。
  - H700 的板子开机时，日志说上次休眠停在哪一步。
  - 有电池的设备每 10 分钟记一行 `[power]`：电量、电压、屏、盖子、Wi‑Fi、负载。
- **Gloria**：`f76c9592`，和 `v0.3.0` 一样。
- **验过的**：测试、clippy（只跑了改到的包）、边界和日志的 lint、七场景彩排、CI。
  QEMU（arm64）里：掌机的九个 `image/*-test.sh`（和 `v0.3.0` 同样九个）、VibePlay 的 `git-app-test.sh`、五个 Wi‑Fi 脚本（`wifi`、`wifi-scan`、`wifi-reconnect`、`open-wifi`、`setup-ap`）。
  `[power]` 那一行在 QEMU 里看过；没有电池时不记。
- **没验的**：真机一块都没上。H700 上能不能读出休眠的记录、真 Wi‑Fi 芯片 25 秒够不够扫到 5 GHz 的手机热点，都要在真机上看。两句新的 Wi‑Fi 提示没有在屏上触发过。

## v0.3.0（2026-12-27）

没人用时省电（ADR 0091），给 VibePlay 1.0.34 的 beta 用。

- **产品要改什么**：不用改也能升。想要省电，机型里加三个配置，默认都关：
  - `[screen] off_secs`：没人碰够久就息屏、停下整屏 app。
  - `[screen] lid_wifi_off`：合盖断 Wi‑Fi，打开再连。
  - `[audio] idle_close_secs`：静音够久关播放端。
- **所有产品都会变的**：停着的整屏 app，线程从一秒醒 60 次降到 1 次。没有开关。
- **Gloria**：`f76c9592`。
- **验过的**：测试、clippy、边界和日志的 lint、七场景彩排。CI 的 `mac` 和 `boot`（x86 的 QEMU 开机）。
  QEMU（arm64）里：`game`、`market`、`nearby`、`front`、`call`、`listen`、`frame`、`console-switch`、`dev-unlock` 九个 `image/*-test.sh`，VibePlay 的 `git-app-test.sh`。
  省电的三样在 `handheld` 上另外看过：息屏后第一下按键只点亮；充电时不息屏；静音关播放端，有声音再开；合盖 10 秒断 Wi‑Fi（模拟网卡），打开后重新连上热点。
  VibePlay 的发布脚本只出不传跑过，构建记录里没有 `-dirty`。
- **没验的**：真机一块都没上。真 Wi‑Fi 开盖后拿不拿得到地址、喇叭关开时有没有爆音、省了多少电，都要在真机上看。
  登录页（`weblogin-test.sh`）、没有密码的 Wi‑Fi、工作区、桌屏和别的机型，这一版没有重跑。用 Gloria 的产品先跑 `weblogin-test.sh` 再用这一版。

## v0.2.1（2026-12-24）

- **修了**：`v0.2.0` 的 `Cargo.lock` 里，`apps/` 的三个包还写着 0.1.0。编的时候锁文件会变，构建记录带 `-dirty`。
- **产品要改什么**：不用改。运行时代码和依赖跟 `v0.2.0` 一样。
- **验过的、没验的**：同 `v0.2.0`。另外验了锁文件编完不变，用它重出的 VibePlay 镜像在 QEMU 里过了 `git-app-test.sh`。

## v0.2.0（2026-12-24）

**不要用，用 v0.2.1。**

第一个固定的版本。

- **产品要改什么**：不用改。想在开机画面上写产品名，加 `[screen.boot]`（ADR 0088）。
- **和 VibePlay 1.0.32 用的那份比**：多了产品的开机、关机画面；`Cargo.lock` 又钉住了 qingos-sdk 的提交。
- **Gloria**：`e15cacbe`。
- **验过的**：测试 681 项（Mac 上 650，Linux 容器里 `qinit`、`qmotion` 31）、clippy、边界和日志的 lint、七场景彩排。
  QEMU（arm64）里：`game`、`market`、`nearby`、`front`、`call`、`listen`、`frame`、`console-switch`、`dev-unlock` 九个 `image/*-test.sh`；
  VibePlay 的开机、关机画面和 `git-app-test.sh`。
- **没验的**：真机一块都没上。登录页（`weblogin-test.sh`）、没有密码的 Wi‑Fi、工作区、桌屏和别的机型，这一版没有重跑。
  用 Gloria 的产品先跑 `weblogin-test.sh` 再用这一版。
