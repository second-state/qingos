# Pi agent 工具包调研（代码层）

调研日期：2026-10-22。代码：`github.com/earendil-works/pi`，main 分支 commit `58c0b02`（2026-10-22），coding-agent 版本 1.4.0。
下面的路径都相对这个仓库。行数用 `wc -l` 量，只算 `src/**/*.ts`，带测试以外的全部代码。

## 1. 包的布局

| 包（npm 名） | 作用 | src 行数 |
|---|---|---|
| `packages/ai`（`@earendil-works/pi-ai`） | 统一的 LLM 接口 | 约 27,900（其中 `src/api/` 约 13,600，`src/providers/` 约 3,800，模型表是生成的） |
| `packages/agent`（`pi-agent-core`） | agent 循环和状态 | **约 2,540** |
| `packages/coding-agent`（`pi-coding-agent`） | CLI、会话、压缩、扩展、技能 | 约 76,000 |
| `packages/tui`（`pi-tui`） | 终端界面 | 约 19,600 |
| `packages/mcp` | 独立的 MCP 客户端 | 约 3,300 |
| `packages/codemode` | 沙箱里跑 JS，只能调注入的工具 | 约 3,000 |
| `packages/durable`、`env`、`chord`、`telemetry`、`evals` | 持久运行时、远程执行、插件宿主、遥测、评测 | 合计约 47,000 |

来源：各包 `package.json` 的 `description`。

**最小核心**是 `pi-ai` + `pi-agent-core`。`pi-agent-core` 只有五个文件：
`agent-loop.ts`（959 行，循环本身）、`agent.ts`（623 行，有状态的包装和两个队列）、`types.ts`（539 行）、`proxy.ts`（393 行）、`stream-fn.ts`。
会话存储、压缩、扩展、技能、系统提示都**不在核心里**，都在 `coding-agent`。`coding-agent/src/core/agent-session.ts` 一个文件就有 4,458 行。

## 2. agent 循环（`packages/agent`）

**消息**：`AgentMessage = Message | CustomAgentMessages[keyof CustomAgentMessages]`（`types.ts`）。
`Message` 来自 pi-ai：system、user、assistant、toolResult。app 用 TypeScript 的声明合并加自己的消息种类。
每次调模型前，`convertToLlm(messages)` 把 AgentMessage 换成模型认识的 Message，UI 用的消息在这里滤掉。
`transformContext` 在它之前，可以剪裁上下文。两个回调都规定"不能抛异常"。

**系统提示和工具声明放在记录里**：系统消息带 `sections` 和 `toolsAdded/toolsRemoved`。
`AgentState.systemPrompt` 只读，"从记录里的系统消息重放出来"；工具集变了，循环在下一次请求前补一条系统消息告诉模型（`types.ts` 的 `AgentState` 注释）。

**事件**（`AgentEvent`，`types.ts`）：
`agent_start / agent_end`、`turn_start / turn_end`、`message_start / message_update / message_end`、
`tool_execution_start / tool_execution_update / tool_execution_end`。一个 turn = 一次模型回答 + 它的工具调用。

**工具**：`AgentTool` = `Tool`（名字、说明、TypeBox schema）+ `label` + `execute(toolCallId, params, signal, onUpdate)`。
结果是 `{ content, details, isError?, terminate?, structuredContent? }`。`content` 给模型，`details` 给 UI 和日志。

**并行还是串行**：`ToolExecutionMode = "sequential" | "parallel"`，默认 `"parallel"`。
并行的意思是"先按顺序逐个准备（校验参数、跑 `beforeToolCall`），放行的再并发执行"。
`tool_execution_end` 按完成顺序发，toolResult 消息按模型给出的顺序写回。单个工具能用 `executionMode` 强制串行。
coding-agent 里 edit/write 另有按文件真实路径排队的锁（`coding-agent/src/core/tools/file-mutation-queue.ts`）。
`stopReason === "length"` 时这一批工具调用全部判失败，不执行（`agent-loop.ts` 约 270 行）。

**拦截点**（都在 `AgentLoopConfig`）：
- `beforeToolCall` 返回 `{ block: true, reason }`，循环生成一条错误结果给模型。
- `afterToolCall` 能改结果的 content、details、isError。
- `prepareRequest`（每次请求前，可换上下文、模型、思考档）、`prepareNextTurn`、`finishTurn`（返回 `{action:"end"}` 就结束）。
- `getApiKey(provider)` 每次调用前取 key。

**插话和后续**：`Agent.steer(msg)` 进 steering 队列，`Agent.followUp(msg)` 进 follow-up 队列（`agent.ts` 308、313 行）。
循环在一个 turn 的工具都执行完以后取 steering 消息，插到下一次请求前；"当前这条回答的工具调用不跳过"。
follow-up 只在 agent 本来要停的时候取（`agent-loop.ts` 311 行）。队列模式 `"all" | "one-at-a-time"`，coding-agent 默认一次一条（`docs/settings.md`）。
正在跑时再调 `prompt()` 会报错，要求改用 `steer()` 或 `followUp()`（`agent.ts` 385 行）。

**中止**：`Agent.abort()` 触发 AbortController；信号传给模型流和每个工具；工具没开始的直接得到 "Operation aborted" 结果。

**结束条件**（`agent-loop.ts` 188–330 行）：外层 `while(true)`，内层在"还有工具调用或有待插消息"时转。
模型回 `error` / `aborted` 立刻发 `turn_end`、`agent_end` 退出；没有工具调用、没有 steering、没有 follow-up 时退出。
一批工具全部标了 `terminate` 也提前停。StreamFn 的约定是**不抛异常**，失败编码成 `stopReason: "error"` 的消息。

## 3. 会话存储

来源：`packages/coding-agent/docs/session-format.md`、`src/core/session-manager.ts`（2,013 行）。

- JSONL，一行一个条目。第一行是 `{"type":"session","version":3,...}` 头。
- 每个条目有 `id`、`parentId`，组成**一棵树**。分支写在同一个文件里，不新建文件。
- 条目种类：`message`、`model_change`、`thinking_level_change`、`usage`、`compaction`、`context_edit`（只改以后给模型的内容，原记录不动）、
  `branch_summary`、`custom`（扩展的状态，不进上下文）、`custom_message`（扩展插的消息，进上下文）、`label`、`session_info`。
- 位置：`~/.pi/agent/sessions/--<路径>--/<时间>_<id>.jsonl`。
- 恢复：`pi --continue` 开当前目录最近的会话，`--resume` 选一个，`--session <id>` 直接指定（`docs/sessions.md`）。
  恢复时从当前叶子沿 `parentId` 走到根，得到这一支，再按压缩条目替换（"Context Building" 一节）。
- `/tree` 在同一文件里换分支，可选让模型总结离开的那支；`/fork` 另起一个文件，头里记 `parentSession`。
- 老格式加载时自动迁移（v1 线性 → v2 树 → v3）。

## 4. 上下文压缩

来源：`packages/coding-agent/docs/compaction.md`、`src/core/compaction/compaction.ts`（1,104 行）。压缩**不在核心循环里**，靠 `prepareNextTurn` 接进去。

- **触发**：`contextTokens > contextWindow - reserveTokens`，`reserveTokens` 默认 16,384。
  多轮运行里，工具结果写回之后、下一次请求之前检查。模型报上下文溢出时，压缩后重试一次。也能手动 `/compact [说明]`。
- **切点**：从最新往回累加估算的 token，到 `keepRecentTokens`（默认 20k）为止。
  合法切点：user、assistant、bashExecution、custom 消息。**不在 toolResult 上切**，工具结果跟着它的调用。
  一段用户回合本身超过预算时，切在回合中间的 assistant 消息上，前半段单独总结，再和历史总结合并。
- **总结**：调模型，固定的 Markdown 结构：Goal、Constraints & Preferences、Progress（Done/In Progress/Blocked）、Key Decisions、Next Steps、Critical Context，
  后面附读过和改过的文件列表。已有总结时用 `UPDATE_SUMMARIZATION_PROMPT` 增量更新（`compaction.ts` 507、577 行）。
- **落盘**：追加 `compaction` 条目，带 `summary`、`firstKeptEntryId`、`tokensBefore`、总结用掉的 `usage`、压缩点的完整系统消息。原条目不删。
- 扩展可以接 `session_before_compact` 自己做总结（`fromHook`）。

## 5. 扩展、技能、提示模板、系统提示

**扩展**（`docs/extensions.md`、`src/core/extensions/types.ts` 2,304 行）：一个 TS 文件默认导出 `function (pi: ExtensionAPI)`。
放在 `~/.pi/agent/extensions/` 或项目 `.pi/extensions/`，用 jiti 直接加载，不用编译。扩展和 pi 同进程、同权限。
- 能接的事件：`input`、`before_agent_start`（改提示段、改工具集）、`context`、`context_with_system`、`before_provider_headers`、
  `before_provider_request`（改发出去的原始请求）、`after_provider_response`、`tool_call`、`tool_result`、`turn_*`、`agent_*`、
  `agent_before_settle`、`agent_settled`、`session_*`、`project_trust`、`resources_discover`。
- **能拦工具调用**：`tool_call` 返回 `ToolCallEventResult { block?, reason?, terminate? }`；改参数是直接改 `event.input`（`types.ts` 1454 行）。
  `tool_result` 能改写结果。
- 能加：`registerTool`、`registerCommand`、`registerShortcut`、`registerFlag`、`registerProvider`、`registerMcpServer`、`registerVirtualModel`、渲染器。
  能发消息 `sendUserMessage / sendMessage`，能存状态 `appendEntry`（进 `custom` 条目）。
- 多个处理函数按加载顺序串起来跑。

**技能**（`docs/skills.md`、`src/core/skills.ts`）：实现 Agent Skills 规范（agentskills.io），目录里一个 `SKILL.md`，前置 `name`、`description`。
**渐进披露**：启动时只把名字、说明、路径放进系统提示；模型需要时自己用 read 读 `SKILL.md`。`/skill:name` 强制加载。
`disable-model-invocation: true` 只允许手动调。也认 `~/.agents/skills/`、`.agents/skills/`。

**提示模板**：`docs/prompt-templates.md`，Markdown 文件变成 `/名字` 命令（未细读，未核到参数规则）。

**系统提示**（`src/core/system-prompt.ts` 229 行，`buildSystemPromptSections`）：按名字分段，每段 `<名字>…</名字>` 包起来：
`preamble`（一句"You are an expert coding assistant operating inside pi…"）、`tools`（每个工具一行说明）、`rules`、`docs`（指向 pi 自己的文档，问到才读）、
`addendum`（`APPEND_SYSTEM.md`）、`project_context`（上下文文件）、`skills`、`cwd`、扩展加的段。
`.pi/SYSTEM.md` 整个替换默认提示。上下文文件每个目录按顺序取第一个存在的：`AGENTS.override.md`、`AGENTS.md`、`CLAUDE.md`（`resource-loader.ts` 185 行），从祖先目录一路收集。
段变了只发**补丁**系统消息（`diffSystemPromptSections`），对提示缓存友好。

## 6. 统一的 LLM 接口（pi-ai）

- 两层：`Api`（线上协议，如 `anthropic-messages`、`openai-completions`、`openai-responses`、`google-generative-ai`、`bedrock-converse-stream`、`mistral-conversations`）
  和 provider（具体厂商，配 URL、鉴权、模型表）。很多厂商共用 `openai-completions`。`src/types.ts` 64 行。
- 注册接口（`src/compat.ts` 85 行）：`ApiProvider { api, stream, streamSimple }`，`registerApiProvider()`。各协议实现懒加载（`*.lazy.ts`）。
- 流式事件统一（`types.ts` 814 行）：`start`、`text_*`、`thinking_*`、`toolcall_start/delta/end`、`done`、`error`。
  `StopReason = "pending" | "stop" | "length" | "toolUse" | "error" | "aborted" | "deferred"`。
- **换厂商接着聊**（`packages/ai/README.md` "Cross-Provider Handoffs"，`src/api/transform-messages.ts` 256 行）：
  user 和 toolResult 原样；同一模型的 assistant 原样（含思考块和签名）；**别的模型的思考块丢掉**；工具调用和文本保留。
  注意：作者 2025-11 的博客写的是思考块转成带 `<thinking>` 标签的文本，现在的 README 改成丢掉。
- **用量和花费**：每条 assistant 消息带 `Usage { input, output, cacheRead, cacheWrite, reasoning?, totalTokens, cost{…, total} }`（`types.ts` 459 行）；
  模型表带 `cost`（每百万 token 的价）。会话里 `usage` 条目记不进上下文的花费（如缓存预热），压缩总结的花费也记。

## 7. 作者自己说的设计理由

来源：Mario Zechner，《What I learned building an opinionated and minimal coding agent》，2025-11-30，https://mariozechner.at/posts/2025-11-30-pi-coding-agent/

- **工具少**：只给 read、write、edit、bash。理由：模型训练时见过 bash 和这类编辑工具，够用。grep/find/ls 有，但默认关。
  系统提示加工具定义控制在一千 token 以内；前沿模型已经被训练成懂 coding agent，不用长提示。
- **不用 MCP**：MCP 的工具说明每次会话都占一大块上下文。他更喜欢 CLI 工具加 README，需要时才读。
  **现状不同**：1.x 起 MCP 是内置扩展 `builtin:mcp`，可以关（`CHANGELOG.md` 459、473 行；`docs/mcp.md`）。
- **不弹权限确认**：能写代码、跑代码的 agent，确认框挡不住；他称别家的做法 "mostly security theater"。要隔离就进容器。
  现在的 `docs/security.md` 也这样写：pi 不在每次工具调用前请求批准，边界靠操作系统或虚拟化。
- **不做子 agent**：子 agent 是黑箱，上下文传不过去，看不见它在做什么。需要时另开会话，或让 pi 通过 bash 调自己。
- **不做计划模式、待办**：写一个 Markdown 文件，人和模型都能看、能改。待办列表让模型更乱。
- **不做后台 bash**：用 tmux，人能看、能接进去。
- 核心观点：上下文工程最要紧；不往上下文里塞人看不见的东西。

## 8. 升级和不 fork 的定制

- `pi update` 升级 pi 本身；`pi update --extensions` 升级装的包；`pi update --models` 刷模型表（`docs/cli.md` 271–283 行）。
- **pi 包**（`docs/packages.md`）：一个目录或 npm 包，里面放 `extensions/`、`skills/`、`prompts/`、`themes/`。
  `pi install npm:…@版本 | git:…@tag | ./本地路径`。带版本号的固定住；声明写进 `~/.pi/agent/settings.json` 或项目 `.pi/settings.json`。
  `pi -e <源>` 只这一次加载。
- 项目里的扩展、技能、MCP 配置要先通过"项目信任"才加载（`docs/security.md`）。
- 扩展能 `ctx.reload()` 热换整个扩展运行时，不重启进程（`docs/extensions.md`）。
- 内置的东西（mcp、codemode、tool-search、llama.cpp）也是扩展，能逐个关（`CHANGELOG.md` 459 行）。
- 嵌入方式四种：交互、print/JSON、RPC（stdin/stdout JSON，`docs/rpc.md`）、SDK `createAgentSession()`（`docs/sdk.md`）。

## 9. OpenClaw 怎样用 Pi

- pi 的 README 只说 OpenClaw 是"real-world integration"，给了链接，没说调哪个 API（`README.md` 21 行）。
- 看 OpenClaw 仓库：2026-03 的 `CHANGELOG/2026.3.13.md` 还在升 `@mariozechner/pi-agent-core`、`pi-ai`、`pi-coding-agent`、`pi-tui` 到 0.58.0。
- 现在的 `package.json` 只依赖 `@earendil-works/pi-tui` 1.2.0。`src/agents/runtime/index.ts` 注释写着 "OpenClaw-owned agent runtime facade"，
  导出 `Agent`、`compact`、`prepareCompaction`、`generateSummary` 这些和 pi 同名的东西；`src/agents/sessions/sdk.ts` 有自己的 `createAgentSession`、`AgentSession`、`ExtensionRunner`。
  推断：OpenClaw 曾经按 SDK 方式嵌 pi（`createAgentSession` 这一层），后来把这层代码收进了自己的仓库。何时、为什么收进去：**未核到**。

## 未核到

- 提示模板的参数语法细节。
- `packages/durable`（持久任务）和 `agent-loop` 的关系，没读。
- OpenClaw 不再依赖 pi-agent-core 的原因。
