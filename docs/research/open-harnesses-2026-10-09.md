# 开源的 agent harness 和 SDK（2026-10-09）

> 调研日期：2026-10-09。只用一手资料：GitHub 仓库首页、LICENSE 文件、README、官方文档站。
> 许可证和语言用 GitHub API（`gh api repos/<owner>/<repo>` 的 `license.spdx_id`、`language`）核过。
> 每条结论后面带出处。查不到的写「没查到」。
> 2026-10-07 的调研（agent-harness-survey-2026-10-07.md）已经看过八家。这份只补许可证、语言和接口细节。
> 术语按 CONTEXT.md。说别的项目时，"工具"指它们的 tool 定义；说擎时用"能力"。

## 一句话结论

十四个项目里，十三个用 MIT 或 Apache-2.0。只有 Anthropic 的两样不开源：Claude Code 本体和 TypeScript 版 Agent SDK。
Rust 的只有两家：Codex 和 Goose。其余是 Python 和 TypeScript。
完整的 harness（有工具循环，也有确认）有七家：Codex、Claude Code、OpenHands、Goose、Hermes、ADK、Pydantic AI。
Agents SDK、LangGraph、smolagents、Pi 把确认交给使用者自己写。

## 总表

| 名字 | 谁 | 许可证 | 语言 | 完整的 harness | 出处 |
|---|---|---|---|---|---|
| OpenAI Agents SDK（Python） | OpenAI | MIT | Python | 否。有 guardrail，确认要自己写 | [仓库](https://github.com/openai/openai-agents-python) |
| OpenAI Agents SDK（JS） | OpenAI | MIT | TypeScript | 否。README 列了 human in the loop，细节没核 | [仓库](https://github.com/openai/openai-agents-js) |
| Codex CLI | OpenAI | Apache-2.0 | Rust | 是。审批策略加隔离策略 | [仓库](https://github.com/openai/codex) · [配置](https://learn.chatgpt.com/docs/config-file/config-reference) |
| Claude Agent SDK（Python） | Anthropic | MIT | Python | 是。靠打包进去的 Claude Code | [仓库](https://github.com/anthropics/claude-agent-sdk-python) |
| Claude Agent SDK（TypeScript） | Anthropic | 不开源。Commercial Terms | TypeScript | 是。同上 | [仓库](https://github.com/anthropics/claude-agent-sdk-typescript) |
| Claude Code | Anthropic | 不开源。All rights reserved | 没查到（仓库里只有 plugins） | 是 | [仓库](https://github.com/anthropics/claude-code) · [LICENSE](https://github.com/anthropics/claude-code/blob/main/LICENSE.md) |
| OpenHands | OpenHands | MIT | 主仓库 TypeScript；SDK Python | 是。确认策略加风险分析 | [主仓库](https://github.com/OpenHands/OpenHands) · [SDK](https://github.com/OpenHands/software-agent-sdk) |
| Google ADK | Google | Apache-2.0 | Python；另有 Java、Go | 是。工具确认加六个回调 | [adk-python](https://github.com/google/adk-python) · [adk-java](https://github.com/google/adk-java) · [adk-go](https://github.com/google/adk-go) |
| Pi | badlogic（Mario Zechner） | MIT | TypeScript | 否。没有内置确认 | [仓库](https://github.com/badlogic/pi-mono) · [pi.dev](https://pi.dev) |
| Hermes agent | Nous Research | MIT | Python（另有 TypeScript） | 是。危险命令要人批 | [仓库](https://github.com/NousResearch/hermes-agent) · [security](https://hermes-agent.nousresearch.com/docs/user-guide/security/) |
| Goose | Block | Apache-2.0 | Rust（桌面端 TypeScript） | 是。四种确认方式加三级工具设置 | [仓库](https://github.com/block/goose) |
| smolagents | Hugging Face | Apache-2.0 | Python | 否。靠隔离执行，不问人 | [仓库](https://github.com/huggingface/smolagents) |
| Microsoft Agent Framework | Microsoft | MIT | Python；C#/.NET | 没核到确认部分 | [仓库](https://github.com/microsoft/agent-framework) |
| LangGraph | LangChain | MIT | Python | 否。有 interrupt，确认要自己搭 | [仓库](https://github.com/langchain-ai/langgraph) |
| Pydantic AI | Pydantic | MIT | Python | 是。`requires_approval` 内置 | [仓库](https://github.com/pydantic/pydantic-ai) · [deferred tools](https://pydantic.dev/docs/ai/tools-toolsets/deferred-tools/) |

「完整的 harness」的定义：框架自己跑工具循环，并且自带「做之前问人」的机制。

## 各家细节

### 1. OpenAI Agents SDK

MIT。Python 版和 JS 版各一个仓库。
README 把 Agent 定义为「带 instructions、tools、guardrails、handoffs 的 LLM」。
Handoff 是把任务交给另一个 agent。Guardrail 是输入和输出的检查。
Session 自动保管对话历史。Tracing 记录每次运行，用来看和调试。
JS 版多了 Sandbox Agents、Realtime Agents 和 Human in the loop 三项。
出处：[openai-agents-python](https://github.com/openai/openai-agents-python) · [openai-agents-js](https://github.com/openai/openai-agents-js)

### 2. OpenAI Codex CLI

Apache-2.0。GitHub 统计 Rust 占 73.9 MB，远超其他语言。`codex-rs/` 是一个 Cargo 工作区。
里面有 `sandboxing`、`linux-sandbox`、`windows-sandbox-rs`、`bwrap`、`execpolicy` 等 crate。
配置项 `approval_policy` 取值：`on-request`、`never`，或 `{ granular = { sandbox_approval, rules, mcp_elicitations, request_permissions, skill_approval } }`。
`untrusted` 已经不支持。`on-failure` 已弃用。
配置项 `sandbox_mode` 取值：`read-only`、`workspace-write`、`danger-full-access`。
`[sandbox_workspace_write]` 下有 `writable_roots`、`network_access`、`exclude_tmpdir_env_var`、`exclude_slash_tmp`。
macOS 用系统的 Seatbelt。Linux 和 WSL2 用 bubblewrap；没有 bwrap 就用自带的辅助程序。
出处：[仓库](https://github.com/openai/codex) · [config reference](https://learn.chatgpt.com/docs/config-file/config-reference) · [sandboxing](https://learn.chatgpt.com/docs/sandboxing)

### 3. Anthropic Claude Agent SDK 和 Claude Code

Python SDK 是 MIT，LICENSE 文件第一行是「MIT License」。README 另说使用受 Commercial Terms of Service 约束。
Python SDK 自带 Claude Code CLI：README 说「The Claude Code CLI is automatically bundled with the package」。
可以用 `ClaudeAgentOptions(cli_path=...)` 换成别的 CLI。
TypeScript SDK 的 LICENSE.md 只有一句：「© Anthropic PBC. All rights reserved. Use is subject to Anthropic's Commercial Terms of Service.」GitHub API 的 license 字段为空。它不开源。
Claude Code 本体不开源。`anthropics/claude-code` 的 LICENSE.md 和 TypeScript SDK 一样，All rights reserved。
README 说这个仓库放的是 Claude Code plugins，没说放了 CLI 的源码。
出处：[claude-agent-sdk-python](https://github.com/anthropics/claude-agent-sdk-python) · [Python LICENSE](https://raw.githubusercontent.com/anthropics/claude-agent-sdk-python/main/LICENSE) · [claude-agent-sdk-typescript](https://github.com/anthropics/claude-agent-sdk-typescript) · [TS LICENSE.md](https://raw.githubusercontent.com/anthropics/claude-agent-sdk-typescript/main/LICENSE.md) · [claude-code LICENSE.md](https://raw.githubusercontent.com/anthropics/claude-code/main/LICENSE.md)

### 4. OpenHands

MIT。主仓库现在叫 `OpenHands/OpenHands`，产品名 Agent Canvas，语言以 TypeScript 为主。
agent 本身在 `OpenHands/software-agent-sdk`（MIT，Python），README 说它是 CLI 和 Cloud 背后的引擎。
运行时文档：agent 产生 action，action 进 EventStream；后端用 REST 把 action 发给容器里的 action execution server；
执行器跑完回 observation；observation 经后端回到 agent。隔离用 Docker 容器。
SDK 的确认设计分两层：`SecurityAnalyzer` 给每个 action 标 `SecurityRisk`（LOW、MEDIUM、HIGH、UNKNOWN）；
`ConfirmationPolicy` 决定问不问，三种：`AlwaysConfirm`、`NeverConfirm`、`ConfirmRisky(threshold, confirm_unknown)`。
默认分析器是 `LLMSecurityAnalyzer`，由模型自己标。还有 `PatternSecurityAnalyzer`、`EnsembleSecurityAnalyzer`。
等确认时 `execution_status` 变成 `WAITING_FOR_CONFIRMATION`；拒绝用 `reject_pending_actions(reason)`。
文档警告：`conversation.execute_tool()` 绕过分析器和确认策略。
出处：[OpenHands](https://github.com/OpenHands/OpenHands) · [software-agent-sdk](https://github.com/OpenHands/software-agent-sdk) · [runtime](https://docs.openhands.dev/usage/architecture/runtime) · [security](https://docs.openhands.dev/sdk/guides/security)

### 5. Google ADK

Apache-2.0。Python、Java、Go 各一个仓库，三个都是 Apache-2.0。
README 列了 Tool Confirmation：「a tool confirmation flow (HITL) that can guard tool execution with explicit confirmation and custom input」。
工具确认的接口：`FunctionTool(fn, require_confirmation=True)`，也可以传一个函数按参数决定。
工具里调 `tool_context.request_confirmation(hint=..., payload=...)`。第一次调用返回中间状态；
下一轮从 `tool_context.tool_confirmation` 读 `confirmed` 和 `payload`。
没有 UI 时，外部系统回一个 `FunctionResponse`，`name` 是 `adk_request_confirmation`，`id` 用原来的 `function_call_id`。
这个功能标为实验性。
六个回调：`before_agent_callback`、`after_agent_callback`、`before_model_callback`、`after_model_callback`、
`before_tool_callback(tool, args, tool_context)`、`after_tool_callback(tool, args, tool_context, tool_response)`。
`before_tool_callback` 返回 dict 就跳过工具，dict 当结果；返回 None 就照常跑。
`after_tool_callback` 返回 dict 就替换工具结果。
出处：[adk-python](https://github.com/google/adk-python) · [adk-java](https://github.com/google/adk-java) · [adk-go](https://github.com/google/adk-go) · [confirmation](https://adk.dev/tools-custom/confirmation/) · [callbacks](https://adk.dev/callbacks/types-of-callbacks/)

### 6. Pi

MIT。TypeScript。单仓库 `badlogic/pi-mono`，`packages/` 下有 agent、ai、coding-agent、tui、mcp、durable 等十四个包。
README 说 Pi 是「a minimal, extensible agent harness that you can make your own」。
pi.dev 说没有确认弹窗：「Run in a container, or build your own confirmation flow with extensions」。
代码规模：没查到。README 和 pi.dev 都没给行数。
出处：[pi-mono](https://github.com/badlogic/pi-mono) · [pi.dev](https://pi.dev)

### 7. Hermes agent

MIT。README 说「MIT — see LICENSE」。GitHub 统计 Python 99 MB，TypeScript 37 MB。
危险命令要人批。配置在 `~/.hermes/config.yaml` 的 `approvals`：
`mode` 取 `smart`（辅助模型评估）、`manual`（一律问）、`off`（不查）；`timeout` 默认 300 秒，超时算拒绝；
`cron_mode` 默认 `deny`，定时任务碰到危险命令就不做。
问人时四个选项：once、session、always（写进 allowlist）、deny（默认）。
在 docker、modal 等容器后端上，危险命令检查跳过，文档说容器本身就是边界。
出处：[hermes-agent](https://github.com/NousResearch/hermes-agent) · [security](https://hermes-agent.nousresearch.com/docs/user-guide/security/)

### 8. Goose

Apache-2.0。Rust 10.4 MB，TypeScript 3.4 MB（桌面端）。README 说「Built in Rust」。
四种确认方式（文档 `goose-permissions.md`）：Completely Autonomous（不问）、Manual Approval（每个工具都问）、
Smart Approval（低风险放行，其余问）、Chat Only（不用工具）。默认是 Autonomous。
命令：`/mode auto`、`/mode smart_approve`、`/mode approve`、`/mode chat`。
在 Manual 和 Smart 下，每个工具还能单独设三级：Always Allow、Ask Before、Never Allow。
出处：[goose](https://github.com/block/goose) · [goose-permissions.md](https://github.com/block/goose/blob/main/documentation/docs/guides/managing-tools/goose-permissions.md) · [tool-permissions.md](https://github.com/block/goose/blob/main/documentation/docs/guides/managing-tools/tool-permissions.md)

### 9. smolagents

Apache-2.0。Python，不到 1 MB。
CodeAgent 的思路：模型把动作写成 Python 代码片段，工具调用就是函数调用。
README 说这和「用 agent 写代码」不是一回事。
执行要隔离：E2B、Blaxel、Modal 是托管的；Docker 是自托管的。
README 明说 `LocalPythonExecutor` 不是安全边界。
出处：[smolagents](https://github.com/huggingface/smolagents)

### 10. Microsoft Agent Framework

MIT。Python 和 C#/.NET 两套，README 说两边 API 一致。另有单独仓库的 Go SDK。
README 只给了两份迁移指南：「Migration from Semantic Kernel」和「Migration from AutoGen」，没说三者的关系。
AutoGen 的 README 说得更直接：AutoGen 进入维护状态，不再加功能；新用户去 Microsoft Agent Framework，
它叫后者「the enterprise-ready successor to AutoGen」。
Semantic Kernel 那边怎么说：没核。
出处：[agent-framework](https://github.com/microsoft/agent-framework) · [autogen](https://github.com/microsoft/autogen)

### 11. LangGraph 和 Pydantic AI

LangGraph：MIT，Python。README 定位是「Low-level orchestration framework for building stateful agents」。
人在环靠 interrupt：运行中任何点都能看和改状态。
出处：[langgraph](https://github.com/langchain-ai/langgraph)

Pydantic AI：MIT，Python。README 定位是「the Python AI SDK: a typed, extensible agent loop」。
确认内置：工具上写 `requires_approval=True`，或在工具里按参数抛 `ApprovalRequired`。
需要确认时运行结束，输出 `DeferredToolRequests`；外面回 `DeferredToolResults`，每个调用给 `ToolApproved`（可带 `override_args`）或 `ToolDenied`（可带给模型的话）。
文档提醒：确认不等于授权。客户端能提交历史，就能批自己发起的调用，敏感动作要在工具里再查一次。
出处：[pydantic-ai](https://github.com/pydantic/pydantic-ai) · [deferred tools](https://pydantic.dev/docs/ai/tools-toolsets/deferred-tools/)

## 对擎值得看的三处

### 1. OpenHands：风险标注和确认策略分成两层

OpenHands 把「这个动作多危险」和「危险到什么程度要问」拆开。
`SecurityAnalyzer` 只出 `SecurityRisk`。`ConfirmationPolicy` 只看 `SecurityRisk` 决定问不问。
`EnsembleSecurityAnalyzer` 取多个分析器里最高的一档；UNKNOWN 可以配成一律问。
擎的对应：`crates/qcore/src/guard.rs`。守门人现在直接读 `ToolSpec.risk`。
10-07 调研第四节说过「按调用算风险」。可以照 OpenHands 分两层：
一层按能力加参数算档（能力自报、`_meta.qing`、MCP 标准 annotation 三个来源取最高）；另一层只按档决定问不问。
OpenHands 的「取最高」和擎的「只能升档，不能降档」是同一条。

### 2. Pydantic AI：确认是一次运行的输出，回答是下一次运行的输入

Pydantic AI 不在工具循环里阻塞等人。
要确认时运行就结束，`DeferredToolRequests` 带着工具名、参数和调用 id 出来。
人答完，`DeferredToolResults` 加原来的消息历史开一次新运行。
擎的对应：`crates/qcore/src/mind.rs` 和 `bus.rs`。擎现在等实体键是超时就不做。
10-07 调研第四节把「等按键的状态不落盘」记成以后再看。
Pydantic AI 的做法说明可以不落盘：把「待确认」当成一回合的结果，键按下当成下一回合的输入。
这和擎的「一句话一个回合」是一致的。计时持久化时可以一起做。
`ToolDenied` 带一句给模型的话，这条擎也可以借：拒绝不只是不做，要告诉大脑为什么。

### 3. Google ADK：工具自己发起确认，并把要人填的东西带出来

ADK 的 `request_confirmation(hint, payload)` 让工具在执行中途说「我需要这个」。
`hint` 是给人看的话，`payload` 是要人填的结构。回答走同一个 `function_call_id`。
擎的对应：`crates/qtypes` 的 `ToolSpec.preview` 和 `crates/qcore/src/guard.rs`。
擎的预览模板由能力写、守门人念，方向一样。
ADK 多了一步：确认可以带回人填的数据，不只是「可以」或「不行」。
擎的「清单加个面包」记成「个面包」那类错，可以让能力在确认时把解析出的参数带给人改。
账本 `crates/qcore/src/store.rs` 可以多记一列：确认时人改过什么。

## 没核到的

- Pi 的代码规模。README 和 pi.dev 都没给行数。
- Claude Code 本体的语言。仓库里只有 plugins，GitHub 统计的 TypeScript 是 plugins 的。
- Claude Agent SDK（TypeScript）是否自带 Claude Code CLI。README 没说。
- OpenAI Agents SDK（JS）的 human in the loop 怎么实现。只看到 README 列了这一项。
- OpenAI Agents SDK 的 `needs_approval`。10-07 调研写过，这次没重新核。
- Codex 在 Linux 上用不用 Landlock 和 seccomp。官方 sandboxing 页只提 bubblewrap。仓库里有 `linux-sandbox` crate，没进去看。
- Microsoft Agent Framework 的确认机制，和它与 Semantic Kernel 的关系（只看到迁移指南）。
- ADK 的 `after_model_callback` 返回值怎么处理。文档太长，没读完。
- Hermes 的 TypeScript 部分是什么（GitHub 统计 37 MB）。
- OpenHands 主仓库里的 EventStream 内部结构。文档只画了流向。
