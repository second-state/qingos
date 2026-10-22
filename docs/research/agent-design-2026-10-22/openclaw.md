# OpenClaw 代码级调研（2026-10-22）

来源：仓库 `openclaw/openclaw` 浅克隆，main 的 `afecea8`（2026-10-21）。下文的路径都相对仓库根目录。
文档同时在 docs.openclaw.ai 上（路径去掉 `docs/` 和 `.md` 就是网址）。旧版本用 `gh api ...?ref=v2026.4.29` 读。
没有运行或构建下载的代码。标「二手」的是博客或新闻。标「未核到」的没有在一手来源里核实。

## 0. 先说一个大变化

- OpenClaw **已经不依赖 Pi 的 agent 包了**。`docs/agent-runtime-architecture.md`：「No external agent framework packages remain」。
  agent 循环在 `packages/agent-core/`（`@openclaw/agent-core`，private）。只剩 `@earendil-works/pi-tui` 一个依赖。
  `THIRD_PARTY_NOTICES.md`：「Portions of OpenClaw were adapted from Pi / pi-mono」。
- **心跳（heartbeat）已经退役**。`docs/gateway/heartbeat.md` 现在是迁移页：doctor 把心跳转成普通的定时任务（automation job）。
- 所以第 2、5 节分「以前」和「现在」两部分写。

## 1. 记忆

### 1.1 文件布局（工作区，默认 `~/.openclaw/workspace`）

来源：`docs/concepts/memory.md`、`docs/concepts/agent-workspace.md`。

| 文件 | 内容 | 进提示词的方式 |
|---|---|---|
| `AGENTS.md` | 操作规则 | 每个会话开头都加载 |
| `SOUL.md` | 人格、语气、边界 | 每个会话都加载 |
| `IDENTITY.md` | 名字、风格、emoji；第一次开机的仪式里写 | 每个会话都加载 |
| `USER.md`（可选） | 用户的偏好，写成祈使句指令，带 `observed` 日期和 `active / superseded` | 每个会话都加载，单独 4000 字符上限 |
| `MEMORY.md` | 长期事实和决定，要短 | 只在私聊主会话加载；群聊、cron、子 agent 不加载 |
| `memory/YYYY-MM-DD[-slug].md` | 每天的笔记 | **不常驻**；`/new`、`/reset` 时读今天和昨天；平时靠检索 |
| `DREAMS.md` | 后台整理的日记，给人看 | 不加载 |
| `BOOT.md`、`BOOTSTRAP.md` | 开机清单、第一次开机仪式 | 按钩子或只一次 |

- `USER.md` 的格式见 `docs/reference/templates/USER.md`：每条前面一行 `<!-- observed: YYYY-MM-DD | status: active -->`。
  偏好变了，旧的标 `superseded`，在原处重写，「Never append a contradictory active directive」。
- 大小：单个文件 `bootstrapMaxChars` 默认 20000 字符，所有文件合计 `bootstrapTotalMaxChars` 默认 60000（`docs/concepts/system-prompt.md`）。
  超了只截断注入的那份，磁盘上的文件不动。`openclaw doctor` 和 `/context` 报告截断。

### 1.2 谁写

- **agent 自己用工具写**。工具有三个：`memory_search`、`memory_get`、`intent`（`docs/concepts/memory.md`「Memory tools」）。写文件用普通的 `write`。
- **压缩前自动冲刷（memory flush）**：压缩前跑一个静默回合，提醒 agent 把要紧的事写进当天笔记。默认开，
  `agents.defaults.compaction.memoryFlush.enabled`。冲刷时 `write` 只能追加到当天笔记，整段重复的内容被拒绝。可以给这一回合单独配本地小模型（`memoryFlush.model`）。
- **会话结束时的钩子**：`session-memory` 钩子在 `/new`、`/reset` 或每天、空闲自动重置时，把最后 15 条消息存成 `memory/YYYY-MM-DD-HHMM.md`（`docs/automation/hooks/bundled-hooks.md`）。
- **做梦（dreaming）**：后台整理，默认开，cron `0 3 * * *`（`docs/concepts/dreaming.md`）。三个阶段 light → REM → deep，**只有 deep 写 `MEMORY.md`**。
  deep 打分的权重：相关 0.30、次数 0.24、不同查询 0.15、新近 0.15、跨天重复 0.10、概念 0.06；还要过 `minScore`、`minRecallCount`、`minUniqueQueries` 三个门。
  晋升的条目带 `<!-- trigger: ... -->` 和 `<!-- importance: 1-10 -->`。每条摘录最多 160 token（`docs/reference/memory-config.md`）。
  文档自己引了 sleep-time compute（arXiv:2504.13171）和 Generative Agents（arXiv:2304.03442）。

### 1.3 索引和检索（`extensions/memory-core/`）

- 分块：400 token，重叠 80（`docs/concepts/memory-builtin.md`）。标题块并到下一块。
- 存储：每个 agent 一个 SQLite（`~/.openclaw/agents/<agentId>/agent/openclaw-agent.sqlite`）。关键词用 FTS5（BM25，分词 `unicode61` 或 `trigram`），
  向量用 sqlite-vec，没有它就在进程里算余弦。文件改了 1.5 秒后增量重建。
- 嵌入：默认 OpenAI `text-embedding-3-small`；还有 Gemini、Voyage、Mistral、Bedrock、Ollama、本地 llama.cpp（embeddinggemma-300m，约 0.3 GB）等。
  `provider: "none"` 是只用关键词。
- 混合排序，默认值在 `src/agents/memory-search.ts:121-128`：
  ```ts
  vectorWeight: 0.7, textWeight: 0.3, candidateMultiplier: 4,
  mmr: { enabled: true, lambda: 0.7 },
  temporalDecay: { enabled: true, halfLifeDays: 30 },
  ```
  公式：`hybrid relevance × recency decay × importance`，再做 MMR（Jaccard，`extensions/memory-core/src/memory/mmr.ts`）。
  衰减 `score * exp(-(ln2/halfLifeDays) * age)`（`temporal-decay.ts:28`）。**只有带日期的笔记衰减**，`MEMORY.md`、`USER.md` 常青。
  `maxResults` 6，`minScore` 0.35（在衰减之前比）。
- **规则触发召回**：用户这句话和条目上的 trigger 短语比对，强匹配最多注入 3 条，不调模型。只认 `MEMORY.md`、`USER.md` 里可信的条目（`docs/concepts/memory-search.md`）。
- **Active Memory**：一个阻塞的召回子 agent，只在「问过去的事」而且规则召回没命中时才跑（`docs/concepts/active-memory.md`）。

### 1.4 遗忘和过期

- **没有自动删除**。「遗忘」靠三件事：带日期笔记的 30 天半衰期（只降排名，不删）；`MEMORY.md` 截断时 doctor 提示人去挪；做梦时合并或取代（supersede）旧条目。
- 手动：`openclaw memory forget --session <id>` 按会话血缘删，`--dry-run` 先看（`docs/concepts/memory-provenance.md`）。文档说清楚了不覆盖手写笔记和 agent 直接改的文件。
- **standing intent**（事件触发的「到时候提醒我」）有过期：冷却 24 小时、最多触发 3 次、90 天过期（`docs/concepts/standing-intents.md`）。按时间的提醒走 cron。
- 学到的技能 30 天没人用就归档（`docs/tools/skill-workshop.md`）。

### 1.5 来源和信任（新加的，比较重要）

`docs/concepts/memory-architecture.md`：每块记忆在 SQLite 列里带来源类别 `owner / agent / untrusted / system`、会话种类、观察时间、取代键。模型改不了这些列。
- cron、心跳、子 agent 的会话**不产生**可晋升的记忆。文档原话说生产环境审计发现自动记下的记忆大多是「restatements of runtime instructions, heartbeat noise, and recall feedback loops」。
- 从记忆注入的内容打标，不会再被当新记忆抽一遍（防回环）。
- 回合污染：工具结果来自网络（网页、搜索）之后，这一回合后面的输出都算 `untrusted`，下一句用户的话才清掉（`packages/agent-core/src/turn-taint.ts`）。缺口：没声明的工具（读本地文件）不算。

## 2. 主动行为

### 2.1 以前：心跳（到 2026.10.5 为止）

来源：`gh api` 读 `docs/gateway/heartbeat.md@v2026.4.29`。
- 默认每 30 分钟（Anthropic OAuth 时 1 小时）在主会话跑一回合。提示词：读 `HEARTBEAT.md`，严格照做，「Do not infer or repeat old tasks from prior chats」，没事回 `HEARTBEAT_OK`。
- 防打扰：`HEARTBEAT_OK` 在开头或结尾，剩下的字不超过 `ackMaxChars`（300）就整条丢掉；`HEARTBEAT.md` 只有空行和标题就不跑（`empty-heartbeat-file`）；
  `activeHours` 时段外不跑；cron 在忙就推迟；默认投递目标 `target: "none"`；`directPolicy` 能挡私信。

### 2.2 现在：都是定时任务

- 心跳由 doctor 转成普通 job（`docs/gateway/heartbeat.md`、`docs/automation/cron-jobs.md`）。第一次配置建一个「Proactive check」任务，每 30 分钟，等空闲才跑，投给主人私信。
- 迁移提示里承认：心跳专有的**去重和「没有路由就跳过」被拿掉了**，重复的更新会被投出去。这是一个退步，要人自己看投递设置。
- 每个 job 有 `scratch`（私有上下文，256 KiB 上限）、`record_result`（`no_change / progress / done / blocked / needs_attention`）、`NO_REPLY` 表示不说话、
  `activeHours`、`idleOnly`、`pacing`（模型提下次什么时候查，在上下限之间）、条件脚本触发（`docs/automation/cron-jobs/payloads.md`、`schedules.md`）。
- 无人值守的回合规定：最后一句必须是结果，不许问人；没事就 `NO_REPLY`。
- 钩子（hooks）：`command:new/reset/stop`、`session:compact:before/after`、`agent:bootstrap`、`gateway:startup`、`message:received` 等（`docs/automation/hooks/event-types.md`）。
  内部钩子是可信代码，跑在网关进程里，没有沙箱。

## 3. 会话

- 键：`agent:<agentId>:main` 是主会话（`docs/concepts/main-session.md`）。`session.dmScope` 默认 `main`（所有私信共用一个会话），可选 `per-peer`、`per-channel-peer`、`per-account-channel-peer`；
  线程另加 `:thread:<rootTs>`（`docs/concepts/session.md`）。文档警告：多人能发消息时不隔离，Alice 的私信 Bob 看得到。
- 持久化：会话行和记录在 agent 的 SQLite 里（以前是 Pi 的 JSONL 文件，`SessionManager.open(sessionFile)`）。
- 重置：默认 `none`；可选每天（`atHour` 默认 4 点）或空闲（`idleMinutes`）。心跳、cron 不算活动。
- 压缩：默认 `safeguard` 模式，摘要有质量检查；摘要输入最多 16 万字符，新消息占一半，用户的旧消息占四分之一（`docs/concepts/compaction.md`）。工具调用和结果成对不拆。
- 修剪（pruning）：只修旧的工具结果，不改对话。直连 Anthropic 时交给服务端的 context editing，保留最近 3 个工具（`docs/concepts/session-pruning.md`）。

## 4. 技能

- 格式：目录里一个 `SKILL.md`，YAML 头至少 `name`、`description`，遵循 AgentSkills 规范（agentskills.io）。正文里 `{baseDir}` 指技能目录（`docs/tools/skills.md`）。
- 加载顺序（高到低）：`<workspace>/skills` → `<workspace>/.agents/skills` → `~/.agents/skills` → `~/.openclaw/skills` → workshop → 内置 → `extraDirs` 和插件。
- 门槛：`metadata.openclaw.requires` 里 `bins`、`anyBins`、`env`、`config`，安装说明可带 `os`。加载时在主机上检查，不合格的不进列表。
- 进提示词：只放一个 `<available_skills>` XML 列表（每个技能约 97 字符加名字、描述、位置）。超了 `maxSkillsPromptChars` 先丢描述。正文要用时才读。
- 快照：会话开始时取一次技能快照；文件变了，下一回合生效；每 30 分钟兜底重扫。
- ClawHub：`openclaw skills install @owner/<slug>`、`update --all`。只跟踪 ClawHub 装的（`.clawhub/lock.json`、`origin.json`）；git 和本地的要重装。
  `skills verify` 拿 ClawHub 的信任信封，页面显示 VirusTotal、ClawScan、静态分析的结果。`security.installPolicy` 能挂一个本地策略命令拦安装。
- Skill Workshop：agent 自己写「学到的技能」，改之前留旧版，可撤销，30 天不用归档。

## 5. 和 Pi 的关系

**以前**（`src/agents/pi-embedded-runner/run/attempt.ts@v2026.4.29`）：依赖 `@mariozechner/pi-agent-core`、`pi-ai`、`pi-coding-agent`、`pi-tui` 0.70.6。
用的 API：`createAgentSession({ tools, customTools, sessionManager, settingsManager, resourceLoader })`、`SessionManager.open(file)`、`DefaultResourceLoader`、`session.prompt()`、事件订阅。
OpenClaw 甚至直接改 SessionManager 的私有字段（`fileEntries`、`_rewriteFile()`）。2026.5.22 关掉了 Pi 自己的重试，因为和 OpenClaw 的换模型重试叠在一起会重放失败的工具调用（`CHANGELOG/2026.5.22.md:255`）。

**OpenClaw 在 Pi 的循环外面加的**：网关和二十多个聊天渠道；会话路由和键；技能门槛和快照；记忆插件；压缩保护和冲刷；工具策略、沙箱、执行审批；模型换备（failover）；
cron；子 agent；转向（steering，`agent-loop-steering.ts`）；重复工具报错的守卫（`repetition-guard.ts`）；回合污染。

**现在**：循环搬进 `packages/agent-core/src/agent-loop.ts`（约 1200 行），运行时 id `pi` 只是 `openclaw` 的别名。从什么版本开始搬的：未核到。

## 6. 升级

- OpenClaw 自己：npm 渠道 `stable / extended-stable / beta / dev`（`docs/install/development-channels.md`）。`update.checkOnStart` 提示，`update.auto.enabled` 才自动装，
  代码里要 `=== true`（`src/infra/update-startup.ts:275`），所以**默认不自动装**。升级前留住老运行时，失败回滚；SQLite 做 `quick_check`（`docs/install/updating.md`）。
  原则写在文档里：「Updates always work」「Installed updater runs first, can't be patched」，即老的升级器不能被新包修，修复只能靠新包里的标记。
- 配置迁移：`openclaw doctor --fix`。先套已知迁移，再删不认识的键；每个插件的修复在私有副本上跑，失败就保留之前的配置（`docs/gateway/doctor/config-migrations.md`）。
  `src/commands/doctor/shared/` 里有 79 个 `legacy-config*` 文件。容器的入口每次开机先跑 doctor。数据库有 schema 版本（共享 30，agent 31），不许降版本号，回退只能恢复备份。
- 工作区文件：`openclaw setup` 只补缺的，不覆盖。技能：`skills update`。做梦的旧 JSON 状态不再导入（要 doctor 迁移）。

## 7. 安全教训

| 事件 | 一手或较好的来源 | 设计上的原因 |
|---|---|---|
| CVE-2026-25253，一次点击远程执行，CVSS 8.8，2026.1.29 修 | GHSA-g8p2-7wf7-98mq（二手转述：thehackernews.com/2026/02/openclaw-bug-enables-one-click-remote.html） | 控制台网页从 URL 参数收 `gatewayUrl`，打开就连，带着网关 token。拿到 token 就能关沙箱、改工具策略。只听 localhost 也挡不住，因为是受害者的浏览器发起连接 |
| ClawHavoc：ClawHub 2857 个技能里 341 个恶意，335 个同一批，装 Atomic Stealer | Koi Security，二手：thehackernews.com/2026/02/researchers-find-341-malicious-clawhub.html | 技能能带脚本和「安装步骤」；注册表开放发布；技能在主机上执行 |
| 技能生态：91 天翻倍，前 10% 拿 46.93% 下载，三个扫描器在 38% 的技能上意见不同，灵敏度 21.67%–61.06% | arXiv:2609.17274 | 靠扫描清理不可靠 |
| 持久状态投毒：把能力、身份、知识（CIK）任一类投毒，攻击成功率从 24.6% 升到 64–74%；文件保护挡 97% 但也挡正常更新 | arXiv:2604.04759 | `SOUL.md`、`MEMORY.md`、技能都是 agent 自己能写的文件 |
| 提示词注入导致远程执行、工具链攻击、「上下文失忆」、供应链 | arXiv:2603.12644 | 「operating-system-level permissions」加自主 |
| 分片载荷进长期记忆，以后拼起来执行 | Palo Alto Networks 博客（二手）；MITRE ATLAS 报告 PR-26-00176-1 说记忆不分来源 | 记忆不按来源分开（后来加了 1.5 节的来源类别） |
| 公网暴露的网关：1 月底 Censys 约 2.1 万，3 月 31 日 63070 | 都是二手汇总（hunt.io、cyberdesserts 博客），数字口径不一，未核到一手 | 网关是常驻的网络服务；早期默认配置 |

OpenClaw 自己的立场（`SECURITY.md`）：
- 「one trusted operator」的个人助理模型，不是多租户。
- 单纯的提示词注入**不算漏洞**，除非越过了策略、认证、审批、沙箱的边界。
- 「attacker writes malicious content into `memory/*.md`, then `memory_search` returns it」明确不算漏洞：能写记忆文件就已经在信任边界里了。
- 插件在进程里跑，算可信代码。

能吸取的：信任边界画在「谁能写这个文件」上，而 agent 自己就能写，所以一次注入就能变成持久的。OpenClaw 后来用 SQLite 列记来源、回合污染、
cron 和心跳不产生记忆来补，但这些是补丁，文档自己承认覆盖不全。

## 来源

- 仓库：https://github.com/openclaw/openclaw （`afecea8`；旧版 tag `v2026.4.29`）
- 文档：https://docs.openclaw.ai/concepts/memory 、/concepts/memory-search 、/concepts/dreaming 、/concepts/memory-architecture 、/gateway/heartbeat 、/automation/cron-jobs 、/tools/skills 、/install/updating 、/gateway/doctor
- arXiv：https://arxiv.org/abs/2609.17274 、https://arxiv.org/abs/2604.04759 、https://arxiv.org/abs/2603.12644
- 二手：https://thehackernews.com/2026/02/openclaw-bug-enables-one-click-remote.html 、https://thehackernews.com/2026/02/researchers-find-341-malicious-clawhub.html 、
  https://www.paloaltonetworks.com/blog/?p=351578 、https://www.mitre.org/sites/default/files/2026-02/PR-26-00176-1-MITRE-ATLAS-OpenClaw-Investigation.pdf 、https://hunt.io/blog/cve-2026-25253-openclaw-ai-agent-exposure
