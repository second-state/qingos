# OctoSense 与 GOSIM「智能体应用黑客松 2026」调研

> 调研日期：2026-10-05。只用一手来源：活动官网（浏览器渲染后的正文）、GitHub 仓库源码与 README/ADR、GitHub API。
> 仓库快照：`OctoSense-org/OctoSense` @ `d9d3b8b`（2026-10-04 合入的 #333）。下文 `OS:路径:行号` 指该快照，`Qing:路径:行号` 指本仓库。
> 活动页简称 **[活动页]** = https://create.gosim.org/agenticapp26/

## 一句话结论

OctoSense 不是 OS，是**跑在 macOS / Android 之上的 Agent Shell（启动器 + 应用宿主）**，外加一个可选的 OnePlus 6 LineageOS ROM；和擎在「系统 agent / 应用 agent、风险分档、人才能批准、只追加的审计、App 只给声明式卡片」这些**治理思路上高度同构**，但在**层次（应用壳 vs PID 1 用户态）、目标硬件（手机/桌面 vs 无屏可穿戴/嵌入式）、隔离粒度（同进程会话 vs 每能力一个进程+用户+cgroup+netns）、扩展协议（OUP/host.request vs MCP）、感知（几乎没有 vs 端侧语音+MCU）**上本质不同。黑客松报名（9/23）和初赛提交（10/4）都已截止，擎这一届参加不了，而且赛题本身（在 Rinx 里做小程序）和擎也不对口。

---

## 1. 活动：GOSIM「智能体应用 黑客松 2026 · 意图，即应用」

| 项 | 内容 | 来源 |
|---|---|---|
| 是什么 | GOSIM 深圳 2026 系列黑客松之一，与「智能体软件工厂黑客松」「智能体巡天黑客松」并行，独立评奖 | [活动页] 第 09 节末尾 |
| 命题 | 「本届大赛以 OctoSense 为核心，以 Rinx 小程序宿主为主要开发基线」：在 Rinx（Matrix 聊天客户端）里做 Agent 能理解、能操作、能完成任务的小程序；12 个场景（邮件、即时消息、日历、天气、新闻、音乐、视频、财经、导航、购物与物流、写作、系统与设备） | [活动页] 01、02 节 |
| 三级深度 | 鹦鹉螺（应用层，零编译）/ 帝王蟹（用 Rust 加数据能力 `sys.*`）/ 大章鱼（改组件、协议、工具链或 OctoSense ROM）。「深度是加分维度，不是资格线」 | [活动页] 03 节 |
| 交付 | 「跑通的演示 + 以 Apache 2.0 开源的代码」；视频/设计稿不能代替可运行作品；可选用 OctoSense App Hub 做包规范与预检 | [活动页] 01 节、「作品提交」节 |
| 奖项 | 奖池 ¥50,000，含现金与 MiniMax Token：一等 1×¥20,000、二等 2×¥9,000、三等 3×¥4,000；另设「最佳 Agentic 奖」「最佳技术突破奖」，名额与兼得规则「将随最终评审细则公布」 | [活动页] 05 节 |
| 赞助 | MiniMax（价值 ¥50,000 Token）、Kimi（编程权益） | [活动页]「赛事资源支持」 |
| 时间（UTC+8） | 报名 9/13–9/23 23:59；9/22 开营、9/26–27 机制入门课；**初赛 10/4 23:59 截止**；10/6 公布 50 人晋级；复赛 10/9 截止；**10/12 线上决赛定奖**；10/17 前三名到 GOSIM 深圳现场展示（不再评分）；10/18–10/31 贡献合入窗口 | [活动页] 07 节「比赛进程」 |
| 报名 | 腾讯问卷 https://wj.qq.com/s2/27846792/da0o/ | [活动页] 09 节 |

**OctoSense 和活动的关系**：活动的「技术平台」一节把 Octos（内核）、OctoSense（Agent Shell）、Octoscript（DSL）、Makepad（UI）、OctoSense ROM 列为一条「纯 Rust 的开源 Agentic 技术栈」，链接指向 `OctoSense-org`；悬赏题（L0 Playground、check-ui CLI、UI Protocol 最小客户端、协议 conformance 等）全部是这套生态的缺口；获奖作品「进入 OctoSense-org 主仓库的合并流程」（页面 JS 中 FAQ 文案）。换句话说，**这是 OctoSense/octos 生态的拉新+众包活动**，不是中立的通用 agent 应用赛。

**活动页值得注意的几处不一致/夸大**

1. **命题中途转向**。页面 JS 包里残留的旧文案是「用一句话，生成一个能用的应用……围绕 OctoSense」，而现在渲染的正文改成「以 Rinx 小程序宿主为主要开发基线」（[活动页] 01 节）。Rinx 仓库 2026-09-22 才创建（GitHub API `repos/hagency-org/Rinx`），即开营当天，赛题基线在报名截止前一天才出现。
2. **跨平台说法**。旧文案称 Shell「运行在 Windows、macOS、Linux、Android、iOS 与鸿蒙之上」；仓库 README 原文是「macOS 上一个 Makepad 窗口（Windows 和 Linux 未经测试）」「iOS 上没有内核」（`OS:README.md:11`、`OS:README.md:83`）。现渲染正文已改为「以跨平台为目标……以发布包为准」，算是自己收回了。
3. **「在手机上，Android 底座之上全部是 Rust」**（[活动页] 04 节）。仓库里 `phone/` 有约 1.99 万行 Java、`rom/` 有约 1.08 万行 Java（系统桥、Settings 后端），按 `find -name '*.java' | wc -l` 统计。说「全部」不成立。
4. **奖金口径**。奖池 ¥50,000「含现金奖金与 MiniMax Token 额度」，而 MiniMax 赞助正好是「价值 ¥50,000 的 Token 额度」，现金占多少页面没写（[活动页] 05 节）。
5. 页面自己承认截图里的桌面「尚非 AppCard 与 OctoSense 已接通的完整演示」、天气卡「不代表现场生成……已通过验证」（[活动页]「实机预览」）。这种自我标注是诚实的，但也说明对外演示和真实能力之间有落差。

## 2. OctoSense 是什么

### 2.1 定位

- 原文定位：「运行在普通操作系统之上的 Agent Shell。从屏幕上看，它就是你熟悉的启动器和应用；在它们背后，一个 AI 内核运行着为用户做事的系统 Agent，以及每个应用各自的应用 Agent」（`OS:README.zh-CN.md:5`）。
- 三个产品：macOS 桌面窗口；Android 上可装的 Home（Launcher）应用（也有 OpenHarmony、iOS 模拟器）；OnePlus 6 的 LineageOS 22.2 ROM，预装 Home + 特权系统桥（`OS:README.zh-CN.md:9-13`，`OS:rom/README.md:6-10`）。
- 「Sense」：官网文案说的是「理解意图、**感知周围变化**、在你开口之前重组应用」（[活动页] 04 节）。代码里的「感知」实际上只有**邮件到达事件**一种（「其他应用还没有事件」，`OS:README.zh-CN.md:161`）；全仓 grep `microphone|speech|wake word|sensor` 只在 OSD 里有「Microphone muted」字样（`OS:crates/shell/src/shell/osd.rs:72`），没有语音链路，没有传感器接入。**「Sense」目前是愿景，不是能力。**

### 2.2 技术栈与架构

```
用户 ─ Shell 进程（Makepad：窗口管理器/启动器/卡片 runner/审批路由/宿主工具中转/宿主服务）
          │  OUP（JSON-RPC 2.0，stdio）
          ▼
       octos 内核（子进程；鸿蒙上在进程内；iOS 没有）
          ├─ 系统 Agent（一个会话）
          └─ 应用 Agent（每个应用×每个账号一个 peer 会话）
          │
          ▼  远端模型 provider（用户在 AI providers 应用里选、填 key）
```

- 一个设备一个 Shell 进程，一个 octos 内核，「每个 Agent 都是这个内核中的一个会话」（`OS:README.zh-CN.md:39`、`:327`）。
- 应用：原生应用是 Shell 进程里的 Makepad 模块；脚本应用（OctoScript 包：manifest + Splash 界面 + `tools.json`）在 Shell 进程里的 Card runner 中，每实例一个脚本 VM（`OS:README.zh-CN.md:27-29`、`:331`）。
- **octos** 是独立仓库 `octos-org/octos`：自述「An embeddable AI agent harness kernel, written in Rust」，提供执行循环、上下文、记忆、工具、技能、工作流、多 agent 协调，对外暴露 OUP（octos-README 第 15-24 行，取自 GitHub API `repos/octos-org/octos/readme`）。注意它的 GitHub 仓库描述却是「Octos - Agentic Operating Systems」——**「kernel」「OS」在这套生态里是比喻用法**，不是操作系统内核。
- 推理位置：远端 provider（OpenAI 兼容等，经 octos 的 `octos-llm`），key 留在 Shell（macOS 钥匙串或 Shell 数据目录的文件），「永远不会到达应用」（`OS:README.zh-CN.md:83`）。没有端侧模型。

### 2.3 权限 / 安全模型（这是它最扎实的部分）

- **工具声明**：`tools.json` 每个工具带 `risk`（`read` / `act` / `destructive`）、`confirm`（`host` 用 Shell 面板，`app` 用应用自己的面板）、`shareable`（`OS:README.zh-CN.md:253`）。
- **中转**：每次 `peer/tool/call` 先查调用方授权、按 schema 校验参数、扣预算（默认每轮 32 次、每天 1000 次），结果也按 schema 检查（`OS:README.zh-CN.md:301`）。
- **审批路由**固定顺序：外部客户端不归 Shell → 开发者模式 → `confirm: app` → `auto_approvable:false`/结果未知 必问人 → 常设规则 → 面板（`OS:crates/shell/src/approvals/router.rs:1-24`）。其中一条很关键：**常设规则对「由外来内容触发的回合」默认不生效**（`router.rs:18-19`，原文 "skip runs started by incoming content unless a rule opts in"）。
- 「系统 Agent 永远不能批准工具调用，只有用户可以」（`OS:README.zh-CN.md:96`）；10 分钟无人应答 → 拒绝，「绝不批准」（`router.rs:26-33`）。
- 发邮件不走路由：必须在宿主自己的审阅界面上确认确切内容，手机上要亲手触摸，开发者模式也跳不过（`OS:README.zh-CN.md:302`）。
- **审计**：`logs/approvals-audit.jsonl` 与 `logs/tool-calls.jsonl`，只追加、0600，记**参数摘要而非参数本身**（`OS:crates/shell/src/approvals/audit.rs:1-18`）。没有撤销语义。
- **进程沙箱**只覆盖「进程应用」：macOS Seatbelt、Linux Landlock + seccomp（含拒绝异构 ABI 的系统调用）、Windows 未做（`OS:crates/shell/src/sandbox/mod.rs:11-15`，`linux.rs:1-40`）。但目前进程应用只有 Terminal 和 Task，且「发布包还不附带它们的二进制，所以发布包里 Terminal 运行在 Shell 内」（`OS:README.zh-CN.md:84`）。子进程环境变量白名单、清除 `*_API_KEY`/`*_TOKEN`（`sandbox/mod.rs:40-45`）。
- 结论：**OctoSense 的隔离主要是「语义隔离」（会话、工具白名单、路由、账号文件夹 jail），不是「OS 隔离」**。绝大多数应用和全部 agent 跟 Shell 同进程/同内核进程。

### 2.4 能力扩展机制：不是 MCP

- 应用对外是 `host.request(...)`（脚本应用）、`OctosPeer` + `serve_tools`（原生应用），agent 侧是 octos 的 peer 工具；协议是自家 OUP（`OS:README.zh-CN.md:22`、`:216-220`）。
- 全仓 `.rs` 里没有 MCP 实现；MCP 只在文档里作为「MCP-shaped 词表」的比喻出现（`OS:apps/appcard/docs/prototype-semantic-plan/blocks.json:3`），以及 octos 内核本身能执行 MCP 工具但对应用 agent 关掉（`OS:docs/adr/0003-shared-octos-client-access.md:74`；octos-README 第 249 行）。

### 2.5 卡片：和擎的 FACE 几乎同一个想法

- glance 卡片要么是 L0 卡片（「只有声明：数据由宿主填入，没有表达式，也没有调用」），要么是 Splash 脚本（`OS:README.zh-CN.md:32`）。
- 活动页的 **no-facts** 规则：「模型只写布局与数据绑定，不编造天气、价格等事实。真实数据在渲染时由 sys.* helper 获取」（[活动页] FAQ「什么是 no-facts？」）。
- 「模型写的文字会标为 AI 撰写，且从不作为操作执行」（`OS:README.zh-CN.md:317`）。

### 2.6 成熟度

| 指标 | 数值 | 来源 |
|---|---|---|
| 仓库创建 | 2026-09-08（最早提交 2026-09-05「Initialize MakeOS from pinned Makepad WM」，由旧仓库并入） | GitHub API；`commits?page=1407` |
| 提交数 | ~1407（不到一个月） | GitHub API `Link: rel="last"` |
| 贡献者 | ymote 1202、guofoo 182，其余 3 人各 1 次 | `repos/.../contributors` |
| 近一周 | 9/28 以来 ≥100 次提交（API 单页上限） | `commits?since=2026-09-28` |
| Rust 代码 | 约 22 万行（shell 9.5 万、apps 7.9 万、toolbox 1.4 万、app-peers 1.1 万） | `find -name '*.rs' \| xargs cat \| wc -l` |
| 测试 | 约 2221 个 `#[test]`/`#[tokio::test]` | grep 统计 |
| CI | desktop / phone / apps / rom / release-desktop 五个工作流；ROM 镜像构建不在 CI | `OS:.github/workflows/`，`OS:README.zh-CN.md:424-433` |
| Stars / forks | 2 / 3；组织内仓库都在 0–5 星 | GitHub API |
| octos（上游内核） | 1041 星、91 fork，创建于 2026-03-15，ymote 2013 次提交为第一贡献者 | GitHub API |
| AI 参与 | 快照内 98 条提交带 `Co-Authored-By: Claude Opus 5.5`；仓库有 AGENTS.md/CLAUDE.md/GEMINI.md | `git log` |
| License | Apache-2.0 | `OS:LICENSE`，`OS:README.zh-CN.md:448` |

判断：**是真能跑的代码，不是 PPT**（大量测试、真实 Android/ROM 构建脚本、沙箱实现细致）。但它是**一个人主导、AI 高速产出**的项目：一个月 1400 次提交、ADR 0004 一篇 108 KB、README 多次重写；外部采用度几乎为零（2 星）。活动本身是它获取外部开发者的主要渠道。

### 2.7 团队与生态

- 组织 `OctoSense-org` 13 个仓库，全部创建于 2026-07 至 09 月（GitHub API `orgs/OctoSense-org/repos`）：OctoScript（DSL）、三套渲染后端（Makepad / Android 原生 / 鸿蒙 ArkUI）、App Hub（签名目录 + 商店）、Makepad fork 等。
- 核心依赖：Makepad（Rust UI 框架）、octos、Rinx（`hagency-org`，Matrix 聊天客户端，基于 Robrix）（`OS:README.zh-CN.md:110-116`）。
- 生态宣传口径是「整条 Agentic 技术栈都用 Rust 写成」，依托 GOSIM 社区与 MiniMax/Kimi 的资源（[活动页] 04、05 节）。

---

## 3. 与擎逐维度对比

| 维度 | OctoSense | 擎 Qing |
|---|---|---|
| 层次 | 应用层 Shell（Launcher），跑在 macOS/Android/鸿蒙之上；ROM 是 LineageOS + 特权桥（`OS:README.zh-CN.md:5,9-13`） | Linux 内核之上整个用户态：`qing-init` 是 PID 1，无发行版、无 shell（`Qing:README.md:3,9`） |
| 目标硬件 | 手机（OnePlus 6）、桌面 Mac | 嵌入式/可穿戴，arm64 UNO Q，SoC + STM32 MCU（`Qing:docs/ARCHITECTURE.md:22`、`Qing:README.md:103`） |
| 主交互 | 触屏 GUI：启动器、窗口、glance 卡片、聊天面板 | 灯环 + 语音为默认，小屏可选，手机局域网控制台（`Qing:docs/ARCHITECTURE.md:35,109-111`） |
| 语言 | Rust（Makepad）+ Java（Android 桥）+ Python 工具 | 纯 Rust，静态链接，不依赖发行版（`Qing:docs/ARCHITECTURE.md:188`） |
| Agent 运行时 | 外部 octos 内核，系统 agent + 每应用每账号一个 peer 会话 | 自研 `qing-core`：感官→大脑→守门人→手（`Qing:docs/ARCHITECTURE.md:37-49`） |
| agent 分类 | 系统 Agent / 应用 Agent / 外部客户端（受限 token） | 系统 agent / 装的 agent / 外部 agent（`Qing:docs/ARCHITECTURE.md:130-143`） |
| 推理位置 | 远端 provider；iOS 无内核 | 远端为主，假模型兜底；音频不出门（`Qing:docs/ARCHITECTURE.md:164-167`） |
| 端侧感知 | 只有邮件事件；无语音、无传感器 | sherpa-onnx 唤醒/VAD/ASR/TTS 端侧，MCU 的按键/距离，外设 `POST /api/event`（`Qing:README.md:44-54,66,103`） |
| 能力扩展协议 | 自家 OUP + `host.request` + `tools.json`；**非 MCP** | **MCP**（stdio）+ `_meta.qing`（risk/preview）+ `qing/undo`（`Qing:docs/ARCHITECTURE.md:62-66`） |
| 隔离粒度 | 应用多数与 Shell 同进程；agent 全在一个内核进程；只有 Terminal/Task 有 OS 沙箱（Seatbelt/Landlock+seccomp） | 每能力一个进程、独立 uid、cgroup、无网的进 netns；感官进程也隔离（`Qing:docs/ARCHITECTURE.md:51-58`） |
| 风险分档 | `read` / `act` / `destructive` + `confirm: host/app` + `auto_approvable` | 本地可逆 / 远端可逆 / 不可逆（`Qing:docs/ARCHITECTURE.md:68-78`） |
| 谁能批准 | 只有人；超时拒绝；常设规则；开发者模式可全批 | 只有守门人走人；超时不做；不可逆无常设权限（`Qing:docs/ARCHITECTURE.md:76-78`） |
| 最强确认 | 发邮件需在宿主审阅界面「亲手触摸」 | 不可逆必须按**实体键**，「嘴上说好不算」（`Qing:README.md:54`） |
| 记录 | 两个只追加 JSONL，记参数摘要；**无撤销** | SQLite 账本只追加，`actor/on_behalf_of/confirmed_by/effect`，**有撤销**（`Qing:docs/ARCHITECTURE.md:80-86`） |
| UI 契约 | L0 声明式卡 / Splash 脚本卡；no-facts | 「App 只能说不能画」，结构化卡（`Qing:docs/FACE.md:1-15`） |
| 事件驱动 | 邮件新信触发应用 agent | tick/near/notice/mute，节奏与推卡预算（`Qing:docs/ARCHITECTURE.md:152-162`） |
| 预算 | 工具调用每轮 32 / 每天 1000 | 模型 token 按主体每日额度（`Qing:docs/ARCHITECTURE.md:159`） |
| 升级 | ROM OTA（特权 agent 内含 updater，`OS:rom/README.md` Layout 表） | A/B 槽 + 三次机会 + 20 秒算成功（`Qing:README.md:80`） |
| 应用分发 | App Hub 签名目录 + 准入预检 + 商店 | `qing app check` / `app new`，无商店（`Qing:README.md:118-119`） |
| 规模 | ~22 万行 Rust，2 名主要贡献者 | ~1.5 万行 Rust（`crates/ apps/`，`wc -l`） |
| 成熟度标志 | 真机（OnePlus 6 / Mac）跑过 | QEMU 全链路验收，上板待硬件（`Qing:docs/ARCHITECTURE.md:206-208`） |

## 4. 真正相似点

1. **治理模型同构**：人是根主体；系统 agent 代表人；应用/领域 agent 权限是子集；只有人能批准；agent 只能通过一个守门点调用工具。OctoSense 的「审批路由 + 中转」≈ 擎的「守门人」。
2. **风险由能力自己声明、系统强制执行**：`tools.json` 的 `risk` ≈ `ToolSpec.risk`；都把「最危险的那一档」从常设规则中摘出来、每次问人。
3. **最危险动作要求「物理在场」**：它是邮件发送的「亲手触摸」，我们是实体键。两边都独立得出「口头/模型给的同意不算」。
4. **App 只能声明、不能画**：L0 卡 + no-facts 与 FACE.md 的「界面是状态的投影」是同一个判断。
5. **只追加的记录、key 不给应用、超时即拒绝**。

这些相似是**思路上的趋同**，不是代码或协议上的兼容：两边没有任何可互操作的接口（我们是 MCP，它是 OUP）。

## 5. 本质差异

1. **层次不同**：擎就是那台设备的操作系统（PID 1 起），OctoSense 是寄生在别人 OS 上的 Launcher。它的 ROM 才接近「系统层」，但也是在 LineageOS 上加特权 APK，不是重写用户态。
2. **隔离信任模型不同**：擎假设能力进程可能是坏的，用 uid/cgroup/netns 关住；OctoSense 假设应用是经 App Hub 审过的脚本，用 VM、jail 和路由关住，agent 全在一个进程里。对可穿戴设备上接第三方 MCP 服务这种场景，擎的模型更硬；对「一个用户装几十个商店应用」，OctoSense 的轻量更划算（它专门写了「为什么省内存」，`OS:README.zh-CN.md:325-332`）。
3. **交互形态不同**：它是屏幕优先（启动器、卡片、聊天面板），我们是无屏优先（灯、声音、按键）。它的「Sense」没有感官；我们有端侧语音和 MCU。
4. **撤销**：擎的账本有 `effect` 和 `undo_of`，「你刚才做了什么 / 撤销」是一等功能；OctoSense 的审计只是事后追溯。
5. **规模与组织方式**：它约是擎的 15 倍代码量，跨三个产品、五六个外部仓库（Makepad fork、OctoScript、App Hub、octos、Rinx），依赖面和维护负担都大得多。

## 6. 可借鉴

按投入产出排序，前三条建议直接进 backlog：

1. **「外来内容触发的回合，常设权限默认不生效」**（`router.rs:18-19`）。擎已经有 `POST /api/event`（门口摄像头）、装的 agent 订阅 `notice`/`near`（`Qing:docs/ARCHITECTURE.md:160-161`），这正是提示注入的入口。现在一个 B 键给出的常设授权，对「门口摄像头事件驱动的 agent 回合」也一样生效。建议守门人看回合的**起因**：事件起的回合，远端可逆也要重新问，或者只认显式勾选「事件也算」的授权。
2. **no-facts 写成硬规矩**：卡和 `spoken` 里的数字、价格、时间只能来自能力返回的 `structuredContent`，模型只负责措辞和挑字段。我们的天气念数（`Qing:README.md:90`）现在是能力自己拼的，没问题；但真模型接进来后，「最便宜的两班」这类回答会是模型复述，值得在大脑里加一道「念出来的数字必须在工具结果里出现过」的检查。
3. **审计记参数摘要 + `outcome_unknown` 必问人**：账本现在存完整参数（含消息内容）。可穿戴设备的状态盘还没加密（`Qing:README.md:84`），存摘要 + 可选明文是更稳的默认。另外，「上次调用结果未知（超时/崩溃）时，重试一律问人」可以直接搬到守门人。
4. **子进程环境变量白名单 + 名字像密钥的一律剔除**（`sandbox/mod.rs:40-45`）。擎能力的 `env` 走 `[[capability]]`，核心不碰（`Qing:README.md:93`），但值得核一下 `QING_MODEL_KEY` 有没有漏进能力进程。
5. **seccomp 拒绝异构 ABI**（`linux.rs:31-34`）：上 arm64 板后，AArch32 系统调用是一个可绕过规则的口子。擎目前靠 uid/cgroup/netns，没有 seccomp，可以作为 M4 的一项。
6. **一个 agent 两条通道**（系统 agent 的通道和人的通道并行、互相只读可见，`OS:README.zh-CN.md:195-198`）：多 agent 时人插话不用排队，和擎「人在说话时推卡攒着」的节奏规则可以合起来设计。

## 7. 风险 / 竞争关系

- **直接竞争：弱**。它要做手机/桌面的 Agent Launcher，我们要做无屏可穿戴/嵌入式的整机 OS，目标用户和硬件几乎不重叠。
- **叙事竞争：中**。两边都在用「Agent OS」「kernel」「Rust 全栈」。octos 仓库自称「Agentic Operating Systems」、千星级，又有 GOSIM 的社区渠道，在中文 Rust/agent 圈的心智占位会比擎强。对外讲擎时要**主动划清**：我们说的 OS 是 PID 1 的那种；他们说的 kernel 是 agent harness。
- **要警惕的模式**：
  - 一个月 1400 次提交、AI 合著、ADR 动辄上百 KB，文档反复重写：速度很快，但架构和对外口径漂移也快（活动页命题中途转到 Rinx、跨平台说法前后不一就是例子）。擎也是 AI 协作开发，同样的风险在我们自己身上（见第 9 节）。
  - 把「愿景」写进名字（Sense），实际能力跟不上，会被懂行的人一眼看穿。
- **潜在合作而非竞争**：octos 通过 OUP 让「其他操作系统接一个应用」（octos-README 第 100-102 行）。擎以后如果要支持「手机端 agent ↔ 设备端 agent」，OUP 和我们规划中「外部 agent 只能问」的边界（`Qing:docs/ARCHITECTURE.md:143`）可以对上。这条值得留作选项，现在不必动。

## 8. 对我们的建议

1. **这一届不参加，也参加不了**：报名 9/23 已截止，初赛 10/4 已截止，今天 10/5（[活动页] 07 节）。即使时间来得及，赛题是在 Rinx 小程序宿主里做 Agentic 小程序；擎拿去参赛，等于为了凑命题去写一个别人生态里的聊天小程序，和我们的路线无关。「大章鱼」档允许改 ROM，但那是 OnePlus 6 的 LineageOS，也不是我们的板子。
2. **可以做的是 10/17 GOSIM 深圳**：前三名在现场展示，会上大概率有这个生态的核心人员。如果 dragon 本来就去，带一台跑擎的 UNO Q（或者 QEMU + 手机控制台）去聊，比参赛更对口。官网没有公布会议本身的 CFP 信息，这点要另查，本文不下结论。
3. **下一届如果命题变成「设备 / 端侧 / 硬件」再考虑**。到时的判断标准有两条：赛题能不能在擎上完成，交付是 Apache 2.0 会不会和我们的许可冲突（擎目前的许可证本文没有核对）。
4. **把第 6 节前三条（事件起因不继承常设权限、no-facts 检查、审计参数摘要 / outcome_unknown）开 issue**，它们修的是擎真实存在的缺口，不需要等任何外部事件。

## 9. 顺带发现：擎自己文档里的不一致

直接指出，建议顺手修：

| 位置 | 问题 |
|---|---|
| `Qing:docs/ARCHITECTURE.md:20` 说「Buildroot 配置」 | 同文件 `:26` 和 `Qing:README.md:20` 说的是 `allnoconfig` + 自己的 `kernel.config`，没有 Buildroot |
| `Qing:docs/ARCHITECTURE.md:18` 底座列了「加密存储」 | `Qing:README.md:84`：「加密还没做」 |
| `Qing:docs/ARCHITECTURE.md:27,29,194` 内核 2.6 MB、镜像 6 MB、initramfs 3.5 MB | `Qing:README.md:9`：内核 3.2 MB、initramfs 14 MB。数字过期 |
| `Qing:docs/ARCHITECTURE.md:3`「没有桌面、没有应用」 | 同文件 `:113-128` 和 `docs/APP.md` 整篇在讲「在擎上开发一个 app」。应改为「没有传统意义上会被打开的应用」之类 |
| `Qing:docs/ARCHITECTURE.md:167`「第一个实现是 OpenAI 兼容接口」 | `Qing:README.md:150` 已有 `backend = "anthropic"`，表述落后 |

这几处和 OctoSense 被我指出的问题性质一样：快速迭代里文档跟不上代码。对外介绍擎之前应该先清一遍。
