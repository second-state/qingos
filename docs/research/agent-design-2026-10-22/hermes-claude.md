# Hermes 与 Claude Code：设计层调研（2026-10-22）

来源规则：只用一手来源。Hermes 读的是仓库代码和仓库里的文档，提交 `4e58c72`（2026-10-21），
浅克隆到本机只读，没有运行。Claude Code 读的是官方文档和官方博客。
没核到的标「未核到」。

## A. Hermes agent（NousResearch/hermes-agent）

星数 ~256k：未核到（没查 GitHub API）。

### A1. 主循环和规模

- 循环本身很小。`agent/AGENTS.md` 给的伪代码只有十行：调模型 → 有工具调用就执行、追加结果 → 没有就返回文字。
  有迭代预算（默认 500，`agent.max_turns`），子 agent 各自 50（`website/docs/developer-guide/agent-loop.md`）。
- 实际代码很大。`agent/conversation_loop.py` 加 `agent/turn_*.py` 共 14,830 行，分成二十多个阶段文件
  （预检、组请求、调 API、API 出错、溢出、截断、恢复、空回复、工具轮、收尾……）。
  `agent/` 共 14.3 万行；去掉测试全仓 Python 约 101 万行。大部分是提供商适配、凭据池、网关、恢复逻辑。
- 工具登记：每个 `tools/*.py` 在导入时调 `registry.register(name, toolset, schema, handler, check_fn)`
  （`tools/registry.py`、`tools/AGENTS.md`）。只登记不够，**工具集**（toolset）要点名才暴露给模型。
  默认集 `_HERMES_CORE_TOOLS`（`toolsets.py` 第 11 行）约 50 个工具：终端、文件、浏览器、记忆、技能、
  `session_search`、`delegate_task`、`cronjob_manage`、kanban 等。`check_fn` 只回答"能不能用"（有没有 key）。
- 增加能力的顺序有明文（根 `AGENTS.md`「Footprint ladder」）：先改现有代码 → CLI 命令 + 技能 → 带门槛的工具 →
  插件 → MCP → 最后才是新核心工具。理由：每个核心工具每次调用都发给模型。
  原文 "The core is a narrow waist; capability lives at the edges."

### A2. 记忆

来源：`website/docs/user-guide/features/memory.md`、`tools/memory_tool_store.py`、`tools/threat_patterns.py`、
`tools/session_search_tool.py`、`agent/prompt_builder.py`。

- 两个文件：`MEMORY.md`（agent 自己的笔记，上限 2,200 字符）和 `USER.md`（用户画像，上限 1,375 字符），
  在 `~/.hermes/memories/`。条目用 `§` 分隔。
- **谁写**：agent 用 `memory` 工具写，动作只有 `add / patch / remove`，没有 `read`（内容已在系统提示里）。
  `replace` 被删掉了，原因是模型拿它当查找替换，把多事实条目整条冲掉。
- **满了不自动压缩**：写超限时工具返回错误、当前全部条目和要腾出的字数，让 agent 在同一批操作里删改再加。
- **进提示的方式**：会话开始时渲染成一块，带用量百分比，放进系统提示的 volatile 层。
  **冻结快照**：会话中途写入立刻落盘，但系统提示不变，下一个会话才看到。理由是保护提示缓存。
- **注入扫描**：写入前用 `threat_patterns.py` 的 strict 档扫描（忽略指令、隐藏 div、外泄密钥变量、不可见 Unicode 等正则），命中就拒。
  加载快照时再扫一遍，命中的条目换成 `[BLOCKED: …]`。
- **写入审批**：`memory.write_approval: true` 时，CLI 里当场问；其余入口（消息平台、后台复盘）先暂存，`/memory pending` 审。默认关。
- **会话搜索**：所有会话存 SQLite（`state.db`），FTS5 全文索引。`session_search` 返回原始消息，**不调 LLM**
  （代码头注释 "No LLM calls"）。注意 README 写着 "FTS5 session search with LLM summarization"，和代码不一致，以代码为准。
  cron 会话在排序里被降权，防止重复词淹没用户自己的会话。
- 可插外部记忆后端（Honcho、Mem0 等，`agent/memory_provider.py`）。cron 会话默认不跑记忆。

### A3. 会自我改进的技能

来源：`website/docs/user-guide/features/skills.md`、`curator.md`、`skills/AGENTS.md`、`agent/background_review.py`、`agent/curator.py`。

- 格式：一个目录，`SKILL.md`（YAML 头 + Markdown 正文）加 `scripts/ references/ templates/`。兼容 agentskills.io 标准。
  内置技能的 description 要求 ≤60 字符（测试强制）。
- 渐进披露：第 0 层 `skills_list` 只给名字和描述（约 3k token），第 1 层 `skill_view(name)` 读全文，第 2 层读附件。
  系统提示里有技能索引，要求模型"回答前先扫一遍，匹配就加载"。
- **从经验里写技能**：两条路。
  1. 前台：系统提示让 agent 遇到多步流程、走过弯路、被用户纠正时用 `skill_manage` 存（create / patch / delete / write_file / remove_file）。
  2. **后台复盘**：一轮结束后，若计数到了（记忆按用户轮数，默认每 10 轮；技能按工具迭代数，默认每 10 次，
     `agent/turn_context.py:758`、`agent/turn_finalizer.py:763`），起一个后台线程，**分叉**一个 AIAgent，
     带同样的系统提示（复用缓存前缀），把对话快照喂给它，问"有没有该存的记忆或技能"。工具白名单限制它只能动记忆和技能。
- 复盘提示词（`background_review.py` 第 383–520 行）是这套设计的核心经验：写"规则 + 一句原因"，不写事件经过；
  不写 PR 号和日期；同一教训只留一条；**不要把环境故障、"某工具不能用"这类否定判断写成技能**，否则会固化成自我拒绝；
  没找到可行办法时不要把失败尝试包装成"推荐流程"。
- **整理（curator）**：不是定时任务，是"距上次 ≥7 天且空闲 ≥2 小时"时触发。确定性部分：14 天不用转 stale，30 天归档；
  钉住的、被 cron 引用的跳过；**从不删除**，归档可恢复，运行前打 tar 备份。LLM 合并部分默认关。
  只碰 agent 自己建的技能，内置和装来的不碰。
- **安全**：从技能市场装、项目目录里的技能都过同一个扫描器，判定危险的隔离（不进索引，按名加载也拒）。
  `skills.write_approval: true` 时所有技能写入暂存、看 diff 再批。默认关。
- 内置技能升级：`hermes update` 按内容散列同步；用户改过的标为 user-modified，以后不覆盖。

### A4. 定时、主动、网关、会话

- **cron**（`cron/AGENTS.md`、`cron/scheduler.py`）：agent 用 `cronjob_manage` 工具建，人用 `hermes cron`。
  支持时长、"every monday 9am"、五段 cron、ISO 单次。每个任务可带技能、模型、预跑脚本（脚本输出拼进提示）、
  投递目标（发到哪个聊天平台）。每次在**独立新会话**里跑，不打扰正在进行的对话（保持角色交替）。
  先推进 `next_run_at` 再执行（崩溃时最多一次）；空闲 600 秒看门狗；错过的按半周期补一次。
- **心跳** `/heartbeat every 10m <提示>`（`heartbeat.md`）：在**当前会话**空闲时作为普通用户消息注入。
  错过的合并成一次；用户消息优先；可回 `NO_REPLY` 静默；提示里写着"没变化就简短停下"防止编造事做。
- **网关**：一个进程接 Telegram、Discord、Slack 等约二十个平台（`gateway/`、`plugins/platforms/`）。
  会话按来源算确定的键；**不按空闲或每天自动重置**，人用 `/new` 切。文档承认长会话会让"忘记→从记忆找回"的学习循环很少触发。

### A5. 上下文压缩和提示缓存

- 根规则："Per-conversation prompt caching is sacred." 对话中途不改历史、不换工具集、不重载记忆、不重建系统提示。
  **唯一允许破坏缓存的是压缩**。要中途加内容，只能走用户消息或工具结果。
- 系统提示三层：stable（身份 SOUL.md、工具指引）→ context（项目文件 AGENTS.md 等）→ volatile（技能索引、记忆快照、时间、环境）
  （`developer-guide/prompt-assembly.md`）。技能索引变了不重建提示，而是在下一条用户消息里附一条一次性说明。
- Anthropic 缓存布点（`agent/prompt_caching.py`）：4 个断点，系统前缀、系统提示尾、最后两条消息。
- 压缩两层：网关 85% 兜底；agent 内 50% 触发（可按模型调）。先删旧工具结果（不调 LLM），再用辅助模型写结构化摘要；
  lean 模式保留 2.5% 窗口的尾巴，摘要里逐字保留所有用户原话，并留 `session_search` 指针找回被压掉的内容。

### A6. 升级和配置迁移

- `hermes update`：`plan → snapshot → apply → restart → verify → report` 事务流程（`developer-guide/cli-internals.md`）。
  git 安装原地升级；docker、nix、apt 只告诉人该跑哪条外部命令。
- 配置带 `_config_version`，`migrate_config()` 逐版本迁移；低于 v12 的不自动迁移、不改文件，只提示（`hermes_cli/config.py:1289`）。
- 稳定版走 SemVer，仓库里版本号永远是 0.0.0，发布时盖章（`developer-guide/stable-releases.md`）。
- 斜杠命令改了系统提示状态的，默认下个会话才生效（`/skills install --now` 例外）。

## B. Claude Code 与 Claude Agent SDK

### B1. 循环、子 agent、系统提示怎么组成

- 循环：官方说三步 **gather context → take action → verify results**，三步交织，模型自己决定下一步
  （https://code.claude.com/docs/en/how-claude-code-works）。Claude Code 自称是"模型外面那一层"，
  "This surrounding layer is what the term agentic harness refers to."
- Agent SDK 博客（2025-09-29，https://claude.com/blog/building-agents-with-the-claude-agent-sdk）：
  先用**agentic search**（grep、tail 等文件工具）而不是向量检索；工具应是"你最想让 agent 做的主要动作"；
  验证三法：规则（lint）、看图（截图）、另一个模型评判（不太稳，有延迟）。Claude Code SDK 因此改名 Agent SDK。
- 子 agent：独立上下文，只回摘要；fork 型子 agent 复制父对话（https://code.claude.com/docs/en/features-overview）。
- 系统提示组成（https://code.claude.com/docs/en/agent-sdk/modifying-system-prompts）：
  - 系统提示本身：SDK 默认是极简提示（只讲工具调用）；可选 `claude_code` 预设，或自写字符串；`append` 追加。
  - **CLAUDE.md 不进系统提示**，作为 system reminder 放进对话里的用户消息。环境信息（目录、系统）也在对话里，所以不影响系统提示缓存。
  - 会话第一次请求时记录系统提示，之后复用到压缩为止。中途要改指令，就在下一条消息或 hook 的 `additionalContext` 里说。
  - 输出风格（output style）：Markdown 文件，替换角色、语气、格式，一次只开一个。
- CLAUDE.md 层级（https://code.claude.com/docs/en/memory）：组织托管（`/etc/claude-code/CLAUDE.md` 等，不能排除）→
  用户 `~/.claude/CLAUDE.md` → 项目 `./CLAUDE.md` → 本地 `CLAUDE.local.md`。从根往下拼接，不互相覆盖，近的后读。
  子目录的按需加载；`@path` 导入最多四跳；`.claude/rules/*.md` 可用 `paths` 限到某些文件。建议每个文件 200 行以内。
  原文强调它们是"context, not enforced configuration"，要强制就用 PreToolUse hook。

### B2. 扩展点各管什么

| 扩展 | 用途 | 进上下文的时机 |
|---|---|---|
| CLAUDE.md / rules | 每次都要知道的规则 | 会话开始，全文 |
| 技能 SKILL.md | 有时需要的知识、可调用的流程 | 开始只有描述（列表里截到 1,536 字符），用时加载全文 |
| 斜杠命令 | 已并入技能；`.claude/commands/x.md` 仍可用 | 同技能 |
| 子 agent | 隔离上下文，只回摘要 | 起时 |
| MCP | 接外部服务 | 开始只有工具名，schema 按需（tool search） |
| hook | 每次都必须发生、不需要模型想的事 | 不占上下文，除非有输出 |
| 插件 | 打包以上几种去分发 | — |

- hook 事件（https://code.claude.com/docs/en/hooks）约三十个：SessionStart、UserPromptSubmit、PreToolUse（可拦）、
  PermissionRequest、PostToolUse、PostToolUseFailure、PostToolBatch、Stop、SubagentStart/Stop、PreCompact/PostCompact、
  InstructionsLoaded、ConfigChange、FileChanged、SessionEnd 等。hook 类型：command、http、mcp_tool、prompt、agent。
  拦法：退出码 2；或 JSON 里 `permissionDecision: allow/deny/ask/defer`；`onFailure: "block"` 让 hook 自己崩了也算拦。
- 技能文档（https://code.claude.com/docs/en/skills）：`disable-model-invocation`（只人能调，有副作用的推荐开）、
  `allowed-tools`、`context: fork`、`` !`cmd` `` 在发给模型前跑命令注入输出。技能目录改了当场生效。
- **为什么用 Markdown 数据而不是代码**：Agent Skills 博客（2025-10-16，
  https://www.anthropic.com/engineering/equipping-agents-for-the-real-world-with-agent-skills）的理由：
  文件夹格式简单，组织、开发者、终端用户都能改；渐进披露让一个技能能装的内容"effectively unbounded"；
  需要确定性的部分放脚本，脚本既能跑也能当文档。安全上只装可信来源的技能。
  features-overview 的分工原则："Put guardrails in hooks." 指令是请求，hook 才是强制。

### B3. 记忆

- auto memory（https://code.claude.com/docs/en/memory）：Claude 自己写，在 `~/.claude/projects/<项目>/memory/`，
  `MEMORY.md` 是索引（一行一条），开始时只载前 200 行或 25KB；细节放主题文件，按需用普通文件工具读。
  四类：user、feedback、project、reference。不存能从代码推出来的东西。超限时写入照样成功，但返回错误让它重写索引。
- API 的 memory 工具（https://platform.claude.com/docs/en/agents-and-tools/tool-use/memory-tool）：
  `memory_20250818`，**客户端执行**，命令 view / create / str_replace / insert / delete / rename，都限在 `/memories`。
  API 自动往系统提示加一段："ALWAYS VIEW YOUR MEMORY DIRECTORY BEFORE DOING ANYTHING ELSE" 和 "ASSUME INTERRUPTION"。
  安全责任在应用：防路径穿越、限大小、过期清理、剥敏感信息。
- 上下文管理：context editing 在客户端清旧工具结果；compaction 在服务端摘要整段对话；文档建议二者配记忆一起用。
  Claude Code 自己：先清旧工具输出，再摘要；可在 CLAUDE.md 写 "Compact Instructions"；反复压缩没用就报错不再循环。

### B4. 关于"保持简单"的官方说法

- "Building effective agents"（2024-12-19，https://www.anthropic.com/engineering/building-effective-agents）：
  找"the simplest solution possible"，需要时才加复杂度；先直接用 API，小心框架遮住提示；工具设计要像提示设计一样用心（poka-yoke）。
- "Effective context engineering"（2025-09-29，https://www.anthropic.com/engineering/effective-context-engineering-for-ai-agents）：
  目标是最小的高信号 token 集合；即时检索；三种长程手段（压缩、结构化笔记、子 agent）；结论 "do the simplest thing that works"。
- "Effective harnesses for long-running agents"（2025-11-26，https://www.anthropic.com/engineering/effective-harnesses-for-long-running-agents）：
  初始化 agent 写 `init.sh`、进度文件、JSON 功能清单（JSON 比 Markdown 更不容易被模型乱改）；之后每次只做一个功能，提交 git，更新进度。
- "Bitter lesson"、"为六个月后的模型构建"、"脚手架会被下一个模型抹平"：只在 YC Light Cone 访谈的二手摘要里看到
  （如 https://traces.com/s/jn7e26f5f3jg60zssbjy87c39981a054）。**一手原文未核到**。

## C. 判断：哪些适合擎

擎的约束：语音为主，一句话一回合；守门人（guard）在本机、可信、独立于 agent；能力由 wasm app 提供；
系统 agent 要小、要能常换、和操作系统分开升级；4GB 板子，推理在远端。

### 适合拿来的

1. **"窄腰"和增加能力的顺序**（Hermes Footprint ladder、Claude Code 的技能/MCP 分工）。擎已经是这样：能力在 app，
   大脑只拿能力清单。可以把"先技能、后新工具"写成规则，防止系统 agent 长出自己的工具。
2. **记忆有硬上限、满了报错让 agent 自己腾**（Hermes 2,200/1,375 字符；Claude Code 索引 200 行）。
   比自动压缩可预测，小模型也好处理。擎的记忆可以照此定字符上限，并把用量写进提示头。
3. **写入前扫注入、载入时再扫一遍**（Hermes `threat_patterns.py`）。擎的记忆来自语音转写和 app 结果，两条都不可信。
   但扫描只是减少，不是保证；真正的门是守门人。
4. **后台复盘写技能，但只写"规则 + 原因"，不写否定判断**。这几条提示词规则很值钱，和擎的 LESSONS.md 规则同一思路。
   复盘用分叉、不碰前台对话，也符合一句话一回合。
5. **冻结快照、中途不改系统提示**。语音回合短，但追问窗口里有前几轮，缓存命中能省延迟和钱。
   中途的变化走用户消息（Hermes、Claude Code 做法一致）。
6. **CLAUDE.md 放在对话里而不是系统提示里**，系统提示保持静态。擎的大脑可以把设备状态、时间放进第一条消息，系统提示做成固定字节。
7. **hook 的分工：指令是请求，强制在外面**。擎的守门人就是这层"hook"，而且更强（独立进程设计见 ADR 0012）。
   可借事件名单，给守门人定一组固定的拦截点（工具调用前、写记忆前、发卡前）。
8. **cron 在独立会话里跑，心跳"没变化就静默"**。对应擎的事件引出的回合：独立、不用常设授权、可以什么都不说。
   "NO_REPLY" 和"不要编造事做"这两条要写进主动行为的提示。
9. **技能用 Markdown 数据，升级靠散列同步、用户改过的不覆盖**。系统 agent 的技能和提示做成数据包，能和操作系统分开升级，
   正好满足"小、常换"。
10. **"先 agentic search，不要向量库"**。4GB 板子上不跑嵌入，记忆少就全文放进提示，多了用 SQLite FTS5 查（Hermes 做法）。

### 不适合的

1. **Hermes 的规模**。循环十行，周边 14 万行；大部分是多提供商、多平台、多 profile 的工程。擎的大脑不要走这条路。
   Pi 式的小循环 + 擎已有的模型服务就够。
2. **agent 自己写可执行的东西**（Hermes 技能带脚本、`execute_code`、终端；Claude Code 的 `!cmd`）。
   擎设备上只跑 wasm app，没有编译器（ADR 0010）。系统 agent 写的技能只能是文字流程，引用已有能力，不能带脚本。
3. **默认自由写入**。Hermes 记忆和技能的写入审批默认关。擎是共用设备，听错的话会写进记忆。
   至少后台复盘写的东西要进账本、能撤销；改技能这类长期行为改变要人确认（不一定用实体键）。
4. **长会话、手动 /new**。语音没有 `/new`。擎已有的做法（Sleep 或两分钟清追问窗口）更对。
   反过来要注意：Hermes 文档说会话边界才是记忆生效的时刻，擎的会话很短，所以冻结快照不会让新记忆迟到太久。
5. **多步自主循环、500 次迭代预算、子 agent 并行**。一句话一回合的设备上，回合要短；迭代上限应是个位数，子 agent 基本不需要。
6. **记忆里的提示放进系统提示的"PROTOCOL: ALWAYS VIEW MEMORY FIRST"**（API memory 工具）。每回合先读目录会多一次往返，
   语音延迟受不了。擎应该像 Hermes 一样把小记忆直接放进提示。
7. **hook 跑 shell 命令、http、子 agent**。擎上 hook 的角色已由守门人和 app 能力承担，不需要第二套可编程拦截。

### 一个替代视角

两家都把"学习"放在 agent 里（复盘、写技能、写记忆）。擎可以反过来：**大脑只提议，操作系统决定写不写**。
记忆和技能的写入都变成能力调用，过守门人、进账本、可撤销。这样系统 agent 换版本时，
学到的东西留在操作系统一侧，不随 agent 走；也避免新版 agent 和旧版写的技能格式不兼容。代价是多一次确认的摩擦，
可以只对"改技能"和"改用户画像"要确认，普通事实直接写、事后可撤。
