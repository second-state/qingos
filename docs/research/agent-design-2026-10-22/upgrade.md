# 系统 agent 怎样常升级、跟操作系统分开、安全、小

调研日期：2026-10-22。每条事实带链接。没核到原文的标「未核到」。

## 0. 结论先说

- 推荐 (d) 为主，(c) 为辅：一个小的、固定的循环留在运行时里；提示词、技能、记忆格式、模型路由都做成**签名的数据包**，单独升级；
  少数要跑代码的技能编成 wasm app，走已有的 app 通道。
- 不推荐把循环本身拆成单独升级的进程（b）。理由在第 3 节。
- 有一条反直觉的事实：真实项目里**改得最多的是循环代码，不是提示词**（第 1.6 节的 Codex 数字）。所以 (d) 能成立，前提是循环先收敛、变小。

## 1. 把常变的行为从代码里拿出来

### 1.1 Anthropic Agent Skills

- 一个技能是一个目录，核心是 `SKILL.md`，开头 YAML 写 `name` 和 `description`。
  https://www.anthropic.com/engineering/equipping-agents-for-the-real-world-with-agent-skills
- 分三级加载：开机只把每个技能的名字和描述放进系统提示词；觉得相关才读正文；正文引用的文件要用时才读。同上。
- 脚本可以直接执行，代码不进上下文。同上。
- 安全：恶意技能能让模型外传数据。建议只装可信来源，第三方的要审代码。同上。

### 1.2 agentskills.io 规范

https://agentskills.io/specification

- `name` 1–64 字符，小写、数字、短线，要和目录名一致。`description` 1–1024 字符，写「做什么、什么时候用」。
- 可选：`license`、`compatibility`（≤500 字符，写环境要求）、`metadata`（字符串到字符串，示例里放 `version`）、`allowed-tools`（实验性）。
- 预算：元数据约 100 token；正文建议 < 5000 token、< 500 行；资源按需读。
- 引用只深一层。有校验工具 `skills-ref validate`。
- 注意：规范**没有**版本字段、签名、兼容的宿主版本范围。这些要自己加在 `metadata` 里。

### 1.3 AGENTS.md

https://agents.md/

- 纯 Markdown，没有必填字段。离文件最近的那份优先。用户在对话里说的话优先于所有 AGENTS.md。
- 由 Linux 基金会下的 Agentic AI Foundation 管。页面称超过 6 万个开源项目在用。
- 对擎的意义：它是「给 agent 的说明」的事实标准，但它是给编码 agent 读仓库用的，不是运行时契约。

### 1.4 Claude Code 插件和钩子

- 插件清单 `plugin.json` 只有 `name` 必填。`version` 写了就把用户钉在这个版本，改了才更新。
  组件：skills、commands、agents、hooks、mcpServers、lspServers 等。
  https://code.claude.com/docs/en/plugins-reference
- 有 `claude plugin validate`；`experimental.evals` 指向插件自带的评测用例。同上。
- `${CLAUDE_PLUGIN_ROOT}` 随更新变，状态要写在 `${CLAUDE_PLUGIN_DATA}`，跨更新保留。同上。
  对擎：技能包的目录和它的数据目录要分开，升级只换前者。
- 钩子：`PreToolUse` 能用退出码 2 或 JSON 的 `permissionDecision`（allow / deny / ask / defer）拦工具调用。
  https://code.claude.com/docs/en/hooks
  对擎：这就是守门人的位置。守门人留在操作系统里，agent 升级碰不到它。

### 1.5 Pi 扩展、OpenClaw 技能

- Pi 扩展是 TS/JS 模块，能注册工具、命令、事件钩子、界面。文档原话说扩展和 Pi 进程有**同样的系统权限**，能读提示词、凭据、会话。
  https://github.com/badlogic/pi-mono/blob/main/packages/coding-agent/docs/extensions.md
  对擎：这正是 ADR 0010 不要的东西。代码扩展必须进沙箱（wasm）。
- OpenClaw 技能按 AgentSkills 规范写。同名技能按来源排优先级（工作区 > 项目 > 个人 > 托管 > agent 自学 > 自带 > 插件）。
  `metadata.openclaw.requires` 按二进制、环境变量、配置、操作系统决定技能能不能用。
  `openclaw skills verify` 校验「信任封套」，失败非零退出。每个技能在提示词里约 24 token 起，总量有上限，超了先砍描述，砍掉的还能用 `skills_search` 找。
  https://docs.openclaw.ai/tools/skills
  对擎：「按设备能力决定技能能不能用」和「提示词里技能清单有总预算」两条可以直接借。

### 1.6 实际上哪部分改得最多

- Claude Code：GitHub 上最近 100 个发布从 2026-06-24 到 2026-10-21，约四个月，接近每天一个。
  （`gh api repos/anthropics/claude-code/releases`，本次查询。）
- OpenAI Codex：2026-09-22 到 10-22 的提交 ≥ 1000 个（接口分页到 1000 截断）。其中动 `codex-rs/prompts/` 的 19 个，
  动 `codex-rs/models-manager/` 的 14 个，动 `codex-rs/core/` 的 561 个。（`gh api repos/openai/codex/commits?path=…`，本次查询。）
- Codex 的提示词按模型分文件：`gpt_5_codex_prompt.md`、`gpt-5.2-codex_prompt.md` 等，在 `codex-rs/core/` 下。
  https://github.com/openai/codex/tree/main/codex-rs/core
- 解读：在快速迭代的编码 agent 里，**循环和工具代码的改动量远大于提示词**；提示词跟模型版本绑定，换模型时一起改。
  这是从提交数推出来的，没有项目官方说过「哪部分改得最多」——未核到官方说法。
- 对擎：设备 agent 的工具少、任务窄，循环可以比编码 agent 小得多。但不能假设「只改提示词就够」。

## 2. 跟操作系统分开升级的模块：别人怎么做

### 2.1 Android Mainline / APEX

- Mainline 把选中的系统组件做成模块，经 Google Play 系统更新或厂商 OTA 下发。
  https://source.android.com/docs/core/ota/modular-system
- 契约：模块更新**不加新 API**；只用 CTS 保证的 SDK 和 System API；模块之间只走稳定 C API 或稳定 AIDL。同上。
- 一批模块作为整体应用：要么全更新，要么全不更新。同上。
- APEX：zip 里有 `apex_manifest.json`（名字、版本）、`apex_payload.img`（ext4）、公钥。
  载荷由 dm-verity 保护；载荷的 vbmeta 和整个包用**两把不同的钥匙**签。更新包版本号要 ≥ 内置的。装在 /data，**重启后生效**。
  `apexd` 开机早期验证、挂载到 `/apex/<名>@<版本>`。
  https://source.android.com/docs/core/ota/apex
- 退回：apexd 把「回到重启前的活动会话」叫 revert，跟 RollbackManager 的降级分开。
  https://android.googlesource.com/platform/system/apex/+/ca852e34%5E%21
  不在文件系统检查点模式下就不装 APEX，因为那时 /data 的改动退不回去。
  https://android.googlesource.com/platform/system/apex/+/c0a2060d
  「更新后 1 分钟内 5 次 ANR 或崩溃自动退回」只在三星社区文章里看到——未核到官方文档。

### 2.2 Apple

- Rapid Security Response 在 iOS 26.1 起改名 Background Security Improvements。
  能这样打补丁的内容放在 cryptex 里（密封的磁盘映像），补丁是对映像打二进制差分。
  签名走单独的 Cryptex1Image4 票据，不动启动票据；系统卷不重封，重启生效。移除会回到上一次正式更新的版本。
  https://support.apple.com/guide/security/rapid-security-responses-sec87fc038c2/web
- 版本号在基础版后加「(a)」，如 iOS 26.3.1 (a)；只给最新系统。
  https://support.apple.com/126604
- MDM 能设 `EnableRollback = false`，不让用户移除。
  https://support.apple.com/guide/deployment/rapid-security-responses-dep93ff7ea78/web
- Apple Intelligence 端侧模型：跟随系统更新下发，不是每次系统更新都有；每次模型更新出一套新工具包，开发者的适配器要按版本重训。
  https://developer.apple.com/apple-intelligence/foundation-models-adapter
  模型能否脱离系统单独更新——未核到。
- 对擎：Apple 的做法是「底座 + 一层可移除的签名补丁」，补丁失效就回到底座。这和「OS 镜像 + agent 数据包」同构。

### 2.3 Chrome 组件更新

- 组件是能脱离 Chrome 发布的部分（库或数据文件），用 Omaha 协议查、下、注册；开机约 6 分钟后查更新。
  包是 CRX（签名的 zip），清单写名字和版本，安装器钉公钥的 SHA-256；自动有差分更新。
  Chrome 必须能处理「组件不在」的情况。
  https://chromium.googlesource.com/chromium/src/+/main/components/component_updater/README.md
- 文档没讲退回——未核到。
- 对擎：「组件可能不在，宿主要能退到内置的那份」这条要照做。

### 2.4 Home Assistant 集成

- 自定义集成的清单必须有 `version`（SemVer 或 CalVer）；`requirements` 要钉死版本；装依赖失败就不加载。
  清单里**没有**声明最低 / 最高 Home Assistant 版本的键。
  https://contributors.home-assistant.io/core/integrations/manifest/
- 对擎：反面教材。没有宿主版本范围，宿主升级后坏的集成只能运行时才发现。

### 2.5 共同点

1. 底座只信自己带的公钥；包签名，版本只升不降（APEX、CRX、cryptex）。
2. 新包重启或重载后生效，失败回到上一份或内置那份（APEX revert、BSI 移除、擎已有的 A/B）。
3. 契约冻结：模块不加 API，只用稳定接口（Mainline）。
4. 宿主要能在模块缺失时活下去（Chrome）。

## 3. agent 和操作系统之间的契约

### 3.1 可选的契约

- **MCP**：协议版本是日期串，只在有不兼容改动时才变；每个请求在 `_meta` 里带版本，服务端逐个接受或拒绝；
  废弃的功能至少留 12 个月。当前版本 2026-07-28。
  https://modelcontextprotocol.io/specification/versioning
- **WIT / 组件模型**：接口和 world 描述导入、导出；包名可以带 semver（如 `wasi:http@1.0.0`）；WIT 不规定怎么解析包。
  https://component-model.bytecodealliance.org/design/wit.html
  组件不能导出内存，只能通过导入导出函数互通；组件图能静态分析谁能碰谁。
  https://component-model.bytecodealliance.org/design/why-component-model.html
- **技能清单**：agentskills.io 的 frontmatter，加上自己的 `metadata`。

### 3.2 四种形态对比

| | (a) 编进 OS 二进制（现在） | (b) 单独签名的进程 | (c) wasm 组件 | (d) 主要是数据 + 小循环 |
|---|---|---|---|---|
| 升级频率 | 跟 OTA，整镜像 | 独立 | 独立 | 独立，包最小 |
| 包大小 | 整镜像 | 一个 Rust 二进制，MB 级 | 模块 + 预编译码 | KB 级文本 |
| 隔离 | 无 | 进程隔离 | wasm 沙箱 | 文本没有执行能力 |
| 能改什么 | 一切 | 循环、记忆、提示词 | 循环（受宿主 API 限） | 提示词、技能、路由、参数 |
| 契约 | 内部函数，随便改 | 要定 IPC 协议 | 要定 WIT | 要定数据格式 + 宿主提供的工具集 |
| 回退 | A/B | 自己做 | 自己做 | 最简单：留上一份 |
| 风险 | 改 agent 要重刷 | 等于又一个要维护的 OS 组件 | wasmtime 的 `.cwasm` 和引擎绑死（issue #3） | 循环本身的 bug 修不了 |

依据：
- (b) 的成本：Mainline 要求模块间只走稳定 AIDL / C API（2.1 节）。一个独立的 agent 进程就要擎先定一个稳定 IPC，这正是 ADR 0012 还没定的事。
- (c) 的代价：擎 10-09 的记录里，`.cwasm` 和 wasmtime 版本、引擎配置绑死（仓库 AGENTS.md）。循环放进 wasm 后，每次升 wasmtime 都要重编 agent。
- (d) 的依据：Skills 的渐进加载（1.1）、Claude Code 插件把技能和钩子做成数据（1.4）、Apple 的可移除补丁层（2.2）。
- (d) 的限制：1.6 节的 Codex 数字说明循环代码本身改得很多。

### 3.3 建议的切法

- **OS 里固定的**（跟 A/B OTA 走）：守门人、账本、app 宿主、模型服务、一个小循环（取上下文 → 调模型 → 派工具 → 记账 → 停）、
  上下文拼装器（按数据包的规则拼）、记忆存储。
- **agent 包**（单独签名、单独升级）：系统提示词（按模型分文件，学 Codex）、技能（SKILL.md）、工具描述的文案、
  模型路由的默认值、上下文预算参数、记忆的整理规则、评测用例。
- **要跑代码的技能**：编成 wasm app，走现有 app 通道。agent 包只引用 app 名和能力名。
- 契约写成一个清单：`agent.toml` 写包版本、要求的宿主 API 版本范围（学 MCP 的日期串）、引用的能力名。宿主不认就不装，退回内置那份（学 Chrome）。
- 循环要升级时：走 OS OTA。这样逼循环保持小，保持稳定。

## 4. 安全发布 agent 改动

- **评测门**：Anthropic 把评测分「能力」和「回归」两类；回归评测应接近 100%。
  一致性看 pass^k（k 次全过的概率），面向用户的 agent 用它。从 20–50 个来自真实失败的任务开始。
  评分看结果（环境里的真实状态），不只看 agent 说了什么。
  https://www.anthropic.com/engineering/demystifying-evals-for-ai-agents
- 对擎：回归集从账本里来（AGENTS.md 待办第 7 条已经这么写）；评分对结构（调了什么能力、问没问、记没记），这正好是「看结果」。
  agent 包随包带用例，发布前在开发机跑假模型 + 真模型各一遍。
- **工具改动也是要测的改动**：Anthropic 说小改工具描述也该当成可测的改动。
  https://www.anthropic.com/engineering/writing-tools-for-agents
- **分批放量**：Google Play 的分阶段发布按百分比放，手动加；暂停后新用户拿不到，已经拿到的**不会退回**，要发新版修。
  https://support.google.com/googleplay/android-developer/answer/6346149
  对擎：设备少，分批意义不大；更要紧的是「设备上自己退」。
- **设备上自己退**：学 APEX 和 BSI——新 agent 包装好后先「试用」，满足条件才转正；
  条件可以是：开机后 N 轮里没有循环异常、没有连续工具错误、守门人拒绝率没突增。不满足就退回上一份。
  这是推论，没有现成的 agent 产品文档这么写——未核到。
- **账本记版本**：OpenTelemetry 的 GenAI 约定里有 `gen_ai.agent.version` 属性（创建 agent 的 span 里有，Anthropic 等厂商在用）；
  最近一次破坏性改动把它从 `invoke_agent` 内部 span 里拿掉了。
  https://github.com/open-telemetry/semantic-conventions-genai/blob/main/reference/reports/create-agent-span.md
  https://github.com/open-telemetry/semantic-conventions-genai/tree/main/changelog.d
  对擎：账本每条动作记「agent 包版本 + 内容散列 + 模型名」三样。这样能回答「哪个版本的 agent 做了这件事」。

## 5. 上下文工程：对小屏、语音优先设备有用的几条

来源：
- https://www.anthropic.com/engineering/effective-context-engineering-for-ai-agents
- https://www.anthropic.com/engineering/building-effective-agents
- https://www.anthropic.com/engineering/writing-tools-for-agents
- https://www.anthropic.com/engineering/effective-harnesses-for-long-running-agents
- https://manus.im/blog/Context-Engineering-for-AI-Agents-Lessons-from-Building-Manus
- https://platform.claude.com/docs/en/build-with-claude/context-editing

要点：

1. **最小的高信号 token 集**：上下文越长，模型回忆越差（context rot）。提示词从最小写起，按观察到的失败再加。（Anthropic 上下文工程）
2. **工具少、不重叠**：一个高层工具胜过一串端点包装；同类工具用统一前缀。（Anthropic 上下文工程、写工具）
3. **用到时再取**：上下文里放引用（路径、查询），用工具取正文。（Anthropic 上下文工程）
4. **前缀稳定，追加不改**：缓存命中率是最重要的指标；Sonnet 缓存输入 0.30 美元 / 百万 token，不缓存 3 美元，差十倍。
   一个 token 变了，后面的缓存就全废；别在提示词开头放秒级时间戳；序列化要确定（JSON 键顺序）。
   Manus 平均输入输出比约 100:1。（Manus）
   对擎：现在系统提示里给当前时间（10-06 加的），要放到末尾或降到分钟以上精度，不能放开头。
5. **遮住工具，不删工具**：工具定义不变，用解码约束限可选范围。（Manus）对擎：用远端 API 时做不了 logit 遮罩，未核到 Anthropic API 有等价做法；
   折中是工具清单固定、顺序固定，守门人在调用时拒。
6. **文件系统当记忆，可逆压缩**：丢掉正文但留路径或 URL，需要时再读。（Manus）
7. **错误留在上下文里**：让模型看到失败，少重犯。（Manus）
8. **别被少样本带偏**：上下文太整齐，模型会照着模式重复；加一点结构化的变化。（Manus）
9. **清旧的工具结果**：`clear_tool_uses_20250919` 按阈值清最旧的工具结果，保留最近 N 个；清一次就废一次缓存，所以设 `clear_at_least`。
   快到阈值时给模型一个提醒，让它先写记忆。（上下文编辑文档）
10. **简单优先**：先用一次调用 + 检索 + 示例，确实更好才加复杂度；工具参数设计成难用错（poka-yoke）。（Building effective agents）
11. **长任务**：进度文件 + JSON 功能清单 + 一次只做一件事 + 端到端验证。（长时 harness）设备 agent 的回合短，这条主要用于跨天的提醒、日程类任务。

对语音优先的小设备，额外的推论（未核到出处，是从上面推的）：语音回合短、对延迟敏感，第 4 条（缓存）收益最大；
第 3 条要节制，每多一次取数就多一个往返。

## 6. 记忆设计速览

| | 取回 | 过期 / 遗忘 | 设备上的重量 |
|---|---|---|---|
| Anthropic memory tool | 模型自己 `view` 目录和文件；`view_range` 分页 | 文档建议「定期删很久没访问的文件」；无内建过期 | 最轻：客户端实现，就是文件 CRUD。路径必须防穿越 |
| Letta / MemGPT | 核心记忆块常驻提示词（有字符上限）；旧消息、档案记忆用检索工具取 | 文档没写过期策略；状态「从上下文换出也不丢」 | 要服务端和数据库；思路可借，实现太重 |
| Mem0 | 向量库取前 s=10 条相似记忆 | LLM 选 ADD / UPDATE / DELETE / NOOP；矛盾就删 | 每轮多一次 LLM 调用 + 向量库；p95 1.44 s，每次取约 1.8k token |
| Zep / Graphiti | 余弦 + BM25 + 图上 BFS，再 RRF / MMR / 交叉编码重排 | 双时间轴：t_valid / t_invalid（事实成立期）、t'_created / t'_expired（入库期）；矛盾时把旧边的 t_invalid 设成新边的 t_valid，不删 | 要 Neo4j / FalkorDB / Neptune；对 4 GB 板子太重 |

出处：
- Memory tool：https://platform.claude.com/docs/en/agents-and-tools/tool-use/memory-tool
- Letta：https://docs.letta.com/guides/agents/memory ，睡眠时 agent（实验性）：https://docs.letta.com/guides/agents/sleep-time-agents ；MemGPT 论文：https://arxiv.org/abs/2310.08560
- Mem0：https://arxiv.org/html/2504.19413 （全上下文 p95 17.1 s、约 26k token；Mem0 1.44 s、约 1.8k token）
- Zep / Graphiti：https://arxiv.org/html/2501.13956 ，https://help.getzep.com/graphiti/getting-started/overview

对擎的建议：
- 存储用 memory tool 的形状（文件 / 条目 CRUD，宿主实现，守门人能看到），放在已有的 store 里。
- 遗忘借 Graphiti 的双时间轴，但只用两个字段：`valid_until`（事实什么时候不成立，如「这周出差」）和 `last_used`。
  矛盾时不删，标失效（账本可查、可撤销，合擎的撤销规则）。
- 取回不上向量库：条目少（家用设备几百条），关键词 + 最近使用 + 让模型 `view` 清单就够。这是推论，没有在 4 GB 设备上实测——未核到。
- 整理（合并、去重、标失效）学 Letta 的睡眠时 agent：空闲时跑一轮远端模型，不占对话延迟。
- Mem0 的「每轮抽取」会让每个回合多一次模型调用，语音设备上延迟不划算；可以只在回合结束后异步做。

## 7. 回到问题：(a)–(d) 选哪个

- 选 (d)，配 (c)。
- 小循环留在 OS 里，跟 A/B OTA 走；它必须小到一年改不了几次。
- agent 包是签名的数据：提示词（按模型分）、技能、工具文案、路由默认值、预算参数、评测用例。用 OTA 那把 Ed25519 钥匙的同一套机制签，单独版本号，单独下发。
- 要代码的技能走 wasm app。
- 宿主 API 版本用日期串（学 MCP），agent 包声明它要的范围。
- 设备上「试用 → 转正 / 退回」，账本每条记 agent 包版本和散列。
- 不选 (b)：要先定一个稳定 IPC，又多一个要签名、要退回的二进制，收益是能换循环，而循环正是应该稳定的部分。
- 风险：如果真模型的毛病大多要改循环（1.6 节的 Codex 信号），(d) 就救不了，只能靠 OTA 变快。擎的 OTA 已经两分钟能验，这条风险可以接受。
