# 擎 Qing

给设备用的 agent harness。装在自己的硬件上时是一个完整的操作系统：Linux 内核之上只有我们自己的用户态，没有发行版，没有桌面，没有 shell。人和 agent 是这台设备的两个使用者。模型在远端。权限、确认、记录在本机。统一语言在 [CONTEXT.md](CONTEXT.md)。

系统叫擎（Qing）；代码里一律小写 `qing`。

## 现在是什么样（M2，等板子）

一个能开机、能听会说、有脸有手机页、会自己升级的镜像：自己配的内核（3.2 MB）+ `qing-init`（PID 1）+ `qing`（运行时）+ 感官进程 + 七个 app 进程（initramfs 14 MB，语音模型和字体在一块只读数据盘上，账本在一块可写的状态盘上）。QEMU 里不开 KVM 也是一秒多亮灯：串口是终端，第二个串口接（模拟的）MCU，virtio-gpu 是小屏，宿主机 8080 是手机上的控制台。

```sh
image/build.sh     # 静态编译、打 initramfs、编内核、做状态盘和启动分区替身
image/run.sh       # 在 QEMU 里开机，串口接到你的终端；浏览器开 http://127.0.0.1:8080/
image/smoke.sh     # 开机验收：网络、MCU、控制台、真能力、假 Claude、小屏、升级、四件事、重启后账本还在
image/voice-test.sh  # 语音验收：录音当麦克风，听、想、问、说
./demo-day.sh      # 七场景彩排（开发机模式，不开虚拟机；Mac 上也能跑）
QING_MODEL_KEY=… ./talk.sh [openai:gpt-4o-mini|anthropic]   # 跟真模型过一天：真天气、真日历、真推送，账本在 image/out/talk.db
ARCH=arm64 image/build.sh   # 板子的镜像，见 image/board/unoq/README.md
```

内核是 Linux 6.18 源码按 `image/kernel.config` 编的：`allnoconfig` 之上只开串口、initramfs、cgroup、命名空间、virtio 这几十样，没有模块，没有图形。第一次要从 GitHub 浅克隆源码（约 300 MB）、编三四分钟，之后增量。

开机后整台机器上就这几个进程（`/ps`）：

```
  pid    uid       rss  cgroup         net  cmd
    1      0     1056K  -              有网   /init
   79      0     3928K  -              有网   /bin/qing --config /etc/qing.toml
   82   1001     1504K  /qing/light    无网   /bin/qing-cap light
   88   1002     1568K  /qing/timer    无网   /bin/qing-cap timer
   92   1003     1548K  /qing/flight   有网   /bin/qing-cap flight
   97   1004     1584K  /qing/order    有网   /bin/qing-cap order
```

每个能力一个进程，由运行时起：独立 Linux 用户、cgroup 限内存、不声明要网络的进程根本看不到网卡。运行时和 app 进程之间走 MCP。`/quit` 就是关机——运行时退出，init 断电。

网络也是自己的：`qing-net` 用几个 ioctl 配网卡，DHCP 客户端和 DNS 解析各一百来行，纯 Rust，镜像里没有 /etc/resolv.conf 也没有 C 的网络库；根证书编在程序里，没有 /etc/ssl。开机联网一秒内：

```
联网：eth0 10.0.2.15/24 网关 10.0.2.2 DNS 10.0.2.3
```

`/net` 看网络，`/resolve <名字>`、`/fetch <网址>` 走设备自己的网络栈。联上网之后它在局域网里叫 `qing.local`（自己应答 mDNS，百来行），手机浏览器直接开 `http://qing.local/`。

### 语音

感官是一个独立进程 `qing-sense`（uid 1010，没有网络，cgroup 限内存）。它做唤醒词（「你好小擎」）和断句，用 [sherpa-onnx](https://github.com/k2-fsa/sherpa-onnx)，两个模型加起来几 MB。每句话的录音写成文件交给运行时。识别和合成由模型服务的 `listen` 和 `speak` 角色做（docs/adr/0004）。这两个角色还没有后端：现在录音只记日志，说话只出文字。声卡走 ALSA 的 ioctl，自己写的，没有 alsa-lib。它和运行时之间是一条 stdio 上的 JSON 行协议：`wake` / `recorded` / `sleep` / `said` 上来，`say` / `hush` 下去。

```sh
image/sherpa/build.sh    # 静态编 sherpa-onnx（第一次，十来分钟）
image/sherpa/models.sh   # 下模型到 image/out/models
image/voice-test.sh      # 用一段录音当麦克风，在 QEMU 里验：感官起来、听到名字、录下两句话
```

说话的时候感官只留唤醒词（没有回声消除），说「你好小擎」能打断。追问的窗口里不用再喊名字。守门人问「允许吗」的时候，嘴上说「好」不算，要按键。

### 它的一天：七个场景

方案里定的第一版范围是七个场景，`./demo-day.sh` 在开发机上一口气走完（假模型、假外网），CI 每次都跑：

| 时间 | 你说 / 发生了什么 | 验证的机制 |
|---|---|---|
| 07:00 | 「早上好」→ 「早上好。北京现在晴，二十三度；今天……」 | 唤醒、识别、远端简报（天气） |
| 07:05 | 「把客厅灯调暗一点」→ 灯闪一下，不说话 | 简单意图本地闭环，不联网 |
| 09:30 | 「查下周去东京的航班，选两个最便宜的」→ 「……最便宜的两班是……」 | 远端规划、工具调用、状态灯；第一次问权限 |
| 09:32 | 「看看我的航空里程」→ 「要用你的航空账户查里程，允许吗」→ 按 A | 权限请求、最小授权（只这一次） |
| 12:00 | 门口的摄像头报「门口有人」→ 念出来 | 外设接入：`POST /api/event`，局域网里任何小设备都能报 |
| 18:00 | 「订一份上次那家的外卖」→ 「上次是麻辣烫。点一份麻辣烫并付款，确认吗？」→ 按 A | 本机记忆、不可逆动作的实体键 |
| 22:00 | 「你今天都做了什么」「把那个航班提醒取消」 | 回溯、撤销 |

### 小屏：可选的脸

有屏的设备才有：`qing-device` 带 `screen` 特性编译（默认带，`--no-default-features` 去掉），配置里 `[screen] enabled = true`。直接在 DRM 上画——打开 `/dev/dri/card0`，要一块 dumb buffer，自己写像素；字用 WenQuanYi Micro Hei（Apache-2.0，放数据盘上）。没有窗口系统，没有 GUI 框架；触摸直接读 evdev（点、划、长按）。屏上是灯环八颗点、状态、它说的最后一句、问人的那句和三个键的说明、底下一行控制台地址和口令。和灯环、语音是同一条状态流。QEMU 里是 virtio-gpu，`echo "screendump x.ppm" | python3 image/monitor.py` 截图看；验收里也截一张查不是黑的。

### 人格

人格是系统 agent 的一个变体：一段提示词、一张能力白名单、一个名字。`qing.toml` 里 `[[agent]]` 装一个：有名字（账本里 `agent:旅行助手`）、自己的规矩、能用的能力清单。清单是守门人拦的，不是提示里说说——模型就算想调别的工具也过不去。叫它的名字就是找它：「让旅行助手查下周去东京的航班」→ 「旅行助手要联网查航班，允许吗」——权限按名字各记各的，给了它不等于给了别人；「让旅行助手点外卖」→ 「旅行助手不能点外卖并付款」。

### 升级：自己写进另一个槽

启动分区（systemd-boot 的 ESP）上两个槽 a、b。控制台「系统」里填一个网址（下面有 `SHA256SUMS`、`Image`、`initramfs.cpio.gz`），擎拿下来校验、写进不在用的那个槽，启动项带三次机会，默认改成它，重启试。新系统起来 20 秒没崩，`qing-init` 把计数去掉；崩三次 systemd-boot 自己退回。板子上的内核、initramfs 都在 ESP 上，所以升级就是几个文件。QEMU 里用一块 FAT 替身走通了这一套（起来、算成功、升级、改默认）。

### 状态盘：重启还在

账本、权限、设置、模型 key 住在一块 ext4 分区上（卷标 `qing-state`），`qing-init` 开机自己扫块设备读卷标挂到 `/var/qing`——没有 udev，没有 fstab。语音模型和字体的那块只读数据盘（`qing-data.squashfs`）也可以当文件放在它上面，init 自己 loop 挂，板子上一个分区就全装下了。QEMU 里是 `image/out/qing-state.img`（删掉就是恢复出厂）；板子上在出厂系统里 `mkfs.ext4 -L qing-state` 一个分区就行。没有状态盘就留在内存里，开机会说一声。加密还没做：没有安全元件的话 key 只能放在同一块板上，等上板之后再定怎么弄。

### 两个真能力

四件事里的能力是样板（假数据）。真的有两个，和样板一样各自一个进程、按档走守门人：

- **查天气** `weather.get`：Open-Meteo，不要 key。「上海明天天气怎么样」→ 第一次问一句「要联网查天气，允许吗」，按 B 以后就不问了 → 「上海现在晴，二十三度；今天大致晴，十六到二十六度；明天小雨，十二到二十度，可能下雨。」数字都念成汉字。
- **发消息** `message.send`：不可逆，所以嘴上说好不算，必须按确认键。发到手机上的推送：[Bark](https://github.com/Finb/Bark)（`https://api.day.app/<你的 key>`）或 [ntfy](https://ntfy.sh)（`https://ntfy.sh/<话题>`），别的 webhook 也行。地址在控制台「能力设置」里填（这一项是 message 能力自己声明的，控制台替它画），只存在设备的状态盘上，不进配置文件；开发机上给环境变量 `QING_MESSAGE_URL`。「给小明发消息说我晚点到」→ 「给小明发消息：我晚点到，确认吗？按确认键。」→ 按 A → 「发出去了。」账本上记着谁按的键。

`image/smoke.sh` 用 `image/fakeweb.py` 在宿主机上冒充这两个接口，所以不联外网也能验。能力自己的配置走 `[[capability]]` 里的 `env`，运行时不碰。

### 局域网控制台

设备自己起一个小网页（没有框架，HTTP 自己解析，页面编在程序里）。手机连上同一个局域网打开 `http://<设备地址>/`：看灯环和对话、对它说话、看账本、撤销权限、选模型填 key。第一次要输配对口令——开机随机四位数，印在串口上，问它「口令是多少」它也会念。key 写进设备上的文件，不回显；选过的模型记在记忆里，重启还在。QEMU 里宿主机开 `http://127.0.0.1:8080/` 就是。

网页上的 A/B/C 算不算实体键由 `[console] keys` 决定：板子上接好 MCU 之后关掉，不可逆的事就只认真键。

### 桥：灯环、按键在 MCU 那头

灯环动画、按键去抖、静音开关、距离传感器交给 MCU（UNO Q 上的 STM32），运行时只通过串口告诉它「现在是什么状态」。协议一行一条 ASCII（`RING needsyou`、`BTN A DOWN`、`DIST 42`），串口助手就能调；`crates/qing-bridge` 是运行时这头，`firmware/qing-mcu` 是 MCU 那头。

没有板子也能看整条链路：`qing-mcu-sim` 是同一份协议的模拟 MCU，`image/smoke.sh` 里两次确认都是它按的键（QEMU 的第二个串口接到 `image/out/mcu.sock`）。有人走近（距离小于 `near_cm`）会打个招呼，两小时内不说第二遍。

要装的东西：`qemu-system-x86`、`cpio`，编内核要 `flex bison bc libelf-dev libssl-dev`。赶时间可以 `QING_KERNEL=ubuntu image/build.sh` 借 Ubuntu 的通用内核（15 MB，几十秒），或者 `QING_KERNEL=<bzImage>` 指一个现成的。

## 在开发机上跑（不开虚拟机）

同一个运行时程序，直接在终端里跑，能力放在同一个进程里：

```sh
cargo run --bin qing -- --script demo.txt --db :memory:   # 按脚本演示
cargo run --bin qing                                        # 自己对它说话
cargo build -p agenda && ln -sfn ../../../target/debug/agenda apps/agenda/bin/agenda
QING_CALENDAR_URL=https://… cargo run --bin qing -- --app apps/agenda   # 多装一个 app（日程）跑；怎么写 app 看 docs/APP.md
cargo run --bin qing -- app check apps/agenda               # 检查一个 app 的清单和声明
cargo run --bin qing -- app new shopping                    # 从零起一个 app
cargo test                                                  # 单元测试 + 四件事 + 跨进程 MCP
```

打字就是对它说话；`/a` `/b` `/c` 是三个实体键；`/ledger` 看账本；`/ps` 看进程；`/quit` 退出。

四件事：

```
你> 把灯调到 30%
  ▸ 账本 #1  灯 → 30%
  ✦✦✦✦✦✦✦✦  闪                      ← 本地可逆：直接做，不说话

你> 明天去北京的航班
  ◆ 要联网查航班，允许吗？按确认键是这一次，常设键是以后都行，取消键是不行。
你> /b
  ◆ 明天去北京最早一班C A 一三零二，八点零五分起飞，一共三班。   ← 远端可逆：做了说一句

你> 点一份咖啡外卖
  ◆ 点一份咖啡并付款，确认吗？按确认键。
你> 好
  ◆ 这个得按键才算。                  ← 不可逆：嘴上说好不算
你> /a
  ◆ 下单了，咖啡，大约 35 分钟到。

你> 撤销
  ◆ 「点了咖啡，35 分钟到」撤不了，已经发出去了。
你> 你刚才做了什么
  ◆ 刚才：灯 → 30%；查了明天去北京的航班，3 班；点了咖啡，35 分钟到（你按键确认的）。
```

模型默认是假的（几条规则，不联网）。换真模型：`export QING_MODEL_KEY=...`，`qing.toml` 里 `backend = "anthropic"`（Claude）或 `"openai"`（OpenAI、DeepSeek、Qwen、本地 Ollama 都走这一个接口）；设备上在控制台「模型」里选、填 key，key 只进状态盘。做镜像时 `QING_MODEL_KEY=... image/build.sh` 也行，key 进 `/etc/qing/model.key`，开机放进状态盘。真模型那条路在验收里用一个假的 Claude（`image/fakeweb.py` 里几十行，Messages API 的样子）走了一遍：控制台换后端填 key → 请求带着 key 打过去 → 要工具 → 给结果 → 说话。

## 怎么分的

```
crates/
  qing-init/     PID 1：挂文件系统、起运行时、崩了拉起来、关机（~150 行）
  qing-core/     运行时：总线、大脑、守门人、存储、表情、模型服务
  qing-net/      底座里的网络：网卡配置、DHCP、DNS，纯 Rust
  qing-mcp/      运行时和 app 进程之间的线：MCP、独立用户、cgroup、网络命名空间
  qing-sense/    感官进程：唤醒词、断句（sherpa-onnx），ALSA 用 ioctl 直接写。录音交给运行时
  qing-bridge/   桥：和 MCU 的串口协议；qing-mcu-sim 是模拟 MCU
  qing-console/  局域网控制台：自己的 HTTP、一个页面、JSON 接口、事件流
  qing-screen/   小屏（可选的脸）：DRM 上直接画、evdev 直接读；家、卡流、问话卡的键，形态和主题
  qing-device/   设备进程 qing：把上面这些串起来，终端界面（开发机上就是模拟器）
  qing-app/      写 app 的框架：填声明和 call，MCP 进程、事件、推卡它接（docs/APP.md）
apps/
  agenda/        第一个 app：日程（iCal 链接 → 今天明天的安排、简报、开会前提醒）
  list/          第二个 app：清单（本地、可撤、自己的数据在状态盘上）
  light/ timer/ flight/ order/ miles/ weather/ message/   七个参考 app，各自一个 app.toml，代码共用 qing-caps
  qing-caps/     七个参考 app 的代码（一个二进制，省镜像体积）
firmware/qing-mcu/     UNO Q 上 STM32 的固件：灯环、按键、静音开关、距离
firmware/qing-eye/     ESP32-CAM：门口有人就报一声，画面不出门
image/           build.sh / run.sh / smoke.sh / voice-test.sh、内核配置、设备配置、sherpa 构建
docs/ARCHITECTURE.md   设计说明；docs/FACE.md 界面系统（卡）；docs/APP.md 怎么开发一个 app；docs/MODEL.md 模型服务
```

## 下一步

- 更多真能力：真航班（要找个数据源）；ESP32-CAM 的草稿在 `firmware/qing-eye`，等板子。
- 真模型联调（有 key 就能跑，`backend = "anthropic"`）。
- **M3** 上板：Arduino UNO Q。镜像、内核、启动项、接线都写在 [image/board/unoq/README.md](image/board/unoq/README.md)，`ARCH=arm64 image/build.sh` 做，CI（`unoq` 工作流）也会做好一个包。不刷机，往出厂系统的 ESP 里加一条启动项。
- 之后：加密状态盘、Wi‑Fi（iwd）、板子上的屏（DP 走 USB‑C，要 msm drm）、功耗。
