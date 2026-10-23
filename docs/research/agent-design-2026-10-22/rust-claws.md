# Rust agent 运行时代码调研：Codex、Goose 为主，IronClaw、ZeroClaw 为辅

日期：2026-10-22。方法：浅克隆，只用 grep / wc / sed 读，不编译不运行。
行数用 `find … -name '*.rs' | xargs cat | wc -l` 算。"非测试"行数去掉了 `tests/` 目录和 `*tests*.rs` 文件，**仍含文件里的 `#[cfg(test)]` 模块**，所以偏大。

| 仓库 | 提交 | 星 | 许可 |
|---|---|---|---|
| openai/codex | 342ed69（2026-10-22） | 130,347 | Apache-2.0 |
| aaif-goose/goose（原 block/goose） | 5be3f8d（2026-10-22） | 55,521 | Apache-2.0 |
| zeroclaw-labs/zeroclaw | 1fded6b（2026-10-22） | 33,020 | MIT / Apache-2.0 |
| nearai/ironclaw | b0b999d（2026-09-10） | 12,665 | MIT / Apache-2.0 |

星数和许可来自 `gh api repos/<r>`。下文路径都相对于各仓库根目录。

---

## 0. 结论先说

- 四个都不小。Codex 的 Rust 有 213 万行，Goose 有 30 万行，ZeroClaw 有 139 万行，IronClaw 有 150 万行。没有一个是"Pi 那样小"的。
- **最接近 Qing 要的形状的是 Goose 的 `crates/goose-agent`**：2,609 行，一个"操作流水线状态机"。每一步是一个 `Operation`，最后一步是 `Inference`。操作只产出"效果"，由宿主落盘。这个形状可以直接搬进 Qing 的大脑。
- **Codex 值得借的是协议和几处小算法**：Op / Event 两条通道；工具并行用一把读写锁；压缩后的历史 = 初始上下文 + 最近 20k token 的用户话 + 摘要；AGENTS.md 32 KiB 上限；技能清单 8,000 字预算，正文按需读。
- ZeroClaw 值得借：SQLite FTS5 + 余弦的混合检索（约 300 行能写完）、7 天半衰期、HMAC 工具回执（364 行）。
- IronClaw 值得借：WIT 工具世界的宿主函数清单、"凭据在宿主边界注入、wasm 只能问有没有"、边界上的泄漏扫描。
- 其余（频道、网关、SOP 引擎、TUI、沙箱）对 4 GB 设备是累赘。

---

## 1. OpenAI Codex（codex-rs）

### 1.1 规模和结构

- `codex-rs/` 下 120 个 crate。Rust 总行数 2,128,185；非测试 1,090,338。`Cargo.lock` 有 1,474 个包。
- 最大的 crate：`tui` 287,181，`core` 130,931，`app-server` 54,316，`exec-server` 37,518，`ext` 37,199，`protocol` 29,219（都是非测试行数）。
- **agent 核心是 `core`**，加上 `protocol`（Op / Event 类型）、`tools`（工具契约）、`ext/extension-api`（扩展点）、`prompts`、`skills`、`hooks`、`memories`。
- 二进制大小：仓库里没有找到官方数字，未核到。

### 1.2 Op / Event 两条通道

- 前端提交 `Submission`，后端发回 `Event`。入口在 `core/src/codex_thread.rs:258` `pub async fn submit(&self, op: Op)` 和 `:775` `pub async fn next_event(&self)`。
- 通道在 `core/src/session/mod.rs:652-653`：提交通道 `async_channel::bounded(512)`（常量在 `:557`），事件通道 `unbounded()`。
- `protocol/src/protocol.rs:655` `pub enum Op`（`#[non_exhaustive]`），变体有：`Interrupt`、`InterruptIfNoPendingInput`、`TurnInput`、`RecoverTurn`、`ExecApproval`、`PatchApproval`、`ResolveElicitation`、`UserInputAnswer`、`RequestPermissionsResponse`、`DynamicToolResponse`、`Compact`、`SetThreadMemoryMode`、`Review`、`Shutdown`、`RunUserShellCommand`、一组 `Realtime*` 等。
- `protocol/src/protocol.rs:1469` `pub enum EventMsg` 有 83 个带载荷的变体。
- 后端主循环 `core/src/session/handlers.rs:443` `submission_loop`：`tokio::select! { biased; 关机令牌; rx_sub.recv(); 邮箱更新 }`。

对 Qing 的意义：这和 Qing 的总线一致。批准也是一个 Op（`ExecApproval`），不是回调。守门人可以照这个做：批准作为输入事件回来。

### 1.3 一个回合怎么跑

- `core/src/session/turn.rs`（3,454 行）`:173` `run_turn`。`:460` 是 `loop {}`：采样一次；模型要接着做（`needs_follow_up`）或者有排队的输入就再来一轮；否则结束。
- **没有最大轮数上限**：没找到 max turns 常量。停下靠模型不再调工具、靠 `Op::Interrupt`。
- 每轮前后会检查 token，需要时自动压缩（`turn.rs:664-699`、`:1513` `run_auto_compact`）。
- 重试：`model-provider-info/src/lib.rs:69-70`，流重试默认 5 次，请求重试默认 4 次。
- 供应商回退：只看到压缩时换模型（`core/src/compact_model_fallback.rs`）。对话主路径的多供应商回退未核到。

### 1.4 工具分发

- 契约 `tools/src/tool_executor.rs`（130 行）：

```rust
pub trait ToolExecutor<Invocation>: Send + Sync {
    fn tool_name(&self) -> ToolName;
    fn spec(&self) -> ToolSpec;
    fn exposure(&self) -> ToolExposure { ToolExposure::Direct }
    fn supports_parallel_tool_calls(&self) -> bool { false }
    fn handle<'a>(&'a self, invocation: Invocation) -> ToolExecutorFuture<'a>;
}
```

- 路径：`core/src/tools/router.rs`（449 行）→ `registry.rs`（970 行）→ handler。
- **并行规则**：`core/src/tools/parallel.rs:51,141,213-216`，一把 `RwLock<()>`。支持并行的工具拿读锁，其他拿写锁。所以只读工具一起跑，有副作用的独占。这个规则只要十几行。
- **ToolOrchestrator**：`core/src/tools/orchestrator.rs`（645 行），开头注释是"Coordinates tool approval, sandbox selection, and retries after sandbox denial"。三步：`:140` 先批准，`:228` 在选定的沙箱里试，`:578` 被沙箱拒了就升级权限再问一次再试。
- 运行时契约 `core/src/tools/sandboxing.rs:378` `trait ToolRuntime<Req, Out>: Approvable<Req> + Sandboxable`。

### 1.5 上下文压缩

- 提示词在 `prompts/templates/compact/prompt.md`，开头一句是"CONTEXT CHECKPOINT COMPACTION"，要求写交接摘要：进度、决定、约束、下一步。
- 接回提示 `prompts/templates/compact/summary_prefix.md`：告诉新模型"另一个模型做了一半，这是它的摘要"。
- 新历史怎么拼：`core/src/compact.rs:697` `build_compacted_history`。初始上下文 + 从新往旧挑用户原话（上限 `COMPACT_USER_MESSAGE_MAX_TOKENS = 20_000`，`:63`）+ 摘要。
- 另有远端压缩（`compact_remote_v2*.rs`），走 OpenAI 服务端，Qing 用不上。

### 1.6 记忆（两段式，离线整理）

全文在 `memories/README.md`：

- 第一段：会话结束、空闲够久之后，在后台让模型从每个会话的记录里抽 `raw_memory`、`rollout_summary`。结果存进状态库（SQLite）。有租约、并发上限、失败退避。
- 第二段：全局锁。按 `usage_count` 和最近使用时间选前 N 条。写成文件：`~/.codex/memories/raw_memories.md`、`rollout_summaries/`。这个目录是一个 git 仓库。算出 diff，起一个**无网络、无批准、只能写本地**的整理子 agent，让它更新 `MEMORY.md`、`memory_summary.md`、`skills/`。
- 超过 `max_unused_days` 没被用过的记忆不再选。
- 读的一侧：`ext/memories/src/lib.rs:15-16`，`memory_summary` 最多 2,500 token 放进开发者指令；读记忆的工具一次最多 20,000 token。
- 模型引用记忆时要写 `<memory_citation>`，用来统计用了哪条（`memories/read/src/citations.rs`）。
- 提示模板：`memories/write/templates/memories/stage_one_system.md`（569 行）、`consolidation.md`（880 行），另有 v2 短版（53 / 52 行）。

### 1.7 扩展机制

- **编译期扩展**：`ext/extension-api`（3,455 行）。宿主把"贡献者"注册进 `ExtensionRegistryBuilder`（`ext/extension-api/src/registry.rs`）。trait 在 `contributors.rs`：`ContextContributor`（`:122`，给线程级和回合级提示片段）、`ToolContributor`（`:382`，给工具）、`TurnLifecycleContributor`、`TurnInputContributor`、`ApprovalReviewContributor`、`ToolLifecycleContributor` 等十几个。记忆、技能、网页搜索都是这样接进来的（`ext/memories`、`ext/skills`、`ext/web-search`）。
- **AGENTS.md**：`core/src/agents_md.rs`（562 行）。文件名 `AGENTS.md`，本地覆盖 `AGENTS.override.md`，多份之间用 `--- project-doc ---` 分开。总上限 32 KiB（`config/src/config_toml.rs:75`）。
- **技能**：`skills/`（2,840 行）。`SKILL.md` 的前言给 name、description 等（`skills/src/model.rs:8`）。提示里只放清单，预算 8,000 字（`ext/skills/src/render.rs:20`），正文让模型按需读。超预算时提示里写"有技能但没列出"（`ext/skills/src/world_state.rs:26`）。
- **钩子**：`hooks/`（16,734 行）。事件有 `session_start`、`user_prompt_submit`、`pre_tool_use`、`post_tool_use`、`permission_request`、`stop`、`compact`、`session_end` 等（`hooks/src/events/`）。钩子是外部命令，JSON 写进 stdin，有超时（`hooks/src/engine/command_runner.rs:220-278`）。也能是 MCP 调用（`mcp_runner.rs`）。
- 外来工具走 MCP（`rmcp-client`、`codex-mcp`）。

### 1.8 提示词怎么存

- 每个模型一份 Markdown，编进二进制：`core/gpt_5_codex_prompt.md`、`core/gpt-5.2-codex_prompt.md` 等。
- 其他场景的提示放 `prompts/templates/`（compact、guardian、permissions、review、realtime）。

### 1.9 怎么频繁发版

- 2026-10-07 到 10-15 发了 0.161.0、0.162.0、0.162.1、0.163.0（`gh api repos/openai/codex/releases`）。约一周一个小版本。
- 新功能先藏在开关后面：`features/` crate，比如 `turn.rs:187` 的 `Feature::TokenBudget`。
- 启动时后台查新版本，下次启动提示（`tui/src/updates.rs:28-53`）。不自己替换二进制，交给 npm / brew。

---

## 2. Goose（aaif-goose/goose）

### 2.1 规模和结构

- 15 个 crate。Rust 总行数 302,563；非测试 268,229。`Cargo.lock` 1,150 个包。
- `crates/goose` 161,488（主体），`goose-provider-types` 31,426，`goose-cli` 27,930，`goose-providers` 16,847，`goose-local-inference` 10,253，`goose-mcp` 6,120，**`goose-agent` 2,609**，`goose-context-management` 1,156。
- **agent 核心**：`goose-agent`（状态机协议）+ `crates/goose/src/agents/state_machine/`（26 个操作，非测试 6,317 行）+ `state_machine_builder.rs`。
- `goose-agent/Cargo.toml` 的依赖只有 anyhow、tokio（只开 sync/rt/time）、async-trait、rmcp、uuid、serde、futures、tracing、regex，还有两个自家类型 crate。它还能编成 wasm32（有 `cfg(target_arch = "wasm32")` 段）。

### 2.2 回合 = 操作流水线（最值得看的部分）

`crates/goose-agent/src/operation.rs:91`：

```rust
pub trait Operation<S, E = ConversationEffect> {
    fn name(&self) -> &'static str;
    async fn inference_tools(&self, _session: &S) -> Result<Vec<Tool>>;   // 给模型加工具
    async fn prompt_parts(&self, ...) -> Result<Vec<(String, String)>>;   // 给系统提示加段
    async fn moim_parts(&self, ...) -> Result<Vec<String>>;               // 给本回合上下文加行
    async fn run(&self, session: &S, conversation: &Conversation, emit: &Emitter)
        -> Result<OperationResult<E>>;                                    // 默认 NotApplicable
}
pub trait Inference<S, E>: Operation<S, E> {
    fn applies(&self, conversation: &Conversation) -> bool;
    async fn infer(&self, session, conversation, input: InferenceInput, emit) -> Result<OperationResult<E>>;
}
pub enum RunStatus { Continuing, Yielded, Cancelled }
pub enum ConversationEffect { AppendMessage(Message), ReplaceConversation(Conversation),
    PatchToolRequestMeta{..}, SetMessageOperationNote{..}, SetMessageVisibility{..} }
```

`crates/goose-agent/src/machine.rs:125-230` 的算法：

1. 每次 `step` 从头按顺序问每个操作。第一个说"我适用"的操作跑，返回效果，这一步就结束。
2. 走到最后的 `Inference` 时，先把所有操作的工具、提示段、回合上下文收齐，再调模型。
3. `run` = 循环：从存储**重新读会话** → `step` → 宿主 `apply_effects` 落盘 → 状态是 `Continuing` 就再来。
4. 每一步都和取消令牌 `select!`，被打断时记下停在第几步，`finalize` 收尾。

操作的顺序在 `crates/goose/src/agents/state_machine_builder.rs:72-143`：斜杠命令 → 工具批准 → 技能 → 配方 → 工具执行 → 剩余工具调用 → 子 agent（默认并发 5）→ 插话（steer）→ `!` shell → 压缩 → 工具对压缩 → 自检 → 项目 → 重试 → 空回复 → 停止钩子 → 出错退出 → 最大轮数 → **Inference**。

这样做的好处：

- 一个回合是可重入的。进程死了，从落盘的对话接着走。
- 加功能 = 加一个 `Operation`，大脑不改。`extra_operations` 就是给外面插的口。
- 每个操作都小：`ops_maxturns.rs` 68 行，`ops_exit_on_error.rs` 38 行，`ops_tool_approval.rs` 289 行，`ops_compaction.rs` 334 行。

### 2.3 工具、并行、轮数、重试

- 工具都来自 MCP 扩展。并行执行：`ops_toolcalling.rs:1044` `futures::stream::select_all(tool_streams)`。
- 最大轮数：默认 1000（`crates/goose/src/config/base.rs:1339-1340`，`GOOSE_MAX_TURNS`）。到了就说"已到上限，要继续吗"（`ops_maxturns.rs:14`）。
- 供应商重试：`goose-provider-types/src/retry.rs:14-17`，3 次，1 秒起，乘 2，最多 30 秒。
- 供应商 trait：`goose-provider-types/src/base.rs:532` `pub trait Provider`，主要方法 `stream`、`complete`、`get_context_limit`、`retry_config`、`manages_own_context` 等。多供应商自动回退未核到。

### 2.4 压缩和"本回合上下文"

- 到上下文的 80% 就压缩（`goose-context-management/src/lib.rs:32` `DEFAULT_COMPACTION_THRESHOLD = 0.8`）。
- 压缩提示 `goose-context-management/src/prompts/compaction.md`：先写 `<analysis>`（丢掉），再输出一个 JSON：user_intent、files、errors_and_fixes、user_messages 等。比 Codex 的自由文本更结构化。
- 另有"工具对压缩"：把旧的工具调用和结果对单独摘要（`ops_tool_pair_compaction.rs`）。
- **MOIM**（`crates/goose/src/agents/moim.rs`）：时间、工作目录、剩余轮数、扩展给的上下文，不放系统提示，每回合附一个 `<turn-context>` 块。系统提示里只说明"只有最近的那块是当前的"，"轮数少了就直接一点"。上下文小于 32k 时不加（`MIN_CONTEXT_FOR_MOIM`）。

### 2.5 记忆

- 很简单。`crates/goose-mcp/src/memory/mod.rs`（851 行）是一个 MCP 服务：按"类别"存文本，分全局和本项目；启动时把全局记忆拼进指令（`:145-170`）。没有向量、没有衰减。
- 会话存在 SQLite（`crates/goose/src/session/session_manager.rs`，`CURRENT_SCHEMA_VERSION = 17`，`:32`）。另有 `chatrecall` 搜历史会话（`platform_extensions/chatrecall.rs`）。

### 2.6 扩展、配方、提示词

- 扩展种类：`crates/goose/src/agents/extension.rs:159-210`，`stdio`、`builtin`、`platform`、`streamable_http`。全部按 MCP 说话。还会对外来扩展做恶意软件检查（`extension_malware_check.rs`，1,110 行）。
- **配方（recipe）**：`crates/goose/src/recipe/mod.rs:46-83`，YAML 字段：version、title、description、instructions、prompt、extensions、settings、parameters、response（JSON schema）、sub_recipes。就是"预先装好的会话"。
- 项目提示：`.goosehints` 和 `AGENTS.md`（`crates/goose/src/hints/load_hints.rs:10-11`）。
- 提示词：`crates/goose/src/prompts/*.md`，minijinja 模板，`include_dir!` 编进二进制（`prompt_template.rs:3`）。**用户可以在 `~/.config/goose/prompts/` 放同名文件覆盖**（`prompt_template.rs:66-67,114`）。
- 有一个给小本地模型的提示 `tiny_model_system.md`：不用工具调用协议，让模型在行首写 `$ 命令`。

### 2.7 发版

- 15 个月 93 个正式版，最新 v1.55.0（2026-10-16）。
- `goose update [--canary]` 自己下载替换（`crates/goose-cli/src/commands/update.rs:308`）。会话库按 schema 版本迁移。

---

## 3. ZeroClaw（次要）

- 规模：总 1,391,136 行。`zeroclaw-runtime` 406,929，`zeroclaw-channels` 227,687，`zeroclaw-providers` 108,231，`zeroclaw-tools` 102,126，`zeroclaw-config` 101,576。agent 循环目录 `crates/zeroclaw-runtime/src/agent/` 就有 104,985 行（`loop_.rs` 24,408，`agent.rs` 21,074）。
- 二进制：v0.8.5 是 33 MiB（macOS arm64）到 59 MiB（x86_64 Linux），wasm 插件宿主另加约 4.7 MiB（`docs/book/src/philosophy/minimal.md`）。
- 默认最多 10 轮工具（`crates/zeroclaw-runtime/src/agent/turn/mod.rs:219`）。并行规则是名单式的（`tool_execution.rs:507`）。

**记忆**（`crates/zeroclaw-memory/src/`）：

- 表结构 `sqlite.rs:235-268`：`memories(id, key UNIQUE, content, category DEFAULT 'core', embedding BLOB, created_at, updated_at)`；`memories_fts USING fts5(key, content)`，三个触发器同步；`embedding_cache` 带 LRU。
- 向量检索是全表扫 BLOB 算余弦（`sqlite.rs:909`）。
- 融合：`vector.rs:73` `hybrid_merge`，不是 RRF，是加权：BM25 先除以最大值归一，默认向量 0.7、关键词 0.3（`sqlite.rs:67-68`）；只有一种分数的候选只按它自己的权重算。
- 类别：`Core / Daily / Conversation / Custom`（`zeroclaw-api/src/memory_traits.rs:173`）。
- 衰减：非 Core 的记忆半衰期 7 天（`decay.rs`，`DEFAULT_HALF_LIFE_DAYS = 7.0`）。另有 consolidation、dedup、conflict、importance 等模块。

**其他**：

- `Peripheral` trait（`zeroclaw-api/src/peripherals_traits.rs:8`）只有 6 个方法：`name`、`board_type`、`connect`、`disconnect`、`health_check`、`tools() -> Vec<Box<dyn Tool>>`。外设就是一组工具。串口协议是一行一个 JSON（`zeroclaw-hardware/src/protocol.rs`）。
- `firmware/uno-q-bridge/` 是给 UNO Q 的：MCU 侧 `Bridge.provide("digitalWrite")`，Linux 侧是 **Python** + Arduino App Lab 的 `arduino.app_utils`，开 9999 端口。依赖出厂 Debian，Qing 用不了。
- **工具回执**（`agent/tool_receipts.rs`，364 行）：每会话随机 32 字节密钥，`HMAC(tool | args 散列 | result 散列 | 时间)`，格式 `zc-receipt-{ts}-{hash}`，附在工具结果后；模型复述回执，没回执说明它在编。默认关（`zeroclaw-config/src/schema.rs:6780`）。
- **SOP**：目录里 `SOP.toml` + `SOP.md`（编号步骤）。触发有 manual、cron、mqtt、webhook、amqp、filesystem、calendar、peripheral、channel；**peripheral 和 calendar 只定义了，没接事件源**（`docs/book/src/sop/how-it-works.md:7`）。审批靠 `sop_approve` 工具；`sop.persist_runs = true` 才存进 `<data_dir>/sop/runs.db`，重启后恢复（同文件 `:9`）。代码 48,506 行，`engine.rs` 一个文件 697 KB。
- 身份文件：`AGENTS.md、SOUL.md、TOOLS.md、IDENTITY.md、USER.md`，总上限 20,000 字（`agent/system_prompt.rs:15-23`）。
- 升级：配置 `CURRENT_SCHEMA_VERSION = 3` 带迁移（`zeroclaw-config/src/migration.rs:9`）；`zeroclaw update` 自更新带回滚（`src/commands/update.rs`，2,738 行）。

## 4. IronClaw（次要）

- 规模：67 个 crate（工作区成员），总 1,504,360 行，`Cargo.lock` 952 个包。"Reborn" 是整个运行时重写，v1 的 `src/` 单体已经删掉（`docs/internal/reborn/README.md`，`AGENTS.md:7`）。分十族：contracts、kernel、loop、domains、extensions、lanes、substrates、events、product、app。
- **WASM 工具**：wasmtime 47 + 组件模型（`Cargo.toml:27`）。WIT 在 `crates/lanes/ironclaw_wasm/wit/tool.wit`（202 行）。`world sandboxed-tool { import host; export tool; }`。宿主给：`log`、`now-millis`、`workspace-read`、`http-request`、`tool-invoke`（按别名调别的工具）、`secret-exists`。限额：内存 10 MiB、fuel 5 亿、超时 60 秒、epoch 每 500 ms 一跳（`wasm_sandbox_core.rs:15-33`）。
- **凭据注入**：wasm 只能问密钥"在不在"，读不到值；宿主发 HTTP 时注入，注入的凭据只能去它的目标主机（`tool.wit:120-125`，`crates/substrates/ironclaw_network/src/egress.rs:135,187`）。
- **泄漏检测**：`crates/substrates/ironclaw_safety/src/leak_detector.rs`（95 KB），Aho-Corasick + 正则，在沙箱边界扫进出的数据。
- **端点白名单**：`http-request` 不在名单里就失败，还有限速和大小限制（`tool.wit:80-93`）。
- **记忆**：默认提供者 `crates/extensions/packages/memory-native`（12,001 行），文件系统存，分块建索引，libSQL。检索 RRF，`rrf_k = 60`，全文、向量各 0.5，先各取 50 再融合取 20（`src/search.rs:55-63`）。
- **动态造工具**：README 第 102 行说"描述需求就造一个 WASM 工具"。Reborn 的 crates 里没搜到对应代码，**未核到**。
- 例程 / 心跳：`crates/domains/ironclaw_triggers`（21,661 行），README 第 95-96 行。细节未读。

## 5. PicoClaw（一眼）

Go，非测试约 134,248 行，README 说内存小于 10 MB、新版本 10–20 MB（`README.md:31,55`）。它小是因为 Go 单进程、没有 wasm 宿主和沙箱。没有 Qing 能直接用的东西。

---

## 6. 对 Qing 的判断

前提：Qing 的大脑 `crates/qcore/src/mind.rs` 现在 969 行。守门人、账本、wasm app、模型服务都在别处。所以要借的只是"大脑怎么组织一个回合"，不要借整套运行时。

### 值得借（按价值排）

1. **Goose 的操作流水线**（`goose-agent/src/operation.rs`、`machine.rs`，合起来约 600 行有效代码）。建议照形状重写，不直接依赖：它要 `goose-provider-types`（3.1 万行）和 rmcp。Qing 的 mind.rs 可以拆成：问人确认、最大轮数、压缩、事件回合限制……每个是一个操作；最后是推理。好处：升级时加减操作，不动大脑；回合可从账本重入，正好配 Qing 的断电要求。
2. **Codex 的读写锁并行规则**（`core/src/tools/parallel.rs:213-216`）。Qing 的能力已经有"只读 / 有副作用"的档位，直接映射：只读拿读锁，其他拿写锁。
3. **压缩的拼法**：Codex 的"初始上下文 + 最近用户原话（有上限）+ 摘要"，加 Goose 的结构化 JSON 摘要提示。Qing 的追问窗口以后变长时用得上。
4. **MOIM 回合上下文块**（Goose `moim.rs`）。Qing 现在把当前时间放系统提示。挪到每回合一个块里，系统提示就不变，提示缓存能命中；还能放"剩几轮""屏上是哪一页"。
5. **技能 / AGENTS.md 的预算做法**（Codex）：清单有字数上限，正文按需读；超了就说"有但没列"。
6. **ZeroClaw 的混合检索**：一张表 + FTS5 + BLOB 余弦全表扫 + 加权融合 + 7 天半衰期。Qing 的记忆条数少，全表扫够用，约 300 行。没有嵌入模型时只用 FTS5 也行。
7. **工具回执**（ZeroClaw，364 行）：和 Qing 的账本是一个思路。可以把账本条目的编号当回执给模型，回复里说"做了"却没有编号的，守门人能查出来。
8. **IronClaw 的凭据边界**：app 只能问 key 在不在，宿主发请求时注入，只发往声明的主机。Qing 现在是"只给声明过的设置项"，下一步可以做到 app 根本拿不到值。

### 不借 / 是累赘

- 频道（ZeroClaw 22.8 万行）、网关、网页控制台、TUI（Codex 28.7 万行）：Qing 有自己的屏和控制台。
- Codex 的进程沙箱（bwrap、landlock、Windows 沙箱）：Qing 的 app 是 wasm，没有进程。
- ZeroClaw SOP 引擎（4.85 万行）：太大；而且外设触发没接上。要"标准流程"的话，Goose 的 recipe（一个 YAML）就够。
- Codex 的两段式记忆：要后台跑一个整理子 agent，还要 git。设备上太重。可以放到云上或开发机上跑，设备只读 `memory_summary`。
- IronClaw 的组件模型：Qing 用的是 core wasm + `host` 函数 + AOT `.cwasm`。换组件模型要重写 qapp，收益只是 WIT 文档化。先只学它的宿主函数清单。

### 换个角度

- dragon 要"像 Pi 一样小、常升级"。四个项目都说明：**小不是靠少写功能，是靠核心不变、功能都在外面**。Goose 用操作列表做到了，Codex 用 extension-api 的贡献者做到了。Qing 的对应物是"大脑的操作列表 + wasm app"。
- 常升级的另一半是提示词。Goose 允许用户目录覆盖模板，Codex 每个模型一份提示文件。Qing 可以把系统提示也做成数据盘上的文件，升级提示不用发镜像。这一条要不要做，需要 dragon 定：它会让"同一版本的行为"不再唯一。
