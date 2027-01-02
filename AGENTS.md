# QingOS — 给接手会话的交接

QingOS 是基于 Linux 内核的 agentic 操作系统：内核之上是自己的 Rust 用户态，不用通用发行版，不跑别的 Linux 程序。
人和 agent 是同一台设备上的共同使用者；推理在远端，权限、确认、日志在本机。
设备的人是 dragon，用中文沟通。先读 docs/ARCHITECTURE.md。决策在 docs/adr/，文件名就是结论，改之前读对应的那份。
开工前读 LESSONS.md。按日期的交接记录在 docs/HISTORY.md。交接时改这一页的状态，当天做的事加一段到 HISTORY.md 末尾。

## 语言规范

文档、提交信息、对话都按 ASD-STE100 的规则写：一句话只说一件事，不超过 25 个字；用主动语态；不用比喻。
一个概念只用一个名字，名字在 `CONTEXT.md`。那里「不用」列出的词不要用。先给定义，再用这个词。和 dragon 说话也这样。

## 铁规矩

- **镜像只跟着已验证的功能走**：新功能先在开发机上写、在 QEMU 里验，过了再让镜像能跑。不为镜像本身加功能，也不因为镜像没准备好推迟功能。
- **任何 key、链接不进仓库、不进日志**：模型 key 只在 `QING_MODEL_KEY` 或 `/var/qing/model.key`；推送地址、日历私密链接、语音网关地址只在环境变量、`.env`（已 gitignore）、控制台设置里。
  提交前 `git diff` 看一眼。升级包的签名私钥在 dragon 的 Mac 上（`~/.config/qing/ota-signing.key`）。
- **"app" 这个名字保留**，文档和代码里都用小写 app。"能力"指 app 提供的一个动作，不指 app 本身。
- **日志写英文**（ADR 0085）：内容（人说的话、能力的一句总结）照原样。人在界面上也看得到的错误用 `qcore::said::both` 写中英两句。`python3 scripts/log-lint.py` 必须干净。
  设备上的 crate 在根文件里写 `#[macro_use] extern crate qlog;`：它的 `eprintln!` 一条日志一次写完，别的进程的日志插不到中间。
- **运行时不认任何 app 的词**（灯、外卖、航班……只能出现在 apps/ 里）：`python3 scripts/boundary-lint.py` 必须干净。
- 提交信息用中文，说"为什么"；每个 commit 末尾带 `Co-Authored-By` 和 `Claude-Session` 两行（新会话换成自己的）。
- 做之前不问，做完说结果；只有不可逆、两边都说得通的决定才停下来问。

## 每次改完要过的

```sh
cargo test --workspace && cargo clippy --workspace && python3 scripts/boundary-lint.py && python3 scripts/log-lint.py && python3 scripts/language-lint.py
./demo-day.sh                 # 七场景彩排，假模型假外网，约两分钟；Mac 上也能跑
```
**CI 12-25 又跑了**：仓库公开以后 Actions 不算额度（10-05 到 12-25 停着）。`boot`（每次推送和 PR）和 `unoq`（只在 main 上）出镜像、在 QEMU 里开机，红了要看。动镜像时的验收脚本在 image/README.md。

## 现在到哪了（2026-12-13）

这里只写现状、入口和坑。做过的细节在 docs/HISTORY.md 和各份 ADR。

- **桌屏**（机型 `desk`：UNO Q + Media Carrier + 8 寸竖屏）：开机进 QingOS，日志和升级走 Wi‑Fi。板子的规矩在 image/board/unoq/AGENTS.md。
- **仓库怎么分**（ADR 0047）：qingos 放系统、板子和参考机型（`qemu`、`desk`、`headless`、`handheld`）。产品各有仓库，放自己的机型、产品配置、app、固件和到货步骤。
  清单在 docs/MACHINES.md。产品仓库调 qingos 的工具出镜像：`MACHINE=`、`PRODUCT=` 给目录，`[[image.app]]` 写 app 在哪，`[image.mcu]` 写固件在哪，`[image.agent]` 写产品自己的系统 agent 包（ADR 0013）。qingos 不认产品仓库。
  产品仓库只交 `.wasm`，运行时装的时候编本机码。三个仓库都放在同一层。
- **家庭时光屏**：在 longzhi/family-moments 的 `display/`（app、产品配置、设计图），机型是这里的 `desk`。`display/build.sh` 出镜像。
  qscreen 的测试用 `crates/qscreen/tests/designed-app/` 那份旧的副本。
- **小黄鸭**（机型 `vibeduck`，照 XGO-Duck，ADR 0021）：产品在私有仓库 second-state/vibeduck（ADR 0046、0047），现状写在它的 AGENTS.md。
  机型在 vibeduck 的 `machine/`。这里留着帧的格式（`crates/qbridge`）和手机端的接口（docs/PHONE.md）。
- **游戏机**（产品 VibePlay）：在私有仓库 second-state/vibeplay（ADR 0047），放在平级的 `../vibeplay`。产品的现状写在它的 AGENTS.md。
  - 系统这头在这里：整屏 app 和十字键（ADR 0030 到 0033）、640×480 的真彩画面（0036）、等连和 mDNS（0035）、后台收连接叫人（0042）、
    集市的设备端（0037 到 0041）、附近的掌机互相装（0043），人自己做的也能传（0087，12-20，只在 QEMU 里验过）。用参考机型 `handheld` 验：`image/game-test.sh` 这几个，清单在 image/README.md。
  - 没电前自动存 11-12 做了（低到 3%、合盖 3 分钟），QEMU 里用控制台报电量验，真电池等硬件。摇杆 11-20 做了（VibePlay 1.0.3）。
  - 系统界面有英文和中文，`handheld` 默认英文。桌屏的页（Long Mini 走得到的）12-10 补了英文；每台有屏的都能在设置 → 系统里换语言。
  - 板子 `rg34xxsp` 11-20 上了真机，走 Wi‑Fi 升级。产品 12-21 发到 1.0.32。
  - 蓝牙（12-13，ADR 0081）：底座和从网站装的掌机这头做了。蓝牙进程 `crates/qbt`，协议在 docs/BLUETOOTH.md，机型写 `[bluetooth]` 才有。
    QEMU 里 `image/bt-test.sh` 用假芯片验，没上板（步骤在 image/board/rg34xxsp/README.md）。网站那头没做。手柄、耳机以后做。
  - 说话做游戏（ADR 0063）：插上的麦克风、说话键 R2、内核的 USB 主机和 Landlock 做了（12-04，没上板）。云上编译（`qing.build`，只在开发者模式下）和掌机登录做了，QEMU 里对假服务验过（`image/build-test.sh`）。
    项目页和玩着改做了（产品配置写 `[projects]`，模板在产品 agent 包的 `new-project/`），QEMU 里验过（`image/project-test.sh`）。项目页只画在掌机那种家上。
    12-09 改成一页会话（ADR 0077）：项目列表和会话页两层，一个项目一个会话，按住 R2 说话。QEMU 里验过，没上板。
    真模型试跑（`image/make-real.sh`，VibePlay 的 agent 包加 Sonnet 5.5，宿主机上真编）：十句都改对、编过，一句 14 到 51 秒。
- **机器人**（中大型的两足、四足，不是小黄鸭）：方向在 docs/research/robot-2026-11-15.md。11-16 做了两步：
  身体接口（ADR 0049，`crates/qbody`）；运动进程（ADR 0050，`crates/qmotion`），机型写 `[motion]` 才有，qinit 起它。
  开发机上 `sim/robot/e2e.sh` 对着 MuJoCo 的 Go2 验，QEMU 里参考机型 `robot` 用 `image/robot-test.sh` 验。
  动作的权限（ADR 0051）：app 写 `body = true` 发命令，风险档照那份的表报；速度上限归系统，改它每次要人确认。参考 app 在 `sim/robot/app`。
  走路（ADR 0052）：策略在运动进程里算，产品交 ONNX 和 `[policy]`。参考的是 Helpforce 的 Go2 策略（`sim/robot/get.sh` 取）。
  产品叫 DrRobotics（名字还没定，商标要查），在私有仓库 longzhi/drrobotics：机型、机器人配置、机器人 app。
  下一步：dragon 先买开发板 Radxa ROCK 5 ITX（11-16 定，不买机器人）。到了加板子 `rock5itx`（主线内核加 `PREEMPT_RT`），量运动进程准不准时。
  以后要硬件：真电机、安全 MCU；真机器人还要估计身体的速度。
- **MUSE Pi Pro**（板子 `musepipro`，SpacemiT M1，riscv64，11-20 加的）：第一块 riscv64 的板子。主线 7.3 内核加厂商的引导链，从 SD 卡开机，不动 eMMC。
  `ARCH=riscv64 image/docker/build.sh` 出 SD 卡镜像。QEMU 的 riscv64 virt 里能开机，`ARCH=riscv64 image/smoke.sh` 过。还没上真板子。
  内核只用主线，不用厂商的 6.6（dragon 11-21 定）。主线上没有的 Wi‑Fi、HDMI、板载声卡我们自己补、往上游提，计划在 docs/research/musepipro-mainline-2026-11-21.md。
  补好以前：走网线、USB 声卡、没屏。参考机型是 `musepi`。引导链先用厂商的。
  dragon 手上的设备其实是码客龙 Long Mini（K1 加 3.5 寸触摸屏、三个键、双麦），机型是这里的 `longmini`，两个产品共用：
  orakimini（`~/workspace/orakimini`，把 Oraki 搬到 QingOS 上的概念验证，五个 app）、vibestudy（`~/workspace/vibestudy`，孩子的 AI 学习设备，原型；产品和实现都由 claude.ai 的会话「儿童AI对话学习硬件」在做）。
  wardmend-box（`~/workspace/wardmend-box`）也用它：探本网段（ADR 0064）；看附近的 Wi‑Fi、测网速（ADR 0078，12-10 QEMU 里验过，没上板）。
  远端是私有仓库 longzhi/orakimini、longzhi/vibestudy、longzhi/wardmend-box；现状在它们的 AGENTS.md。屏 480×320 和机身的键（算实体键）在 QEMU 里验过。下一步要在出厂系统里取设备树，定屏、键、声卡、Wi‑Fi 怎么补。libc 要打补丁（image/rv64-libc），app 的本机码要按有 V 扩展编。现状在 image/board/musepipro/README.md。
- **32 位 ARM**（架构 `armv7`，11-28 加的）：起因是 dragon 要在一台老 Kindle 上跑 QingOS。没有板子，只在 QEMU 的 virt 里跑：`ARCH=armv7 image/docker/build.sh`，`ARCH=armv7 image/smoke.sh` 过。
  app 解释着跑（wasmtime 的 Pulley），比本机码慢 15 到 38 倍。整个系统用 48 MB 左右。
  设备是 Kindle Paperwhite 第一代（EY21，i.MX50，256 MB，固件 5.3.3）。产品叫 VibePaper，在公开仓库 longzhi/vibepaper，放在平级的 `../vibepaper`。
  11-28 在真机上起来了：板子 `kindlepw1`（image/board/kindlepw1，README 里有做法和坑），主线内核 7.3 加电子纸驱动 mxc-epdc（主线没有，补丁取自 akemnade 的树），从出厂系统里经 kexec 起来，不写出厂的分区。
  电子纸、触摸、Wi‑Fi 芯片、eMMC、调试线都认到，QingOS 画出了页，微信读书 app 走到了扫码登录。小屏认电子纸：`[screen] panel = "epaper"`。
  在线升级也能用（两个槽在用户盘上，选槽的是出厂系统里的脚本，ota.rs 里叫 `Kexec`），真机上升级和退回都验过。
  出厂系统开机后自己跳进 QingOS（11-30，钩子在用户盘上，连着起不来就留在出厂系统）。上电直接进 QingOS 还没做。
  没验的：人看屏和手指点屏、Wi‑Fi 连网、电池和电源键。现状和下一步在 vibepaper 的 AGENTS.md。调研在 docs/research/kindle-2026-11-28.md。
- **桌面陪伴机器人**（产品 VibeMochi，中文名糯糯，12-05 起）：在私有仓库 longzhi/vibemochi，放在平级的 `../vibemochi`。产品的现状写在它的 AGENTS.md。
  板子 `cubiea7z`（Radxa Cubie A7Z，全志 A733）：主线 7.3 加 66 个补丁，引导链用厂商的，SD 卡镜像出得来。排针上的 I2S0 接收音和功放（产品 12-05 定不要语音芯片）。USBC2 当 USB 主机的补丁留着。**还没上板**，做法在 image/board/cubiea7z/README.md。
  在线升级补了三个洞（12-06，产品量产用 SD 卡，出厂后只能靠在线升级）：看门狗（`boot.scr` 起内核前就开）、次数存在分区外的两份（ADR 0060 第 7 条）、新装的槽要取到发布清单才记启动成功（ADR 0069，所有板子）。
  `boot.scr` 和卡的分区在线升级换不了，第一批出厂前要在板子上验过。`boot.cmd` 在 QEMU 里用 `image/board/cubiea7z/boot-test/run-tests.sh` 验。
  系统这头 12-05 加了两样：常开 app（ADR 0065，`[screen.always]`，`image/always-test.sh`）；感知进程（ADR 0066，`qsense`，配置写 `[sense]`，`image/sense-test.sh`）。
  感知进程能读摄像头了（12-07，ADR 0074）：J5 上的 IMX662 只出原始画面，不用 ISP。驱动是补丁 0067 到 0088，感知进程自己设管线、调曝光，隐私开关断开时等它回来。
  模组没到货，没上板；到货后照 image/board/cubiea7z/README.md「摄像头」的八步验。认脸的模型还没有，所以还不出 `face`。
  12-06 定感知统一在信号和规矩上（ADR 0070）：声音在音频进程算，身体在身体那头算。两个槽写进了 `boot.cmd`，没在板子上验。下一步：板子到了先接串口看内核日志。
- **语音**：识别、合成走云上，见 docs/MODEL.md。可以直连百炼新加坡区的实时接口（ADR 0024），key 在 `.env` 的 `QING_DASHSCOPE_KEY`。
  插话写好了，默认关。认命令词的芯片（Atom 上的 ESP‑SR）还没接。
  唤醒词回来了（12-06 定，ADR 0071 取代 0007）：在音频进程里本地认（tract 跑 sherpa-onnx 的模型），产品配置写 `[audio.wake]`。QEMU 里 `image/wake-test.sh` 验过，没上板。
  人叫它以后的那一声能换（ADR 0073）：产品配置 `[audio.listen_sound] app` 指定的 app 交一段声音，代替叮。app 订阅 `listen` 知道开始听、听完了。
- **系统 agent**（ADR 0013、0053）：11-22 重新设计，写在 ADR 0053：会话只有一份记录、回合能取消、记忆分类别、Skill、产品的差别写在 agent 包里。
  六步都做了。第 1 步：截断不执行、规矩不许交回模型、后端忙重试、回合不挡事件循环。第 2 步：会话记录（重启后接着说）、回合预算、压缩。第 3 步：上下文分段、agent 包的 `[context] from` 和 `[capabilities] system`、`[model] max_tokens`。
  第 4 步：记忆分类别（agent 包的 `[[topic]]`、`qing.recall`）。第 5 步：Skill（agent 包的 `skills/`、`qing.skill`）。
  第 6 步：工作区（ADR 0054），四个系统能力在隔离的进程里跑命令、读写文件。产品配置写了 `[workspace]` 才有，出镜像时带工具盘。
  arm64 和 riscv64 在 QEMU 里验过（`image/workspace-test.sh`），Long Mini 真板子上验过。板子 rg34xxsp 和 x86 的内核没加。
  orakimini 的产品配置写了 `[workspace]`（11-23），它的镜像在 QEMU 里验过。真模型（Haiku）在这份镜像里试过五句，QEMU 和 Long Mini 真板子上（11-27）都对。真模型下看回合用 `scripts/agent-check.sh anthropic`。
  真模型的毛病继续找：`./talk.sh anthropic`。
  12-08 加了两样（dragon 拿人来对照系统，缺的）：
  - 记忆的真删和整理（ADR 0075）：忘掉的留 30 天再删，所有产品都做。agent 包写 `[memory] tidy = true`，每天没人用时整理一次。
  - 内部信号（ADR 0076）：电量低了、很久没人用。配置 `[inner]`，app 和人格订阅 `inner`。
  都没在 QEMU 里验、没上板，整理没用真模型跑过，内部信号还没有 app 用。
  同一天做了又删了两样（dragon 定）：断网时在本机认话（代码在提交 66ff5e8）、经历（代码在提交 274ee76）。
  评测（12-08）：`eval/run.py`，34 条用例，每条跑 4 次，全对才算过。改回合的代码、改 `agent/prompts/`、换模型以前和以后各跑一次。做法在 eval/README.md。

**开源**（ADR 0090，12-25）：许可证是 Apache-2.0，内核的补丁跟内核走 GPL-2.0，清单在 `NOTICE`。仓库 12-25 迁到了 second-state/qingos，同一天公开，带着历史。
对外的入口是 `README.md`（英文）和 `README.zh-CN.md`，两份一起改。`CONTRIBUTING.md` 也是中英两份。官网在 second-state/qingos-site。

**没有密码的 Wi‑Fi**：12-16 起能连（ADR 0086）。人在屏上点了才连，不存，重启后不自动连。QEMU 里 `image/open-wifi-test.sh` 验过，没上板。

**登录页 Wi‑Fi**：联上网后检测（`qnet::portal`，12-10），是的话弹窗问去不去登录（第 20 条）。12-11 能在设备上登录了（ADR 0079 第 12 到 15 条）：
点「去登录」开登录页，屏上的键盘填表，外网通了页自己关。登录没成，「再试一次」会重连。人刚点了加入的，登录页自己打开（第 17 条）。配置写 `[browser]` 才有，现在 `desk`、`longmini` 写了。QEMU 里 `image/weblogin-test.sh` 验过，没上板。
- 浏览器进程 `qbrowser` 在 `crates/qbrowser`，自己一个 Cargo 工作区，不在 `cargo test --workspace` 里：进它的目录另跑 `cargo test`、`cargo clippy`。
  它没有网络，网页由运行时替它取（`qnet::web`、`qmcp::browser`、`qdevice` 的 `web.rs`）。arm64 上 7 MB。
- 它链接 Gloria（自己写的浏览器，公开仓库 second-state/gloria，12-25 公开，平级的 `../gloria`），跟主干，不钉提交（dragon 12-11 定）。
  出镜像时 `image/gloria-fetch.sh` 在本机取主干最新的，打出提交号；容器里不取它。发版时设 `GLORIA_REV=` 钉在验过的提交。开发机上 `cargo update -p gloria -p gloria-ref` 跟到最新。
  坑：Gloria 的宿主接口一变，这边出镜像时会编不过，改 `crates/qbrowser/src/lib.rs`。发版前跑 `image/weblogin-test.sh`。
- 网页能用多少内存有两层上限（ADR 0079 第 16 条，12-12）：进程的 cgroup（192 MB），和 `qbrowser` 设小的 Gloria 的各项上限。
  Gloria 加了新的上限时，在 `crates/qbrowser/src/lib.rs` 开头设小。`image/weblogin-test.sh heap`、`dom` 验要内存的页会被引擎停下，`img` 验图片放不下时页还在。
- Gloria 自己拿 40 个真实网页验过（12-16）：23 页正确，14 页有缺陷，3 页坏了，没有崩溃。坏的三页是存下的副本缺文件。真的登录页还一个都没登过。
- 网页的图片上限是 32 MB，解码时要两份：超过约 400 万像素的图（比如 2560×1600）不画。
- 没做的：屏上打中文、没触摸屏的设备、JIT。跨源的 iframe 和 WASM Gloria 后来做了，这边没专门验过。调研在 docs/research/browser-2026-12-10.md。

**系统 agent 读网页**（ADR 0092）：五步都做了，第 5 步没在 Long Mini 上量。产品配置写 `[web]` 才有 `qing.fetch` 和 `qing.search`，现在只有验收用的 `image/product/web` 写了。
`qmcp::fetch` 直接取，`qmcp::reader` 抽正文，跑在隔离的进程里（`qing read-page`）。取网页用 `qnet::web::Web::public()`，只连公网，登录页还用 `Web::new`。
守门人从全文记录算出会话读过网页没有、见过哪些网址（`qcore::web`）。`image/fetch-test.sh` 在 QEMU 里验过（x86_64），没上板，没用真模型。
内核要有 Landlock 和 seccomp。板子里只有 `kindlepw1` 没开。
搜索（`qcore::search`）问 `search` 角色的后端，没绑就没有。只有百炼的后端（`dashscope`），真后端试过一次，通了。再试：
`QING_DASHSCOPE_KEY=… cargo test -p qcore --test search_real -- --ignored --nocapture`。
要跑脚本的网页：配置写 `render = true` 和 `[browser]`，正文太少时另起一个浏览器进程跑脚本（`qmcp::browser::read`，`qbrowser --read`），用 Gloria 的 `Page::shown_html` 拿内容。
日志里有每次用了多久、多少内存（`[web] ran the scripts of a page`）。评测（`eval/`）的上网用例还没加。

**命令行程序**（ADR 0072，12-06）：工具盘、开发盘、kindlepw1 的第一段引导都是 Toybox 0.8.15 加 mksh R59c，不用 busybox（许可证）。
`image/get-tools.sh` 用 musl 静态编，四个架构都行。出货时附 mksh 的版权声明（镜像里的 `/tools/share/licenses/mksh`）和 strace 的源码地址。toysh 不能当 sh：没有 `read`，不认 `set -e`。

**在线升级**：机制写在 ADR 0060（两个槽、签名的发布清单、三次起不来退回、三种引导）。动升级以前读它，不用重读代码。
系统包要带签过名的 `VERSION`，不在开发者模式下只装比镜像的 `[update] version` 新的；镜像没写版本的（`desk` 等）只在开发者模式下装（ADR 0080 第 5 条）。
代码注释里的「ADR 0053 第 N 条」指的不是这个仓库的 0053。

**QingOS 的版本**（ADR 0089，12-23）：给产品固定用的标签 `vX.Y.Z`，清单和验过什么在 docs/RELEASES.md。有产品要发布才打标签。
`v0.3.2` 到 `v0.3.9` 打在 VibePlay 的分支上，01-02 合回了 main。下一版从 main 打。
产品在 `product/qingos.toml` 里写版本和提交号，发布脚本核对。每个产品仓库都有发布脚本。vibemochi 和 drrobotics 的一开头就停：还出不了板子的镜像。

**家里网络上的安全**（ADR 0080，12-13）：控制台能在设置 → 系统里关，机型写 `[console] default_on = false` 开机就关着。口令六位，按来源的地址锁，不进日志（只印在串口上）。
自动升级和 app 自动更新能关。卡上配 Wi‑Fi 去掉了。QEMU 里 `image/console-switch-test.sh` 验两个开关。

**内核**：所有板子和 QEMU 用同一个主线版本（ADR 0059），现在是 7.3，只写在 `image/kernel-version.sh`。板子的差别放在板子的补丁目录里。
`unoq` 11-28 从高通的分支 `qcom-7.2` 换到主线 7.3 加两个声音的补丁，编得过，QEMU 过，**还没上板**；退回改 `image/board/unoq/versions.sh` 一行。`rg34xxsp` 11-28 以后出的镜像都是 7.3，VibePlay 1.0.21 在真机上跑过。

坑：
- `.cwasm` 跟 `qmcp::wasm::config()` 绑着。改了它，要重跑 `scripts/build-apps.sh`。
- 本机一起改 SDK 时，`../.cargo/config.toml` 的 patch 指到本地。这时 Cargo.lock 少了 git 来源，别提交它。
- 在 worktree 里跑真模型，先 `ln -s <主仓库>/.env .env`。
- 私有仓库里钉的 app（`[[image.git]]`）在容器里取不了：`image/docker/build.sh` 先在本机用 `image/git-fetch.sh` 取。
- 后装的包只用 `.wasm`（ADR 0034 第 9 条，12-13）：包里的 `.cwasm` 装的时候删掉，设备自己编。后装的 app 只读设备编的 `<app 目录>/.native/<名字>.cwasm`。验收脚本往状态盘的 apps/ 里直接放编好的 app：本机码放那里，再放 `.cwasm-scrubbed`，不然开机清掉。

先不做（dragon 定）：页上的按钮过守门人、每天打扰的总次数、RTC 记差、换字体、画屏再提速。
集市的做法归 QingOS，用哪个集市归产品（ADR 0037 第 16 条）：集市地址和公钥写在产品配置里。`QING_MARKET_URL` 只给 QEMU 测试用，`image/market-test.sh` 验设备这头。
等 dragon 定：独立安装（要一起定分区）、守门人拆成单独进程（ADR 0012）。
以后做：key 的保护、状态盘加密。存下的 Wi‑Fi 口令 12-13 加密了（ADR 0083）：密钥从芯片编号来，只挡住只拿到卡的人；读不到芯片编号的板子没有保护。外来 agent、多设备、多用户，等有需要再做。
长时间跑：断网 `scripts/offline.sh`，连跑 `scripts/soak.sh`（`MIN=` 定分钟）。断电和升级失败退回在 QEMU 里验（image/README.md）。
还没验：板子上连跑几周；真麦克风、真喇叭、有噪声的房间；小黄鸭的真硬件；ADR 0047 改的出镜像（要在 Mac 上出一遍）。

## 目录速览

qtypes、qapp、qfull 在 ../qingos-sdk · crates/qcore（总线、大脑 mind、守门 guard、存储 store、意图、记忆、模型服务）·
qmcp（装 app：wasm 模块装进运行时 wasm.rs；外来的进程 app 走 MCP stdio；音频进程）· qapp（写 app 用的框架，编成 wasm）·
qlog（打日志的 `eprintln!`）· qdevice（bin `qing`）· qconsole（局域网控制台）· qscreen（小屏：qui 画到 DRM，evdev 触摸）· qui（画屏的库）· qnet · qbody（身体接口的帧和消息）· qmotion（运动进程）· qbridge（MCU 的桥、SWD、身体接口的运行时这头）· full-block（验整屏页的测试 app；做游戏的工具在 ~/workspace/vibeplay-sdk）·
apps/（agenda、list 两个真 app，README 里有谁预装；samples/ 是七个样板，共用 qcaps 一个模块）· agent/（系统 agent 的提示词）·
image/（镜像、QEMU、验收脚本）· firmware/（MCU 和 Atom 的固件）· demo-day.{txt,sh}（七场景）

## Agent skills

### Issue tracker

issue 放在 GitHub（second-state/qingos），用 `gh` 读写。见 `docs/agents/issue-tracker.md`。

### Triage labels

用默认的五个标签：needs-triage、needs-info、ready-for-agent、ready-for-human、wontfix。见 `docs/agents/triage-labels.md`。

### Domain docs

单上下文：仓库根目录一个 `CONTEXT.md`，决策记录放 `docs/adr/`。见 `docs/agents/domain.md`。
