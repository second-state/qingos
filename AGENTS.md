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

## 现在到哪了（2026-11-14）

这里只写现状、入口和坑。做过的细节在 docs/HISTORY.md 和各份 ADR。

- **桌屏**（机型 `desk`：UNO Q + Media Carrier + 8 寸竖屏）：开机进 QingOS，日志和升级走 Wi‑Fi。板子的规矩在 image/board/unoq/AGENTS.md。
- **家庭时光屏**（产品 `family-display`）：照设计图像素级做。屏这头在 `apps/family`，服务端和 iOS 在 `../family-moments`。
- **小黄鸭**（机型 `vibeduck`，照 XGO-Duck，ADR 0021）：外壳、15 个舵机、调试板 11-12 到了，扩展板和电池没到。只在仿真里验过。
  - app、仿真、固件、到货的工具 11-14 挪到了私有仓库 second-state/vibeduck（ADR 0046），放在平级的 `../vibeduck`。
    镜像按 `image/machine/vibeduck/qing.toml` 的 `[[image.git]]` 钉提交编进去。这里留着机型配置、到货说明、`image/duck-test.sh`。
  - 15 个舵机 11-13 都编好号、转过、停在中位 2048，可以装舵盘和腿。工具是 vibeduck 的 `scripts/servo-bench.py`，照到货说明「扩展板没到时」。
  - 到货照 `image/machine/vibeduck/README.md` 做，大部分跟着 vibeduck 的 `scripts/duck-arrival.py`。
  - 策略是文件，在 vibeduck 的 `app/assets/`，不进仓库（ADR 0028）。vibeduck 的 `scripts/duck-policy.sh` 传新的。
  - 手机端要并进 vibeduck 的 `ios/`，还没并（这个会话看不到 `vibeduck-ios`）。接口在 docs/PHONE.md。不做 Android。
  - 摄像头、麦克风、喇叭用陆吾的音视频扩展板，一个多月后到。
- **游戏机**（机型 `game`，照 Anbernic RG 34XXSP，约 11-18 到 11-20 到货）：ADR 0030 到 0033。
  - QEMU 里做完第 1 到 5 步：`PRODUCT=vibeplay MACHINE=game ARCH=arm64 image/docker/build.sh`，`image/game-test.sh` 验。
  - 板子 `rg34xxsp` 编通了，没上板。到货照 `image/machine/game/README.md`「到货」做。
  - 没电前自动存 11-12 做了（低到 3%、合盖 30 分钟），QEMU 里用控制台报电量验，真电池等硬件。还没做：摇杆。
  - 产品 11-12 改名 VibePlay（原来叫 VibeGame）。命令、产品名、包（`.vp`）都改成 vibeplay 了。
  - 做游戏的工具和游戏在公开的 `~/workspace/vibeplay-sdk`（仓库 second-state/vibeplay-sdk，ADR 0034）。qtypes、qapp、qfull 在公开的 `../qingos-sdk`，这里用 git 依赖。
  - 网站在 `~/workspace/vibeplay-site`（仓库 second-state/vibeplay-site），推 main 就部署到 https://vibeplay.korekore.ai 。Stripe 由 dragon 的同事配。
  - 掌机上跑 VibeBuddy（产品上叫 VibePlay，ADR 0035）：app 在 second-state/vibebuddy 的 `vibeplay-app/`，镜像按 `image/machine/game/qing.toml` 的 `[[image.git]]` 钉提交。
    QEMU 里和 Mac 上的 daemon 联调过。镜像钉 VibeBuddy 的 08c4e5b（合了 #266：后台收连接，agent 要人时叫人）。
  - 系统界面有英文和中文，游戏机默认英文。卡流、模型这些页还没英文。
  - 掌机上要跑 VibeBuddy 的 app（ADR 0035）：app 能在局域网上等连，系统替它回 mDNS，`image/listen-test.sh` 验。
    app 写在 second-state/vibebuddy 的 `vibeplay-app/`，镜像按机型配置 `[[image.git]]` 钉的提交编进去，`image/git-app-test.sh` 验。
    整屏 app 能交 640×480 的真彩画面（清单 `frame = "640x480"`，ADR 0036），掌机上的 VibeBuddy 用它和盒子画得一样。`image/frame-test.sh` 验。
- **语音**：识别、合成走云上，见 docs/MODEL.md。可以直连百炼新加坡区的实时接口（ADR 0024），key 在 `.env` 的 `QING_DASHSCOPE_KEY`。
  插话写好了，默认关。认命令词的芯片（Atom 上的 ESP‑SR）还没接。
- **系统 agent**（ADR 0013）：继续找真模型的毛病，`./talk.sh anthropic`。

坑：
- `.cwasm` 跟 `qmcp::wasm::config()` 绑着。改了它，要重跑 `scripts/build-apps.sh`。
- 本机一起改 SDK 时，`../.cargo/config.toml` 的 patch 指到本地。这时 Cargo.lock 少了 git 来源，别提交它。
- 在 worktree 里跑真模型，先 `ln -s <主仓库>/.env .env`。
- 私有仓库的 app（鸭子）在容器里取不了：`image/docker/build.sh` 先在本机用 `image/git-fetch.sh` 取。直接在 Linux 上跑 `image/build.sh` 要本机能读 second-state/vibeduck。

先不做（dragon 定）：云上替只有掌机的人改游戏（ADR 0045）、页上的按钮过守门人、每天打扰的总次数、RTC 记差、换字体、画屏再提速。网站上把游戏装到自己的掌机，dragon 11-12 改成要做：集市，ADR 0037 到 0041 定了。设备这头（第 1、2 步）11-12 做了，`image/market-test.sh` 验。服务端（第 3 步）在私有仓库 second-state/vibeplay-api（`~/workspace/vibeplay-api`），11-13 上线在 https://api.vibeplay.korekore.ai ，推 main 就自动部署。SDK 的 login、publish、status、unpublish（第 4 步）11-12 做了，`image/market-api-test.sh` 从发布验到掌机打开。网站的集市页（第 5 步）和日文网站 11-13 合进 main 上线了：https://vibeplay.korekore.ai/market 。11-13 线上从发布到掌机装上走通了。集市的做法归 QingOS，用哪个集市归产品（ADR 0037 第 16 条）：VibePlay 集市的地址在 `image/product/vibeplay/qing.toml`，公钥在同目录的 `market-keys/`，私钥在 dragon 的 Mac 上（`~/.config/qing/market-signing.key`）。`QING_MARKET_URL` 只给 QEMU 测试用。四款样板 11-13 发进了 VibePlay 集市，只有服务端 `OFFICIAL` 里的账号能发这四个名字；掌机上标「预装的」。网站首页 11-13 加了真机一节。
等 dragon 定：独立安装（要一起定分区）、守门人拆成单独进程（ADR 0012）。
和别人不一样的三个想法 11-13 定了顺序：先做「等 agent 的时候玩」，再做「每个游戏都能改」，「借卡带」放最后。见 `docs/research/differentiation-2026-11-13.md`。
第一步 11-13 做了（ADR 0042）：镜像里带的等连 app 能在后台收连接，用 `call_person` 停下前台的游戏叫人，`image/call-test.sh` 验。VibeBuddy 11-13 接上了（second-state/vibebuddy#266）：agent 要人或出错时，正在玩的游戏停下叫人。
「借卡带」11-13 先做了（ADR 0043，dragon 说「做想法3吧」）：集市加一栏「附近」，开着时同一个 Wi‑Fi 上的掌机互相装集市的游戏，包对着自己的签名列表验。`image/nearby-test.sh` 验。只在 QEMU 里验过，要两台真掌机。
「每个游戏都能改」11-13 做了两步：`vibeplay publish --source` 公开源码，存在集市的 R2 里（ADR 0044）；`vibeplay remix <名字>` 从公开的源码起一个新游戏，集市上写「改自」（ADR 0045）。四款样板带着源码。改一改在电脑上做，掌机编不了 Rust。
不只是游戏 11-14 做了：五个样板应用（口算、宠物、时钟、记分、节拍）带源码进了集市，集市分「游戏」「应用」（清单 `kind`），官方发的写 by VibePlay。掌机的集市页还没分栏。
以后做：key 的保护、状态盘加密。外来 agent、多设备、多用户，等有需要再做。
长时间跑：断网 `scripts/offline.sh`，连跑 `scripts/soak.sh`（`MIN=` 定分钟）。断电和升级失败退回在 QEMU 里验（image/README.md）。
还没验：板子上连跑几周；真麦克风、真喇叭、有噪声的房间；小黄鸭和游戏机的真硬件。

## 目录速览

qtypes、qapp、qfull 在 ../qingos-sdk · crates/qcore（总线、大脑 mind、守门 guard、存储 store、意图、记忆、模型服务）·
qmcp（装 app：wasm 模块装进运行时 wasm.rs；外来的进程 app 走 MCP stdio；音频进程）· qapp（写 app 用的框架，编成 wasm）·
qdevice（bin `qing`）· qconsole（局域网控制台）· qscreen（小屏：qui 画到 DRM，evdev 触摸）· qui（画屏的库）· qnet · qbridge（MCU 的帧、SWD）· full-block（验整屏页的测试 app；做游戏的工具在 ~/workspace/vibeplay-sdk）·
apps/（agenda、list、family 三个真 app，README 里有谁预装；samples/ 是七个样板，共用 qcaps 一个模块）· agent/（系统 agent 的提示词）·
image/（镜像、QEMU、验收脚本）· firmware/（MCU 和 Atom 的固件）· demo-day.{txt,sh}（七场景）

## Agent skills

### Issue tracker

issue 放在 GitHub（longzhi/qingos），用 `gh` 读写。见 `docs/agents/issue-tracker.md`。

### Triage labels

用默认的五个标签：needs-triage、needs-info、ready-for-agent、ready-for-human、wontfix。见 `docs/agents/triage-labels.md`。

### Domain docs

单上下文：仓库根目录一个 `CONTEXT.md`，决策记录放 `docs/adr/`。见 `docs/agents/domain.md`。
