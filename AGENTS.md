# 擎 Qing — 给接手会话的交接

擎是基于 Linux 内核的 agentic 操作系统：内核之上是自己的 Rust 用户态，不用通用发行版，不跑别的 Linux 程序。人和 agent 是同一台设备上的共同使用者；
推理在远端，权限、确认、账本在本机。板子是 Arduino UNO Q。机型有两个：桌屏 `desk`（外接 8 寸触摸屏）和小黄鸭 `vibeduck`。也面向可穿戴、嵌入式和手机。
设备的人是 dragon，用中文沟通。方案文档在 docs/（ARCHITECTURE、APP、MODEL、FACE），先读 docs/ARCHITECTURE.md。
这一页只写现在的状态和规矩。按日期的交接记录在 docs/HISTORY.md：要查一件事什么时候做的、为什么，去那里找。
做错过的事和由此来的规矩在 LESSONS.md，开工前读一遍。
交接：改这一页的状态，不往下追加；当天做了什么，加一段到 docs/HISTORY.md 末尾。

## 语言规范

这个项目的文档、提交信息、对话都按 ASD-STE100（简化技术英语）的规则写，落到中文是：

- 一句话只说一件事。一句话不超过 25 个字。
- 用主动语态。说清楚谁做什么。
- 一个概念只用一个名字。名字在 `CONTEXT.md`（统一语言）里。那里"不用"列出的词不要用。
- 不用比喻。不用"闸""地基""只跟不领"这类词。
- 先给定义，再用这个词。
- 和 dragon 说话也这样。

## 铁规矩

- **镜像的规则**：新功能先在开发机上写，在 QEMU 里验证。验证通过之后，再让镜像能跑它。镜像的工作只有一种：让镜像跟上已验证的功能。
  不为镜像本身加功能。不因为镜像没准备好而推迟功能。

- **任何 key、链接不进仓库、不进日志**：模型 key 只在 `QING_MODEL_KEY` 或 `/var/qing/model.key`；Bark 推送地址、
  Google 日历私密链接只在环境变量 / `.env`（已 gitignore）/ 控制台设置里。提交前 `git diff` 看一眼。
- **"app" 这个名字保留**，文档和代码里都用小写 app。"能力"指 app 提供的一个动作，不指 app 本身。
- **运行时不认任何 app 的词**（灯、外卖、航班……只能出现在 apps/ 里）：`python3 scripts/boundary-lint.py` 必须干净。
- 提交信息用中文，说"为什么"；每个 commit 末尾带 `Co-Authored-By` 和 `Claude-Session` 两行（新会话换成自己的）。
- 做之前不问，做完说结果；只有不可逆、两边都说得通的决定才停下来问。

## 每次改完要过的

```sh
cargo test --workspace && cargo clippy --workspace && python3 scripts/boundary-lint.py && python3 scripts/language-lint.py
./demo-day.sh                 # 七场景彩排，假模型假外网，约两分钟；Mac 上也能跑
```
CI：`.github/workflows/boot.yml`（lint、test、demo-day、QEMU 镜像开机验收、macOS cargo check）和 `unoq.yml`（板子的 arm64 镜像）。
**CI 从 2026-10-05 起停着**：GitHub Actions 的额度用完，dragon 10-13 说不调预算。所以验收都在本机做：
`ARCH=arm64 image/docker/build.sh` 出板子镜像（设备上的程序用 musl 静态链接，运行时用 mimalloc，ADR 0015），`ARCH=arm64 image/smoke.sh` 开机验收（Mac 上 HVF，两分钟），`image/wifi-test.sh`、`image/wifi-reconnect-test.sh`、`image/watchdog-test.sh`、`image/hang-test.sh`、`image/powercut-test.sh`（x86）、`image/boot-fallback-test.sh`（升级退回，真的 systemd-boot）、`apps/family/tour.sh`。
推上去的红叉不用看。CI 日志下载经常不通，失败时要紧的几行会放进 check-run 的 annotations（`gh api repos/longzhi/qing/check-runs/<job>/annotations`），
mac 任务的完整日志推到 `ci-logs` 分支。


## 现在到哪了（2026-11-01）

**桌屏**（UNO Q + Media Carrier + 微雪 8-DSI-TOUCH-A，800×1280 竖屏）：10-21 起板子开机默认进擎，10-26 起 USB 是主机模式。
- 没有 USB 串口。装新版、看日志、重启都走 Wi‑Fi：`QING_CODE=1234 scripts/board-log.sh [now|all|prev|state] [词]`；
  在线升级是 `scripts/ota-pack.sh` 出包，Mac 上 `python3 -m http.server` 递出去，控制台 `/api/ota` 再 `/api/reboot`。
- 内核是 `qualcomm-linux/kernel` 的 `qcom-7.2`。屏、Wi‑Fi（自己写的 `qnet::wifi`、`qnet::modem`）、板载放音、硬件看门狗、在线升级和退回都上板验过。
- 声音：载板的 Line out 能放；耳麦口录不到（hardware.md「2026-10-21 麦克风」，先放着）。录音和摄像头用 M5 Atom（固件 `firmware/qatom`），
  声卡按名字写 `qatom,0`，因为卡号每次开机会换。
- 不可逆的确认：板子上开着 `[console] keys = true`，控制台网页的 A/B/C 算实体键。实体键的进度见 hardware.md「接实体键」。
- 屏：家占整屏时按住 3 秒进设置；不在家时 60 秒没人碰回家（打字 3 分钟）；白天 5 分钟没人碰调到七成，夜里三成，写背光（`qscreen/src/backlight.rs`）。
  板子上验了背光和按住 3 秒。还要验：回家、回家后截图失败、白天调暗（亮度应是 179）、暗着第一下只点亮。PR longzhi/qing#12 验完再合并。
- 板子的一切（部件、坑、每次上板的记录）在 image/board/unoq/hardware.md。出厂系统里放文件用 /home/arduino/qing，
  `/etc/sudoers.d/qing` 让 arduino 免密码跑 install.sh 和 reboot（dragon 同意的）。

**家庭时光屏**（产品 `family-display`，dragon 定的第一个产品，照设计图像素级做）：屏这头在 `apps/family`。
服务端和 iOS 子女端在平级的 `../family-moments` 仓库，`apps/family/with-server.sh` 去那边起服务端。
`PRODUCT=family-display image/docker/build.sh` 出它的镜像，`apps/family/tour.sh` 是 QEMU 巡礼。设计稿的数在 docs/research/family-pixel-2026-10-21.md。

**小黄鸭**（机型 `vibeduck`，照 XGO-Duck 的硬件，硬件还没到）：方案在 ADR 0021，到货那天照 `image/machine/vibeduck/README.md` 做。
- 策略在鸭子 app（`apps/duck`）里跑，前向计算自己写。仿真在 `sim/vibeduck/`：`e2e.sh`（九项）、`protect.sh`；镜像在 QEMU 里对着仿真跑 `image/duck-test.sh`。
- XGO-Duck 没有麦克风和喇叭，声卡先用 M5 Atom（`qatom,0`）。到货先量 USB‑C 当主机时给不给 Atom 供电。

**语音**：识别和合成走云上 OpenAI 兼容的后端，模型服务的 `listen`、`speak` 两个角色（docs/MODEL.md）。
`cargo test -p qcore --test voice_real -- --ignored` 真走一个来回，地址、key、型号在 `.env`。11-01 测的：识别 2 秒左右，合成第一块 2.3 秒。

**系统 agent**：ADR 0013 的精简框架（`qcore/src/mind/` 的 ops、turn、hooks），提示词在仓库根的 `agent/`。
继续找真模型的毛病：`./talk.sh anthropic`（打字就是说话，`/a /b /c` 三个键，`/ledger` 账本）。
`qing --model openai:<型号>@<地址>` 换任何 OpenAI 兼容的后端。在 worktree 里跑先 `ln -s <主仓库>/.env .env`。

## 定了的事（改之前先读对应的 ADR）

- app 只有 wasm app（wasmtime）。开发机编成 `.cwasm`，设备上不带编译器。`.cwasm` 跟 `qmcp::wasm::config()` 绑着，改了它要重跑 `scripts/build-apps.sh`。
  设备上不跑别的 Linux 程序。进程 app 只在开发者模式下起（ADR 0010）。写 app 看 docs/APP.md。
- app 不自己画界面：版面、页、设计稿都是系统画（ADR 0008、0009、0014）。主题是一张名字表，默认照 iOS 对齐；自己的规矩和 Apple 冲突时照 Apple（ADR 0017）。
- 板子、机型、产品分开（ADR 0020）：`image/machine/<机型>/qing.toml`、`image/product/<产品>/qing.toml`。镜像带哪几个 app 由 `[image] apps` 选。
- 模型服务归操作系统（ADR 0011）。识别、合成上云，没有唤醒词（ADR 0004、0007）。所在地是设备设置（ADR 0016）。
- 设备上的程序用 musl 静态链接，运行时用 mimalloc（ADR 0015）。
- 开发者模式：状态盘上有 `/var/qing/dev-mode` 就开，控制台口令是 `dev_code`（1234），QEMU 里 `QING_DEV=1`（ADR 0010）。
- 升级包要签名：设备只认 /etc/qing-ota 里的公钥。私钥在 dragon 的 Mac 上 `~/.config/qing/ota-signing.key`，不进仓库。
- dragon 说先不做：页上的按钮进账本、每天打扰的总次数、RTC 记差、换字体、画屏再提速。
- 等 dragon 再定：独立安装（不靠出厂 Debian，要一起定分区）、守门人拆成单独进程（ADR 0012，等外来 agent）。

## 还没验过的、以后做的

- 板子上还没验：恢复出厂（QEMU 里验过）。掉线重连在板子上只自然发生过一次，还要拔一次真路由器看。
- 设备离开家之前：日志持久化、key 的保护、状态盘加密。
- 等触发再做：外来 agent、多设备、多用户、换系统 agent、Slint、judge 角色。

## 目录速览

crates/qtypes（能力声明、卡、结果：纯数据，运行时和 app 共用）· qcore（总线、大脑 mind、守门 guard、账本 store、意图、记忆、模型服务）·
qmcp（装 app：wasm 模块装进运行时 wasm.rs；外来的进程 app 走 MCP stdio；音频进程）· qapp（写 app 用的框架，编成 wasm）·
qdevice（bin `qing`）· qconsole（局域网控制台）· qscreen（小屏：qui 画到 DRM，evdev 触摸）· qui（画屏的库：纯 Rust，凹凸的样子）· qnet · qbridge（串口 MCU）·
apps/（agenda、list、family、duck 四个真 app；qcaps 七个样板共用一个模块）· sim/vibeduck（小黄鸭的 MuJoCo 仿真，开发机上的 Python）· image/（镜像、QEMU、验收脚本、假外网 fakeweb.py）· demo-day.{txt,sh}（七场景）

## Agent skills

### Issue tracker

issue 放在 GitHub（longzhi/qing），用 `gh` 读写。见 `docs/agents/issue-tracker.md`。

### Triage labels

用默认的五个标签：needs-triage、needs-info、ready-for-agent、ready-for-human、wontfix。见 `docs/agents/triage-labels.md`。

### Domain docs

单上下文：仓库根目录一个 `CONTEXT.md`，决策记录放 `docs/adr/`。见 `docs/agents/domain.md`。
