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
- **运行时不认任何 app 的词**（灯、外卖、航班……只能出现在 apps/ 里）：`python3 scripts/boundary-lint.py` 必须干净。
- 提交信息用中文，说"为什么"；每个 commit 末尾带 `Co-Authored-By` 和 `Claude-Session` 两行（新会话换成自己的）。
- 做之前不问，做完说结果；只有不可逆、两边都说得通的决定才停下来问。

## 每次改完要过的

```sh
cargo test --workspace && cargo clippy --workspace && python3 scripts/boundary-lint.py && python3 scripts/language-lint.py
./demo-day.sh                 # 七场景彩排，假模型假外网，约两分钟；Mac 上也能跑
```
**CI 从 2026-10-05 起停着**（Actions 额度用完，dragon 不调预算），推上去的红叉不用看。动镜像时的验收脚本在 image/README.md。

## 现在到哪了（2026-11-11）

- **桌屏**（机型 `desk`：UNO Q + Media Carrier + 8 寸竖屏）：板子开机默认进 QingOS，日志和升级都走 Wi‑Fi。板子的规矩在 image/board/unoq/AGENTS.md。
- **家庭时光屏**（产品 `family-display`，第一个产品，照设计图像素级做）：屏这头在 `apps/family`，服务端和 iOS 在平级的 `../family-moments` 仓库。
- **小黄鸭**（机型 `vibeduck`，照 XGO-Duck，硬件没到）：ADR 0021，到货照 `image/machine/vibeduck/README.md` 做，大部分跟着 `scripts/duck-arrival.py` 走。仿真在 `sim/vibeduck/`。
  没人管时东张西望、打盹、闲逛（行为层，`apps/duck/src/idle.rs`）。闲逛默认开，说「别乱跑」关。
  每只鸭子一个声音，默认哔哔声，也能换成小鸭子叫，会叫、会唱歌，《两只老虎》能轮唱（ADR 0027），说「别唱了」停。对一只说「叫大家一起唱」，同一个 Wi‑Fi 里开着「一起唱」的鸭子应一声、各唱各的声部（ADR 0029，走局域网组播）。只在一台机器上的仿真里验过。
  换上带轮子的脚说「轮滑模式」：往前滑、会刹，边滑边转（转向那一格是航向差）。不退、不横着挪。
  策略是文件（ADR 0028）：跟着 app 装在 `apps/duck/assets/`（get.sh 拷，钉在 XGO 11-06 的提交），`scripts/duck-policy.sh` 传新的，查过才换。
  11-07 跟上了 XGO 在真 UNO Q 上验过的版本：走直线、IMU 校准（`duck.imu_cal`）、轮滑和翻跟头的数。
  开机自查：MCU 连上 3 秒后查舵机、IMU、电池、两个测距，有不好的说出来；少了舵机不站。手机设置页「部件」看同一份（`sim/vibeduck/parts.sh`）。
  摔了先放软再爬起来。爬三次不起来就放软、喊一声人，等人动它再爬（`sim/vibeduck/stuck.sh`）。
  测距两个：前面 TOF400C（VL53L1X），后面 TOF050C（VL6180X，11-08 到）。没地、有东西就停，闲逛的掉头。只在仿真里验过，到货照 README「测距」做。
  手机端（iOS）在平级的 `../vibeduck-ios` 仓库：摇杆、设置（含轮滑、叫法、策略）、配网，鸭子的确认在手机上按（ADR 0026）。接口在 docs/PHONE.md。
  只在模拟器里对着仿真验过。不做 Android。
- **游戏机**（机型 `game`，照 Anbernic RG 34XXSP，11-10 买了，约 11-18 到 11-20 到货）：ADR 0030（11-10 定）。游戏是占整屏的 app。
  11-11 做游戏的工具和游戏挪进公开的 `../vibegame-sdk`（ADR 0034）：库、`vibegame` 命令行、网页版、Skill、模板。11-11 推上了 GitHub，现在是 v0.2.0（两个 SDK 一样）。
  写 app 的库（qtypes、qapp）和放整屏 app 的库（qfull）挪进公开的 `../qingos-sdk`，这里用 git 依赖。本机一起改时，`../.cargo/config.toml` 的 patch 指到本地。patch 开着编，Cargo.lock 会少掉 git 来源，别提交它。
  网站在平级的 `../vibegame-site`（私有）：一页像素风，英文和中文，默认英文。开头的掌机屏上能玩《烈空战机》。
  网站放在 Cloudflare Pages（ByteTrade Lab 账号，项目 `vibegame`）：https://vibegame-bks.pages.dev ，推 main 就部署。自己的域名还没定。
  购买 159 美元，走 Stripe Checkout（`functions/api/checkout.js`）。key 和价格在 Pages 的变量里配，还没配，按了说还没开始卖。
  语言（11-11）：系统界面有英文和中文，游戏机默认英文（`[device] language = "en"`），系统页第一行换，存在设置 `device.language`。
  游戏用 `vibegame::full::lang()` 问，系统 `qfull::full::set_lang` 设。清单 `title` 写英文名，`title_zh` 写中文名。别的页（卡流、模型……）还没英文。
  像素画法里的汉字就用 12 点阵，放大两倍。11-11 试过放大后换成思源黑体，清楚但不是点阵风，dragon 定了退回点阵。
  连 Wi‑Fi（11-11）：设置里十字键输口令（矮屏的键盘五行都露出来，上下按行走）；或者卡根目录放 `wifi.toml`（`ssid`、`password`），开机就连，连上记下文件的指纹，同一份不再用。`image/card-wifi-test.sh` 验。
  装游戏：开发者模式下 `vibegame push`（`/api/apps/push`，新的屏上问一句）；或者插着的卡上「游戏」目录里的 `.vg`，开机装。`image/push-test.sh` 验。
  测试 app 是 `crates/full-block`。
  11-10 接进设备。机型 `game` 先只在 QEMU 里出（ADR 0031，借 UNO Q 的内核）：`MACHINE=game ARCH=arm64 image/docker/build.sh`。
  家只列整屏 app，十字键选按钮、A 按、B 回；菜单键（Esc）叠上菜单层；声音混进 qaudio。`image/game-test.sh` 全过。
  游戏是 vibegame-sdk 的 `examples/` 打的包：courier（《疾风邮差》）、thunder（《雷霆突击》）、ironcamp（《铁壳守营》）、skyfire（《烈空战机》），只有机型 `game` 带（`image/packages/`，没进仓库）。
  11-10 晚上先换了样子：产品 `vibegame` 用像素主题（`pixel = true`，掌机的屏幕类型 `handheld` 让 360×240 的画布放大 2 倍，缝合像素字体 12px，方角，没有阴影）。
  `PRODUCT=vibegame MACHINE=game ARCH=arm64 image/docker/build.sh`。截图测试是 `cargo test -p qscreen pixel_theme`。
  11-10 做了第 5 步：菜单层上「存档」「读档」三个格子（存整块内存和 `data_write` 的文件），写着电量、音量、亮度、时间。
  菜单键加 A 截图，菜单键加上下调亮度，音量键调音量，都不停游戏。家上 app 多于三个时列表跟着选中框滚。
  11-10 又做了：按电源键关机前存一份 `auto.sav`，下次打开问「接着玩」「从头开始」；卸 app 时问连存档删不删。
  11-10 加了屏幕类型「掌机」（`form = "handheld"`，放大几倍从主题挪到屏幕类型）；机型写 `[audio] mic = false`（没有麦克风），不画卡流入口和说话的状态；没有触摸时提示写「按」。
  设置的列表没有触摸时用「往上翻」「往下翻」两个按钮翻页。镜像只带机型用到的字体（`image/pick-fonts.py`，11-11）：游戏机只带点阵字，缺了要用的就停。
  系统界面按机型的配置少画几样（ADR 0032，桌屏不变）：游戏机没有「家 / 设置」那排入口，设置在家的最下面一行，设置只列系统、Wi‑Fi、app。
  游戏机的家是带封面的格子（ADR 0033）：系统块 `sys:full`，产品的版面摆它；封面是清单的 `cover`。
  11-10 照红白机年代的三类玩法重做游戏，一款一款来。第一款是新的坦克战《铁壳守营》（`ironcamp`，二十关，只有一号车）。
  第二款是平台跳跃《疾风邮差》（`courier`，替了鸭鸭快跑，六关，主角小邮差）。
  第三款是横版射击《雷霆突击》（`thunder`，替了鸭鸭水枪队，四关，两个突击队员选一个）。
  第四款是竖版飞机射击《烈空战机》（`skyfire`，四关，11-11 只用 VibeGame 的工具做完）。角色、关卡、画面、音乐都自己做。
  封面是设计过的画，不是截图：vibegame-sdk 的 `tools/game-covers.py` 画，96×80。
  11-10 定了合盖停，开盖接着（ADR 0030 第 22 条，QEMU 里用控制台 `/api/lid` 报盖子）。键码能在机型配置的 `[screen.keys]` 里改。
  到货照 `image/machine/game/README.md`「到货」做：先在 ROCKNIX 里跑 `scripts/game-arrival.py`。
  板子 `rg34xxsp` 编通了没上板：`BOARD=rg34xxsp MACHINE=game ARCH=arm64 image/docker/build.sh`，出 SD 卡镜像。上游的事实在 docs/research/rg34xxsp-bringup-2026-11-10.md。
  还没做：没电前自动存（等电池）、摇杆。剩下的等硬件（顺序第 7、8 步）。
- **语音**：识别、合成走云上 OpenAI 兼容的后端（docs/MODEL.md）。
  ADR 0024：识别、合成可以直连百炼的实时接口（`realtime` 后端），边说边传；短句存下来在本地放；命令词走本地能力的句式。
  回答边出字边切句；插话（`[audio] barge`）写好了，默认关，到板子上验过再开。
  百炼用新加坡区，key 在 `.env` 的 `QING_DASHSCOPE_KEY`。11-04 开发机上真跑通：合成第一块 0.1 到 0.3 秒，说完 0.17 秒出字（docs/MODEL.md）。认命令词的芯片（Atom 上的 ESP‑SR）还没做。`cargo test -p qcore --test voice_real -- --ignored` 真走一个来回。
- **系统 agent**（ADR 0013）：继续找真模型的毛病，`./talk.sh anthropic`。在 worktree 里跑先 `ln -s <主仓库>/.env .env`。

坑：`.cwasm` 跟 `qmcp::wasm::config()` 绑着，改了它要重跑 `scripts/build-apps.sh`。

dragon 说先不做：页上的按钮过守门人、每天打扰的总次数、RTC 记差、换字体、画屏再提速、网页上直接把游戏装到掌机（11-11）。
等 dragon 再定：独立安装（要一起定分区）、守门人拆成单独进程（ADR 0012）。
以后做：key 的保护、状态盘加密。日志按天存在状态盘上，留三十天（11-04 做了）。账本 11-04 并进了日志（ADR 0023）。外来 agent、多设备、多用户等触发再做。
长时间跑的验法：断网 `scripts/offline.sh`，连着跑 `scripts/soak.sh`（`MIN=` 定分钟），断电和升级失败退回在 QEMU 里（image/README.md）。
还要补：在板子上连跑几周，开发机上量不到 eMMC 和真 Wi‑Fi。
语音在真麦克风、真喇叭、有噪声的房间里验得很少。小黄鸭只在仿真里跑过，到货再验。

## 目录速览

qtypes、qapp、qfull 在 ../qingos-sdk · crates/qcore（总线、大脑 mind、守门 guard、存储 store、意图、记忆、模型服务）·
qmcp（装 app：wasm 模块装进运行时 wasm.rs；外来的进程 app 走 MCP stdio；音频进程）· qapp（写 app 用的框架，编成 wasm）·
qdevice（bin `qing`）· qconsole（局域网控制台）· qscreen（小屏：qui 画到 DRM，evdev 触摸）· qui（画屏的库）· qnet · qbridge（MCU 的帧、SWD）· full-block（验整屏页的测试 app；做游戏的工具在 ../vibegame-sdk）·
apps/（agenda、list、family、duck 四个真 app，README 里有谁预装；samples/ 是七个样板，共用 qcaps 一个模块）· agent/（系统 agent 的提示词）· sim/vibeduck（小黄鸭的 MuJoCo 仿真）·
image/（镜像、QEMU、验收脚本）· firmware/（MCU 和 Atom 的固件）· demo-day.{txt,sh}（七场景）

## Agent skills

### Issue tracker

issue 放在 GitHub（longzhi/qingos），用 `gh` 读写。见 `docs/agents/issue-tracker.md`。

### Triage labels

用默认的五个标签：needs-triage、needs-info、ready-for-agent、ready-for-human、wontfix。见 `docs/agents/triage-labels.md`。

### Domain docs

单上下文：仓库根目录一个 `CONTEXT.md`，决策记录放 `docs/adr/`。见 `docs/agents/domain.md`。
