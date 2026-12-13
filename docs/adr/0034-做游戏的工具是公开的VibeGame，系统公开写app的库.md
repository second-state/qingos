# 做游戏的工具是公开的 VibeGame，系统公开写 app 的库

2026-11-10 定。

## 背景

- 游戏机上的游戏只有我们自己能做：`qgame`、`qapp`、四款游戏都在私有仓库里（ADR 0030）。
- dragon 要外面的人也能做：装上一份 Skill 和一个命令行，用 Codex、Claude Code 这些 agent 做游戏，在电脑上玩、改，再装到掌机上。
- 参考了 ModRetro Chromatic 的 Codex 版（11-10 读过它的页面和快速入门）：
  - 在 Codex 里装一个扩展，用 GB Studio 做 Game Boy Color 的 ROM。
  - 三种玩法：浏览器里的模拟器；电脑上跑、画面串流到掌机；写进卡带。写卡带先开开发者模式。
- 我们和它不一样：游戏是一个 wasm（约 300 KB）加一份清单，掌机自己跑。
  - 浏览器能直接跑 wasm，只要补上游戏用的 10 个函数，不用模拟器。
  - 不用串流：Wi‑Fi 推过去不到一秒，掌机跑的就是真游戏。
  - 不用卡带：系统本来就装在 TF 卡上。

## 决定

1. **游戏机和做游戏的工具叫 VibeGame。** 照 VibeDuck、VibeDog 的叫法。GitHub 上有两个同名的项目，dragon 说重名就重名。
   名字只在产品这一层。操作系统还是 QingOS，运行时不认「游戏」（ADR 0030 不变）。
2. **两个公开仓库，产品依赖系统，系统不依赖产品。**

   | 仓库 | 放什么 | 依赖 |
   |---|---|---|
   | `second-state/qingos-sdk` | `qtypes`（卡、页、能力的类型）、`qapp`（写 app 的库，整屏页在 `qapp::full`）、<br>`qfull`（系统这头的整屏页：画面、按键、合成器、wasmtime 配置，和开发机上只跑整屏 app 的装载器）、`docs/ABI.md` | 不依赖别的仓库 |
   | `second-state/vibegame-sdk` | 库 `vibegame`、命令行 `vibegame`、浏览器版、Skill、模板、四款样板游戏、规格文档 | `qingos-sdk` |
   | `longzhi/qingos`（私有） | 运行时、镜像、掌机收包装包 | `qingos-sdk` |

   - **代码在它该在的仓库里改。** 三个库的源码在 `qingos-sdk`，QingOS 和 `vibegame-sdk` 用 git 依赖钉它的一个提交（Cargo.lock）。
   - 本机一起改时，上一层目录（`agentos/`）放一份不进仓库的 `.cargo/config.toml`，用 `[patch]` 把 git 依赖指到本地的 `qingos-sdk`。
     出镜像在 docker 里，看不到这份配置，用的是钉住的那个提交：改了 `qingos-sdk` 要先推送、再更新 Cargo.lock。
   - 掌机上跑游戏和电脑上的 `vibegame` 用 `qfull` 里同一份画面和声音代码。
   - 开源协议：MIT。

3. **一个包：`<名字>.vg`。** 就是 `qing app pack` 的 tar.gz（清单、`.wasm`、`.cwasm`、封面、素材），只换扩展名。
   包里放 `.cwasm` 照 10-22 的定法（longzhi/qingos#3 第二条路）：设备上不带编译器，`vibegame pack` 在电脑上给 aarch64 编好。`.wasm` 一直在包里，浏览器版用它。
4. **命令行 `vibegame`**（原来的 `qgame`）。任何能跑 shell 的 agent 都能用。
   - `doctor`：查 Rust 和 wasm32 目标，缺的说怎么装。
   - `new`：从模板起一个游戏。
   - `run`、`shot`、`run --headless`：开窗口玩、截图、按脚本跑。
   - `web`：出一个单独的 HTML，浏览器里玩，能发给别人。
   - `pack`：打成 `.vg`。
   - `pair`、`push [--watch]`：配对一台掌机，Wi‑Fi 推过去，装完马上开。
   - `skill install`：把 Skill 装进 Claude Code 和 Codex（同一种 `SKILL.md`）。
5. **装进掌机三条路，都是同一个包。**
   - Wi‑Fi：设置里开「开发者模式」，设置 → 系统里有控制台的口令，电脑上 `vibegame pair` 输一次。以后同名游戏的更新直接换，存档留着；新游戏第一次装，掌机上问一次，按 A 才装。
     接口是控制台的 `/api/apps/push`，名字是系统的，不带产品的名字。只收不要权限的整屏 app，要权限的走控制台「装 app」。
   - TF 卡：卡上的 FAT 分区里一个「游戏」目录，把 `.vg` 拷进去，开机时装上。卡是人插的，不问。
     qinit 把启动分区以外的 FAT 分区只读挂到 `/run/card`。目录名和扩展名写在机型配置的 `[card]` 里，运行时不认「游戏」这个词。
   - 网址：控制台的「从网址装」，现在就有。
6. **四款样板游戏公开**，放在 `vibegame-sdk/examples/`。QingOS 仓库里不再放游戏的代码。游戏机的镜像装 `.vg` 包，和别人装游戏走同一条路。
7. **产品 `pixel-handheld` 改名 `vibegame`。** 机型 `game` 不改：机型指那块硬件。
8. **不改名的**：`qapp`、`qtypes`、`qcore`、`qmcp` 这些库；wasm 的导入模块 `qing`（系统和 app 的约定，写游戏的人看不到）；清单 `app.toml` 和 `screen = "full"`。
9. **（2026-12-13 补）后装的包只用 `.wasm`，第 3 条里包里的 `.cwasm` 不再用。** 卡上的、控制台从网址装的、推来的、集市的都一样。
   起因：一位家长问掌机安不安全，我们审了代码。包里的 `.cwasm` 是直接跑的本机码，wasm 的隔离管不住它。
   卡上的包开机自己装，不问人。换了卡上的包，就能在运行时的进程里跑任意代码。
   - 暂存时删掉包里所有的 `.cwasm`。command 要是包里的 `.cwasm`，旁边要有同名的 `.wasm`，不然不装。
   - 包里只能有普通文件和目录。符号链接、硬链接不收：以前照着链接拷，app 的目录里能拷进设备上别的文件。
   - 本机码在设备第一次起这个 app 时编，用 Cranelift（ADR 0039 第 2 条）。H700 上一个游戏估计 5 到 10 秒，最多占几十 MB。
     开机时没有本机码的 app 放到后台一个一个编，编好就起，不挡开机。还没起来时屏上说「在准备」。
   - 这次升级以前后装的 app：开机时把它们的 `.cwasm` 删一次，以后从 `.wasm` 编。后装目录里的 `.cwasm-scrubbed` 记着清过了。
   - 镜像带的 app 不变，照旧用出镜像时编好的 `.cwasm`。
   - 代价：推来的包每次都在设备上编，比以前慢几秒。卡上新放的游戏，插卡后第一次开机要等它编完才能玩。

## 和已有 ADR

- **ADR 0030**：开发工具那几条换成这里的。「先做命令行，以后再包 MCP」不变。
- **ADR 0033**：封面还是清单的 `cover`。

## 代价

- `qtypes`、`qapp` 两周改了 17 次。挪出去以后，改它们要在 `qingos-sdk` 提交、推送，再回 QingOS 更新 Cargo.lock。
- `qapp` 公开了，外面的人会用它。以后改接口要想着他们：`vibegame-sdk` 钉 `qingos-sdk` 的一个提交，改了要去那边跟上。
- 系统升级换了 wasmtime，别人发的旧 `.vg` 要重新打包（10-22 就知道的代价）。
- 浏览器版是第二份宿主代码（JS 写的画面、按键、合成器），声音和设备上会有细小的差别。以 `vibegame run` 和掌机为准。
- Rust 工具链有一两个 GB。系统和游戏之间只有 10 个函数，以后别的语言编的 wasm 也能跑，先只做 Rust。

## 不选的

- **串流（照 Chromatic）**：我们的掌机能跑真游戏，推包比串流简单，手感也是真的。
- **蓝牙装游戏**：要配对，比 Wi‑Fi 慢，没有 Wi‑Fi 做不到的事。
- **只开一个公开仓库，把系统那块拷进去**：同一份代码两份，迟早走样。
- **只公开从 `qapp` 拆出来的一个小核**：要改一遍 `qapp` 的结构，所有 app 重测。`qapp` 本来就是写 app 用的，`qtypes` 只是类型，没有要藏的（dragon 定）。
- **源码留在 QingOS，用脚本单向拷进 `qingos-sdk`**：开发省事，但 GitHub 上看着是两份代码，公开仓库里的代码不在那里改。dragon 定：代码在它该在的仓库里改。
- **SDK 用机型的名字（RG34XXSP）**：换硬件就要改名，那也是别人的产品名。

2026-11-12：产品改名 VibePlay（名字不好做 SEO）。仓库是 second-state/vibeplay-sdk，命令是 `vibeplay`，包是 `.vp`。这里的正文是当时的记录，不改。
