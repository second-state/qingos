# Agent Harness 设计调研（2026-10-07）

> 调研日期：2026-10-07。只用一手来源：官方文档、仓库源码和文档、规格、第一方博客、第一方公告。
> 每条结论后面带出处。没有一手来源的地方，直接写"没找到"。
> 对照的是本仓库的 docs/ARCHITECTURE.md、CONTEXT.md、docs/adr/、docs/research/design-review-2026-10-06.md。
> 术语按 CONTEXT.md。说别的项目时，"工具"指它们的 tool 定义；说擎时用"能力"。

## 一句话结论

> 2026-10-09 补：各家开源了没有、许可证、语言，核过一遍在 [open-harnesses-2026-10-09.md](open-harnesses-2026-10-09.md)。
> OpenHands 的仓库已改到 OpenHands/OpenHands，agent 本体在 OpenHands/software-agent-sdk。


主流 harness 在六件事上做法趋同：
拒绝名单压过一切；只读免问、写要问；工具自报的风险不可信；
先走确定性代码，再给模型；压缩上下文时保留最近几轮加结构化摘要；记忆小、由 agent 自己写、有上限。
擎这六件事都做了，或者有等价物。擎缺的是三样：
按调用（能力加参数）算风险档；全文记录（模型进出的话）；人能写的"永远不许"名单。
擎和别人不同、但有道理的是：不可逆档只认实体键；守门人不调模型；账本记"替谁、谁按的键、留了什么痕迹"。
设备场景的一手资料很少。Humane 的站点已经没了。Rabbit 的公开资料只说设备把话送到云端系统。

---

## 一、主流 harness 怎么设计

每个项目看七项。分层、工具循环、上下文、记忆。确认、记录、扩展点。

### 1. Claude Code

**分层。** 模型在远端。本机有六样：工具循环、权限规则、hook、CLAUDE.md、auto memory、会话记录。
权限判定是一条固定的链。顺序是：hook → deny 规则 → ask 规则 → 权限模式 → allow 规则 → 问人。
hook 说"允许"不能跳过 deny 和 ask。deny 规则在 `bypassPermissions` 模式下也生效。
出处：[Agent SDK permissions](https://code.claude.com/docs/en/agent-sdk/permissions)、
[Configure permissions](https://code.claude.com/docs/en/permissions)。

**工具循环。** 三步循环：收集上下文、做动作、检查结果。
出处：[Building agents with the Claude Agent SDK](https://claude.com/blog/building-agents-with-the-claude-agent-sdk)。

**确认。** 按工具类型分：

| 工具类型 | 要不要问 | "以后都行"的范围 |
|---|---|---|
| 只读（读文件、grep） | 工作目录内不问 | — |
| Bash | 问。内置一组只读命令不问 | 每个仓库、每条命令 |
| 改文件 | 问 | 到会话结束 |
| WebFetch | 问。内置一组文档域名不问 | 每个仓库、每个域名 |

规则语法能按前缀匹配 Bash（`Bash(git log *)`），能按参数匹配（`Tool(param:value)`）。
deny 规则写工具名，就把这个工具从模型的上下文里拿掉。模型看不到它。
有些事任何模式都不放行：`rm` 删关键路径。allow 规则和 hook 都批不了。
`auto` 模式用第二个模型（分类器）替人审。分类器只减少问，不能放行 deny 规则禁的事。
出处：[Configure permissions](https://code.claude.com/docs/en/permissions)、
[Choose a permission mode](https://code.claude.com/docs/en/permission-modes)。

MCP 工具可以在 `_meta["anthropic/requiresUserInteraction"]` 里声明"必须问人"。allow 规则也批不了它。
出处：[Agent SDK permissions](https://code.claude.com/docs/en/agent-sdk/permissions)。

**上下文。** 接近窗口上限时自动压缩。`/compact <指令>` 可以指定留什么。CLAUDE.md 里能写压缩指令。
MCP 工具定义默认延迟加载。模型先只看到名字，用到才加载定义。
hook 能在工具跑之前改命令，把测试输出过滤成只剩失败行。
出处：[Manage costs](https://code.claude.com/docs/en/costs)。

Anthropic 自己的方法说明讲压缩。保留"架构决策、未解决的 bug、实现细节"。丢掉重复的工具输出。
更轻的做法是只清掉用过的工具结果。子 agent 读一万 token，只回一两千 token 的摘要。
不预载数据，只留路径和标识，用到再读。
出处：[Effective context engineering](https://www.anthropic.com/engineering/effective-context-engineering-for-ai-agents)。

**记忆。** 两种。CLAUDE.md 是人写的指令。auto memory 是模型自己写的笔记。
auto memory 在 `~/.claude/projects/<project>/memory/MEMORY.md`。每次会话只读前 200 行或 25 KB。
文档明说：这两样是上下文，不是强制配置。要拦住一个动作，用 PreToolUse hook。
出处：[How Claude remembers your project](https://code.claude.com/docs/en/memory)、
[Explore the .claude directory](https://code.claude.com/docs/en/claude-directory)。

**记录。** 每个会话一个 JSONL。里面有每条消息、每次工具调用、每个工具结果。
路径 `~/.claude/projects/<project>/<session>.jsonl`。30 天后清理（`cleanupPeriodDays`）。文件是明文。
出处：[Explore the .claude directory](https://code.claude.com/docs/en/claude-directory)。

**扩展点。** hook 事件三十多个。关键的几个：

| 事件 | 能拦 | 能改输入 | 能加上下文 |
|---|---|---|---|
| PreToolUse | 能 | 能 | 能 |
| PermissionRequest | 用 decision 对象 | 能 | 否 |
| PostToolUse | 否 | 能改输出 | 能 |
| Stop | 能 | 否 | 能 |
| PreCompact / PostCompact | 能 / 否 | 否 | 否 / 能 |
| SessionStart / SessionEnd | 否 | 否 | 能 / 否 |

退出码 2 就是拦。拦了之后 JSON 里写什么都不能翻案。
hook 有五种：命令、HTTP、MCP 工具、单轮模型判断、子 agent。
出处：[Hooks reference](https://code.claude.com/docs/en/hooks)。

**工具怎么写。** Anthropic 的建议：参数名不含糊（`user_id` 不是 `user`）；
工具名带前缀分组；把几步合成一个工具（`schedule_event` 而不是三个）；
返回格式分 `concise` 和 `detailed`；结果截断，Claude Code 用 25,000 token；错误信息要说怎么改。
出处：[Writing tools for agents](https://www.anthropic.com/engineering/writing-tools-for-agents)。

### 2. Claude Agent SDK

和 Claude Code 同一个运行时。多一个 `canUseTool` 回调，放在判定链最后。
前面任何一步批了，SDK 就不调回调。文档特意警告这一点。
`dontAsk` 模式把所有要问的都改成拒绝。给无人值守的 agent 用。
子 agent 不能单独拿到 `bypassPermissions`。只有父会话自己是这个模式，子 agent 才是。
出处：[Agent SDK permissions](https://code.claude.com/docs/en/agent-sdk/permissions)。

### 3. OpenAI Codex CLI

**分层。** 两个独立的旋钮：`approval_policy`（什么时候问）和 `sandbox_mode`（能碰什么）。
`sandbox_mode`：`read-only`、`workspace-write`、`danger-full-access`。
`approval_policy`：`on-request`、`never`，或者 granular。
granular 分别设五项：sandbox 升级、规则、MCP 问话、权限请求、skill 批准。
出处：[Config reference](https://learn.chatgpt.com/docs/config-file/config-reference)。

**确认。** 命令在隔离环境里失败，Codex 请求升级。人拒绝，就不做。
git 仓库默认 `workspace-write` 加 `on-request`。不是 git 仓库的目录默认 `read-only`，直到人信任它。
`--yolo` 去掉隔离和确认。文档标为高风险。
对 prompt injection 的建议：交互场景不要开全网络。
出处：[Agent approvals & security](https://learn.chatgpt.com/docs/agent-approvals-security)。

**隔离。** macOS 用 Seatbelt。Linux 和 WSL2 用 bubblewrap。Windows 用 Windows Sandbox。
网络默认不通。`.git` 受保护。可以加可写目录而不关隔离。
出处：[Sandboxing](https://learn.chatgpt.com/docs/sandboxing)。

**上下文。** `model_auto_compact_token_limit` 定自动压缩的阈值。
出处：[Config reference](https://learn.chatgpt.com/docs/config-file/config-reference)。

**记忆。** memories 在 `~/.codex/memories/`。任务空闲够久才生成。生成时去掉 secret。
文档说：必须遵守的规矩放 AGENTS.md。memories 只是回忆层，不是规矩的唯一来源。
出处：[Memories](https://learn.chatgpt.com/docs/customization/memories.md)。

**记录。** `history.persistence` 是 `save-all` 或 `none`。
出处：[Config reference](https://learn.chatgpt.com/docs/config-file/config-reference)。

**扩展点。** hook 事件：PreToolUse（能拦、能改输入）、PermissionRequest、PostToolUse（能替换结果）、
UserPromptSubmit、SubagentStart/Stop、Stop、PreCompact/PostCompact、SessionStart/End、Interrupt。
非托管的 hook 要人先看过才能跑。管理员能设 `allow_managed_hooks_only`。
出处：[Hooks](https://learn.chatgpt.com/docs/hooks)。

### 4. OpenAI Agents SDK

**分层。** 四个原语：Agent、Handoff、Guardrail、Session。外加 Tracing。
出处：[Agents SDK](https://openai.github.io/openai-agents-python/)。

**工具循环。** 调模型；有最终输出就停；有 handoff 就换 agent 重跑；有工具调用就执行、追加、重跑。
`max_turns` 限圈数。超了抛 `MaxTurnsExceeded`。
出处：[Running agents](https://openai.github.io/openai-agents-python/running_agents/)。

**确认。** 工具上写 `needs_approval`。可以是布尔，也可以是按每次调用算的函数。
要问时，运行停下，`RunResult.interruptions` 里是待批的项。
停下的状态能序列化（`RunState.to_json()`），存进队列，之后再 `approve` 或 `reject` 再续跑。
出处：[Human in the loop](https://openai.github.io/openai-agents-python/human_in_the_loop/)。

**Guardrail。** 分输入、输出、工具三种。输入 guardrail 默认和 agent 并行跑，也可以阻塞跑。
触发 tripwire 就抛异常停下。guardrail 拦下输出时，已做的工具调用保留。最终输出替换成占位文字。
出处：[Guardrails](https://openai.github.io/openai-agents-python/guardrails/)。

**上下文和记忆。** Session 在每次运行前把历史拼到输入前面，跑完再追加。
后端有 SQLite、Redis、SQLAlchemy、MongoDB、加密包装。
`SessionSettings(limit=N)` 只取最近 N 条。`OpenAIResponsesCompactionSession` 用 Responses API 压缩。
出处：[Sessions](https://openai.github.io/openai-agents-python/sessions/)。

**记录。** Tracing 默认开。span 有 agent、generation、function、guardrail、handoff、transcription、speech。
默认发到 OpenAI 后端。`trace_include_sensitive_data` 能关掉输入输出的内容。
出处：[Tracing](https://openai.github.io/openai-agents-python/tracing/)。

**扩展点。** `RunHooks`：on_llm_start/end、on_agent_start/end、on_handoff、on_tool_start/end。
出处：[Lifecycle](https://openai.github.io/openai-agents-python/ref/lifecycle/)。

### 5. Pi（pi.dev，Mario Zechner）

**分层。** 自称"a minimal, extensible agent harness that you can make your own"。
包：pi-coding-agent、pi-agent-core（工具调用和状态）、pi-ai（多模型）、pi-durable（持久化）、pi-tui。
出处：[pi-mono README](https://github.com/badlogic/pi-mono)。

**工具循环。** 消息进活动分支；用系统提示、历史、工具、模型设置组请求；流式收文字和工具调用；
逐个执行并记录；需要就再来一轮。"steering"消息在本轮之后插入，"follow-up"在待办做完之后。
出处：[How Pi works](https://github.com/earendil-works/pi/blob/main/packages/coding-agent/docs/how-pi-works.md)。

**上下文。** 自动压缩条件：`contextTokens > contextWindow - reserveTokens`。`reserveTokens` 默认 16,384。
从后往前数够 `keepRecentTokens`（默认 20,000）为切点。切点只能落在人、助手、bash 消息上，不能落在工具结果上。
摘要是固定结构。有目标、约束、进度、关键决定。有下一步、关键上下文、读过和改过的文件。
压缩存成 `CompactionEntry`，原消息还在会话树里。扩展能用 `session_before_compact` 换掉整个压缩逻辑。
出处：[Compaction](https://github.com/badlogic/pi-mono/blob/main/packages/coding-agent/docs/compaction.md)。

**记录。** 会话是 JSONL。每条有 ID 和父 ID，是一棵树。`/tree` 在树里走，`/fork` 从某条人话开新会话。
出处：[Sessions](https://github.com/earendil-works/pi/blob/main/packages/coding-agent/docs/sessions.md)、
[How Pi works](https://github.com/earendil-works/pi/blob/main/packages/coding-agent/docs/how-pi-works.md)。

**确认。** 没有内置的确认层。文档说：工具和扩展用 Pi 进程的权限跑；项目信任只管加载什么，不隔离工具调用。
出处：[Docs index](https://github.com/badlogic/pi-mono/blob/main/packages/coding-agent/docs/index.md)。

**扩展点。** 事件：`before_agent_start`、`tool_call`（能改输入、能拦）、`tool_result`、`context`、
`context_with_system`、`agent_end`、`session_start/shutdown`、`user_bash`。
`tool_call` 里可以看工具的 `destructiveHint`、`readOnlyHint`，可以调 `ctx.ui.confirm()` 问人。
文档明说：handler 出错就拦住工具，这是 fail-safe。
出处：[Extensions](https://github.com/badlogic/pi-mono/blob/main/packages/coding-agent/docs/extensions.md)。

### 6. Hermes（NousResearch hermes-agent）

**分层。** 主循环在 `agent/conversation_loop.py`。一个同步引擎管六件事。选后端、组提示、执行工具。重试、压缩、持久化。
工具注册表 `tools/registry.py`：70 多个工具，约 28 个工具集。每个工具文件 import 时自注册。
系统提示分三层。稳定层放身份和工具。上下文层放文件。易变层放记忆、画像、时间戳。
出处：[Architecture](https://hermes-agent.nousresearch.com/docs/developer-guide/architecture)。

**上下文。** `context_compressor.py` 把中间的回合摘要掉。
上下文文件（AGENTS.md 等）超限时截断，不摘要。留 70% 头、20% 尾。10% 写截断标记。
所有上下文文件先扫 prompt injection 再加载。
出处：[Context files](https://hermes-agent.nousresearch.com/docs/user-guide/features/context-files)。

**记忆。** `~/.hermes/memories/` 下两个文件。MEMORY.md 上限 2,200 字符。USER.md 上限 1,375 字符。
会话开始时冻结快照进系统提示。本会话改的下次才生效。
agent 用 `memory` 工具写：add、replace、remove。没有 read。写满了返回错误，让 agent 先合并再写。
每条写入都扫注入和外泄的样式。另有 `session_search` 全文搜过去的会话。
文档说：会话边界是记忆循环的触发点。消息平台上会话不断，循环就不转。建议 `/new` 切会话。
出处：[Memory](https://hermes-agent.nousresearch.com/docs/user-guide/features/memory)。

**确认。** `tools/approval.py` 按样式表识别危险命令。smart 模式用一个辅助模型分低风险和高风险，不确定的才问人。
问人有四个选项：这次、本会话、加进永久名单、拒绝。
有一份硬名单，任何模式都拦，YOLO 也拦。名单上有 `rm -rf /`、fork bomb、格式化挂载盘、写块设备。
人能写 `approvals.deny`，按 glob 无条件拦。
容器后端跳过危险命令检查，因为容器就是边界。
出处：[Security](https://hermes-agent.nousresearch.com/docs/user-guide/security)。

**记录。** 会话在 SQLite，带 FTS5 全文索引，记压缩前后的父子关系。
批过的命令记在 `~/.hermes/state.db`。`hermes approvals suggest` 从记录里提名单建议，自动排除破坏类。
MCP 的错误信息先去掉 token 再给模型。
出处：[Architecture](https://hermes-agent.nousresearch.com/docs/developer-guide/architecture)、
[Security](https://hermes-agent.nousresearch.com/docs/user-guide/security)。

**扩展点。** 扩展从 `~/.hermes/plugins/`、`.hermes/plugins/`、pip entry point 三处发现。
能注册工具、hook、CLI 命令。
出处：[Architecture](https://hermes-agent.nousresearch.com/docs/developer-guide/architecture)。

**设备相关。** 消息网关接 Telegram、Discord、Slack、WhatsApp、Signal、邮件、Home Assistant。
陌生人私聊先配对。一次性 8 位码，一小时有效。五次错锁一小时。
出处：[hermes-agent README](https://github.com/NousResearch/hermes-agent)、
[Security](https://hermes-agent.nousresearch.com/docs/user-guide/security)。

### 7. OpenHands

**分层。** Agent、EventStream、Runtime（Docker、Local、Remote）、Action Execution Server。
动作和观察在 EventStream 上来回。
出处：[Backend architecture](https://docs.openhands.dev/usage/architecture/backend)。

**确认。** 三种策略：`AlwaysConfirm`、`NeverConfirm`、`ConfirmRisky`。
风险四级：LOW、MEDIUM、HIGH、UNKNOWN。
`LLMSecurityAnalyzer` 让模型在生成动作时顺带标风险。另有按正则的确定性分析器。
`EnsembleSecurityAnalyzer` 合几个分析器，取最高。
要问时会话进入 `WAITING_FOR_CONFIRMATION`。拒绝时带一句理由，agent 收到理由再想别的办法。
出处：[Security & action confirmation](https://docs.openhands.dev/sdk/guides/security.md)。

**上下文。** `LLMSummarizingCondenser`：事件数超过 `max_size` 就摘要。前 `keep_first` 条永远留。
出处：[Context condenser](https://docs.openhands.dev/sdk/guides/context-condenser.md)。

**记忆。** 两层：`~/.openhands/memory/`（跨项目）和 `<workspace>/.openhands/memory/`（本仓库）。
每层一个 MEMORY.md 加按天的日志。只有 MEMORY.md 进提示，两层合计约 6,000 字符。默认关，要 `load_memory=True`。
系统提示告诉 agent 不要存 secret。
出处：[Persistent memory](https://docs.openhands.dev/sdk/guides/persistent-memory.md)。

### 8. Goose（Block）

四种模式：完全自主、手动批准、智能批准、只聊天。
智能批准：只读工具直接跑，写和破坏类的问。
读写分类由模型供应商判断，文档说是"best effort"。
每个工具能单独设：Always Allow、Ask Before、Never Allow。
出处：[Permission modes](https://goose-docs.ai/docs/guides/managing-tools/goose-permissions)、
[Tool permissions](https://goose-docs.ai/docs/guides/managing-tools/tool-permissions)。

### 9. 横向对照

| | 确认分几档 | 分档靠什么 | 任何模式都不放的事 | 第二个模型审 | 上下文压缩 | 记忆上限 | 全文记录 |
|---|---|---|---|---|---|---|---|
| Claude Code | 只读 / Bash / 改文件 / 网 | 工具类型 + 规则 | 删关键路径 | 有（auto 模式） | 自动 + 指令 | 200 行 / 25 KB | JSONL，30 天 |
| Codex | read-only / workspace-write / full | sandbox + 策略 | 没找到 | 有（auto review） | 阈值 | 没写 | save-all / none |
| Agents SDK | 工具自定 `needs_approval` | 按次调用的函数 | 没有 | 没有 | limit / 压缩会话 | 无 | trace |
| Pi | 没有内置 | 扩展自己看 annotation | 没有 | 没有 | 阈值 + 结构化摘要 | 无 | JSONL 树 |
| Hermes | 危险样式 + 四选项 | 样式表 + smart 模型 | 硬名单 | 有（smart） | 摘要中段 | 2,200 字符 | SQLite |
| OpenHands | LOW / MEDIUM / HIGH | 模型标 + 正则 | 没找到 | 有 | keep_first + 摘要 | 6,000 字符 | 事件流 |
| Goose | 读 / 写 | 模型供应商判断 | Never Allow | 有（smart） | 没查 | 没查 | 没查 |
| 擎 | 本地 / 远端 / 不可逆 | 能力自报 | 不可逆档无常设授权 | 没有 | 没有长上下文 | 无上限 | 账本 + model_calls |

---

## 二、设备场景有什么不同

### 1. Humane Ai Pin

一手来源只剩发布会的新闻稿。`humane.com` 现在解析不到（2026-10-07 实测）。
新闻稿里的设计：设备"only activates upon user engagement and does not employ 'wake words'"；
一盏 Trust Light，传感器一开就亮，由一块独立的隐私芯片管；
Laser Ink 把内容投到手掌；系统叫 Cosmos，有一条"Ai Bus"把请求送到合适的模型或服务。
出处：[Humane 发布新闻稿（共同通信 PR Wire 转载）](https://kyodonewsprwire.jp/release/202311102602)。

第一方的失败分析没找到。这份调研不用二手总结。

和擎的对应：擎的灯环"听"态是同一件事。擎没有独立隐私芯片；MCU 管灯、键、静音。
擎的静音态是"麦克风断开"，比 Humane 的灯多一步。

### 2. Rabbit r1

**交互。** 按住 PTT 键说话，松开结束。单按休眠，双按开相机。
设备是"a native physical channel"，进的是云端的 OS3。大多数功能要联网。
出处：[r1 user manual](https://rabbit.tech/manual)。

**动作在哪跑。** LAM playground 是通用网页 agent，动作经 webdriver 在云端跑。
teach mode 让人在 rabbithole 网页上示范一遍，之后在 r1 上回放。
出处：[rabbit updates](https://www.rabbit.tech/updates)。

**事故。** 2024-06-25 一个群体公开了内部代码里的 API key。
rabbit 的调查说：key 写在源码里；一名员工泄露；当天轮换了 key；加速迁移到 AWS Secrets Manager；
加了自动检查防止 secret 进代码；请第三方审计代码。
出处：[rabbit security investigation](https://rabbit.tech/security-investigation-062524)。

和擎的对应：擎有一条铁规矩，任何 key 不进仓库、不进日志。说的正是这件事。
r1 把动作放在云端浏览器里。设备只送话和收结果。擎把守门人、账本、授权放在本机。这是方向上的不同。
r1 的公开资料没写动作做之前怎么确认。

### 3. Home Assistant

**分层。** 模型只能通过 Assist API 做事。Assist API 建在 intent 上，文档叫它"our smallest API"。
"no administrative tasks can be performed"。
自定义集成的工具可以带 `ToolAnnotations`：`destructive`、`read_only`、`idempotent`。
出处：[LLM API](https://developers.home-assistant.io/docs/core/llm/)、
[AI agents for the smart home](https://www.home-assistant.io/blog/2024/06/07/ai-agents-for-the-smart-home)。

**先确定性，后模型。** 句子匹配先处理命令，处理不了的才给模型。
设置项"prefer handling commands locally"：本地能答的本地答，没有人格，但快。
出处：[AI agents for the smart home](https://www.home-assistant.io/blog/2024/06/07/ai-agents-for-the-smart-home)、
[Create a personality with AI](https://www.home-assistant.io/voice_control/assist_create_open_ai_personality/)。

**边界靠"暴露"。** 哪些设备给语音管，人逐个勾。
文档说这是为了"avoid that sensitive devices, such as locks and garage doors, can inadvertently be controlled by voice commands"。
出处：[Exposing devices to Assist](https://www.home-assistant.io/voice_control/voice_remote_expose_devices/)。

**原则。** 模型会"hallucinate"，输出"cannot be completely trusted"。
AI 是工具，不管"mission-critical things"。本地优先，AI 可以不开。
出处：[AI agents for the smart home](https://www.home-assistant.io/blog/2024/06/07/ai-agents-for-the-smart-home)、
[Building the AI-powered local smart home](https://www.home-assistant.io/blog/2025/09/11/ai-in-home-assistant)。

和擎的对应：擎的意图匹配就是"先确定性"。擎的能力白名单对应"暴露"。
Home Assistant 没有"做之前按键"这一步。它靠不暴露锁来避免事故。擎靠不可逆档。

### 4. Open Interpreter 01

客户端-服务端。ESP32 的轻客户端加一个服务端。语音进，模型想，代码跑。
README 自己写："This experimental project is under rapid development and lacks basic safeguards."
出处：[OpenInterpreter/01](https://github.com/OpenInterpreter/01)。

### 5. 机器人上的 agent 层

ROSClaw 在模型和执行器之间放一层。这层做执行前校验，范围可配置。这层也做结构化的审计记录。
论文测了不同模型在同一条指令下的表现。越界动作的提出率差 4.8 倍。
出处：[ROSClaw（arXiv 2603.26997）](https://arxiv.org/abs/2603.26997)。

ROSA（NASA JPL）和 RAI（RobotecAI）都是 ROS 2 上的 agent 框架。
仓库首页没写确认机制的细节。这里不展开。
出处：[nasa-jpl/rosa](https://github.com/nasa-jpl/rosa)、[RobotecAI/rai](https://github.com/RobotecAI/rai)。

### 6. 平台级的确认接口

**Apple App Intents。** `requestConfirmation()` 的文档一句话：
"Call this method before performing any work that might be destructive or unsafe."
人取消就抛错，动作不做。确认的界面由系统画，app 只提供文字。
出处：[requestConfirmation()](https://developer.apple.com/documentation/appintents/appintent/requestconfirmation())。

**Alexa。** `Dialog.ConfirmIntent` 把整条意图念一遍让人确认。状态 NONE、CONFIRMED、DENIED。
人拒绝两次就结束会话。文档提醒：只在必要时确认。不要用"are you sure"烦人。
出处：[Dialog interface reference](https://developer.amazon.com/en-US/docs/alexa/custom-skills/dialog-interface-reference.html)。

**MCP 规格。** 应"always be a human in the loop with the ability to deny tool invocations"。
客户端应在敏感操作前问人。调用前给人看输入。记录工具使用以便审计。
工具的 annotation "MUST" 当作不可信，除非来自可信的服务端。
出处：[MCP Tools 规格](https://modelcontextprotocol.io/specification/2025-06-18/server/tools)。

### 7. 设备场景和桌面 harness 的差别（从上面归纳）

| 项 | 桌面 harness | 设备 |
|---|---|---|
| 隔离的对象 | 文件系统、网络 | 物理世界。没有 sandbox |
| 撤销 | git、文件快照 | 发出去的消息、花的钱撤不了 |
| 确认走哪条路 | 终端里按 y | 实体键、触摸、嘴上说。只有实体键模型碰不到 |
| 旁边的人 | 没有 | 有。Trust Light 是给旁人看的 |
| 会话边界 | 一个终端一个会话 | 没有自然边界。Hermes 说消息平台上记忆循环不转 |
| 上下文 | 几万到几十万 token | 一句话加几轮追问 |
| 离线 | 很少 | 常见。Home Assistant 先本地 |

---

## 三、多个项目独立得出的原则

每条给出至少两个独立来源。

1. **拒绝名单压过一切。** Claude Code：deny 规则在 bypass 模式也生效。hook 批了也拦。
   Hermes：硬名单连 YOLO 也拦。Goose：Never Allow。
   擎：不可逆档没有常设授权。但擎没有人写的名单。

2. **只读免问，写要问。** Claude Code 的工具类型表。Codex 的 `read-only` 模式。Goose 的智能批准。
   Home Assistant 的 `read_only` annotation。MCP 的 `readOnlyHint`。
   擎：本地档直接做。但擎的"本地"看的是可逆，不是只读。

3. **工具自报的风险不可信。** MCP 规格说 annotation "MUST" 当作不可信。
   Claude Code 对 MCP 工具默认问。擎 ADR 0003：app 自报，第三方 MCP 默认不可逆。

4. **先确定性代码，再给模型。** Home Assistant 句子匹配先走。
   Hermes 危险命令先查样式表，再给 smart 模型。OpenHands 正则分析器和模型分析器合用。取最高。
   擎：意图匹配先走，守门人不调模型。

5. **第二个模型只用来少问，不用来放行。** Claude Code 的分类器放不了 deny 规则禁的事。
   Hermes 的 smart 模式放不了硬名单。OpenHands 的 Ensemble 取最高风险。

6. **确认有"这次 / 本会话 / 以后都行 / 拒绝"。** Hermes 四选项。Claude Code "don't ask again"按仓库和命令记。
   OpenAI Agents SDK 的 `needs_approval` 可以按每次调用算。擎：A 这一次、B 以后都行、C 取消。

7. **压缩留最近几轮，前面换成结构化摘要。** Pi：`keepRecentTokens` 加固定结构的摘要，切点不落在工具结果上。
   OpenHands：`keep_first` 加摘要。Hermes：摘要中段。
   Anthropic：留决策和未解决的问题，丢工具输出。

8. **记忆小、agent 自己写、有上限、只是上下文。** Claude Code 200 行。Hermes 2,200 字符，写满报错。
   OpenHands 6,000 字符。Codex："不是规矩的唯一来源"。Claude Code："是上下文，不是强制配置"。
   擎：记忆有来源和范围，没有上限。授权在存储里，不在记忆里。这一点和别人一致。

9. **hook 出错就拦。** Claude Code：退出码 2 拦，JSON 翻不了案。Pi："A handler failure blocks the tool as a fail-safe."
   Codex：非托管 hook 要人先看过。

10. **全文记录，明文，追加，有保留期。** Claude Code JSONL 30 天。Pi JSONL 树。Hermes SQLite 加全文索引。
    OpenAI trace 有"不含敏感数据"开关。MCP 规格说要记工具使用。

11. **secret 不进代码、不进记忆、不进模型。** rabbit 事故。Codex memories 生成时去 secret。
    Hermes 的 MCP 错误先去 token。OpenHands 提示 agent 不存 secret。擎：出门前替掉 secret。

12. **外来文本先扫再进提示。** Hermes 扫上下文文件和记忆写入。Codex 建议交互时不开全网络。
    擎：事件引出的回合不用常设授权、不改记忆。design-review 第五节已做。

13. **确认疲劳是已知问题。** Alexa 文档："avoid annoying the user with too many 'are you sure' prompts"。
    Claude Code 为此做了 auto 模式。Hermes 为此做了 `approvals suggest`。
    擎的 design-review 提了额度制。没有项目给出一手的实测数据。

14. **确认的界面归系统，不归 app。** Apple：app 调 `requestConfirmation()`，系统画。
    擎：问话卡只有守门人能发。

---

## 四、对照擎

### 1. 差距和值得借鉴的

| 差距 | 别人怎么做 | 对擎的意思 |
|---|---|---|
| 风险档按能力定，不按调用 | Claude Code 规则按参数匹配；Agents SDK `needs_approval(ctx, args)`；OpenHands 模型按动作标 | 给 `ToolSpec` 留 `risk_of(args)`。design-review 第四节第 2 条说过。多个项目独立做了 |
| 没有人写的"永远不许"名单 | Claude Code deny；Hermes `approvals.deny` 和硬名单；Goose Never Allow | 控制台加一份名单：能力名或参数样式。守门人先查它，再查授权 |
| 没有全文记录 | Claude Code、Pi、Hermes 都存全文 | 四个问题要证据。账本只记动作。模型说了什么、工具回了什么，现在没存。可穿戴要考虑空间和隐私 |
| 记忆没有上限、写入不扫 | Hermes 2,200 字符加注入扫描；OpenHands 6,000 字符 | 给共享记忆一个字符上限。写满让 agent 先合并。事件回合已禁写，人说的那条路还没扫 |
| 第三方 MCP 只认 `_meta.qing` | MCP 标准 annotation：`readOnlyHint`、`destructiveHint`；Home Assistant 用同样三个 | 没有 `_meta.qing` 时读标准 annotation 定档。仍按"不可信"处理：只能升档，不能降档 |
| 没有"做完检查"这一步 | Anthropic：收集、做、检查三步循环 | design-review 第二节第 6 条：念出的数字要在工具结果里出现过 |
| 等按键的状态不落盘 | Agents SDK `RunState.to_json()` | 现在超时就不做。够用。记一笔，以后计时持久化时一起看 |
| 工具结果没有截断 | Claude Code 25,000 token；Anthropic 建议分页和 `concise` | 日历 22 条重复事件已经展开过。能力返回加 `concise` 选项，大的结果截断 |

两条借鉴，不算差距：

- Hermes 的观察：消息平台上会话不断，记忆循环不转。擎的追问窗口关掉就是会话边界。这是个优点，写进文档。
- Pi 的切点规矩：压缩不能切在工具调用和结果之间。擎以后做人格的长上下文时照做。

### 2. 擎不同、但有道理的

| 擎的做法 | 别人 | 为什么有道理 |
|---|---|---|
| 不可逆档只认实体键 | 没有一个 harness 有模型碰不到的确认路径。MCP 规格只说"SHOULD"有人在环 | 桌面上终端就是可信路径。设备上只有硬件线路是。design-review 第四节第 1 条 |
| 守门人不调模型 | Claude Code、Hermes、OpenHands、Goose 都用第二个模型审 | 他们的第二个模型只用来少问。擎的本地档本来就不问。擎少的是"少问"，不是"放行"。离线时守门人照常工作 |
| 账本记 `on_behalf_of`、`confirmed_by`、`effect` | 全文记录记的是消息和调用，不记"谁按的键"和"留了什么痕迹" | 四个问题里第三个（人在不在乎看得见）要这几个字段。全文记录答不了 |
| 隔离的是能力提供方（app 进程），不是命令 | Codex 隔离每条命令；Pi 不隔离 | 设备上没有"命令"。动作的后果在物理世界。能隔离的只有谁能碰什么硬件、什么网 |
| 没有长对话上下文 | 都有压缩 | 语音一句话一个回合。追问窗口带几轮就够。等人格要长上下文再做 |
| 事件回合不用常设授权 | 没找到对应的设计 | 外来文本引出的回合和人开口的回合分开。这是擎自己从评审里得出的 |
| 能力说明书带 `preview` 模板 | Apple App Intents 让 app 给确认的文字 | 一样的思路。确认时念的话由能力写，由系统念 |

### 3. 一句话

在"确认"这件事上，擎比调研过的所有 harness 做得多。擎在"记录"和"按调用算风险"上落后。
设备场景的一手资料几乎没有。擎跑两周之后记下的答案，本身就会是一手资料。

---

## 五、建议 dragon 定的三个问题

1. **风险档要不要按调用算。** 现在 `ToolSpec.risk` 是能力的属性。
   Claude Code、Agents SDK、OpenHands 都按每次调用算。
   选项：能力自己实现 `risk_of(args)`，默认返回声明的档；或者守门人按参数样式升档。
   两边都改 `ToolSpec`。板子到之前改便宜。

2. **要不要存全文。** 模型的输入输出、工具的返回，现在不落盘。
   四个问题的证据需要它。可穿戴的隐私和状态盘空间反对它。
   折中：只存 `model_calls` 的摘要加工具结果的前 N 字节。保留期七天。控制台能看能删。

3. **"永远不许"名单和打扰额度要不要进三档模型。** 现在三档加常设授权。
   别人都有人写的拒绝名单。design-review 提了额度替次数。
   加了就是：名单 → 风险档 → 授权 → 额度。四层。守门人还是确定性的。
   不加就要在板子上验证"一天按十次"之后再说。
