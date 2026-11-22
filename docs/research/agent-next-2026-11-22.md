# 系统 agent 下一步：工作区、补齐主循环、记忆（2026-11-22）

> dragon 11-22 要的：把系统 agent 做好，先给 orakimini 和 vibestudy 用。
> 这份是建议，不是决定。第六节是要 dragon 定的事。定了以后写 ADR，再动代码。
> 依据：读了 `crates/qcore/src/mind*`、`model*`、`memory.rs`、`transcript.rs`、`crates/qmcp/src/isolate.rs`；
> 查了 DeepSeek Harness、Codex、十个开源的记忆项目。第三节的事实来自一次子 agent 的调研，我没有逐条复核。

## 一、结论

1. 没有一个外面的 agent 能放进运行时。Claude Agent SDK、Codex、DeepSeek Harness 只能学设计。这和 10-22 的结论一样。
2. ADR 0013 的分法（主循环、操作表、拦截点）不用重写。差距在功能没做完，还有一处结构要改。
3. 要改的结构：回合现在在事件循环里直接跑。长的回合会挡住别的事件，人也不能取消。
4. 系统 agent 要有工作区：一个隔离的进程，agent 在里面跑命令、读写文件。
5. 记忆保留自己的，按已有设计补齐。没有能直接用的开源库。

## 二、三个新词（定了以后写进 CONTEXT.md）

- **系统能力**：运行时自带、不属于哪个 app 的能力。现在有三个：`qing.show`、`qing.remember`、`qing.forget`。
- **工作区**：系统 agent 干活的地方。是状态盘上的一个目录，加一个隔离的进程。产品配置里写了才有。
- **会话**：同一件事的几个回合。存在状态盘上，重启以后能接着说。现在只有内存里的两分钟。

## 三、代码里的问题

按影响排。前三条不改，长任务和工作区做不了。

| # | 问题 | 在哪 | 怎么改 |
|---|---|---|---|
| 1 | 回合在事件循环里直接跑，跑完才收下一个事件。事件排队，排满会丢。人不能取消、不能插话 | `mind.rs` 的 `run` 里 `self.handle(..).await` | 回合放进单独的 tokio 任务。事件循环留着收事件。「全部停下」和新的一句话能打断它 |
| 2 | 对话只留两分钟、六轮，只在内存里 | `mind.rs` 的 `Talk` | 加会话：消息存盘，按会话带上前文。压缩的操作现在是空的，一起做 |
| 3 | 一个回合最多 4 步，走满了不出声 | `config.rs` 的 `max_steps`、`hooks.rs` 的 `before_step` | 步数改成预算，按任务定。到了告诉人，问要不要继续 |
| 4 | 被守门人拦下，回合就结束 | `turn.rs` 的 `Call::Stop` | 把「被拦，因为……」当结果交回模型。模型可以换做法，或者告诉人 |
| 5 | 回答上限 1,024 token，截断了没处理 | `model/anthropic.rs` | 上限进 agent 包的参数。截断时这批调用全部不做 |
| 6 | 调模型失败不重试，只换后端 | `model.rs` 的 `complete_named` | 限流和临时出错等一下再试，有上限 |
| 7 | 中文的判断写在运行时里：「然后」「再」「吗」 | `mind/ops.rs` | 词表挪进 agent 包。做完本地动作要不要再问模型，交给模型定 |
| 8 | 能力一个一个做。结果没有长度上限 | `turn.rs` | 只读的一起做。结果超长就截，说明截了多少 |
| 9 | 系统能力只有三个 | `mind/show.rs`、`memory.rs` | 见第四节 |

第 1 条是读代码得出的，没有实测丢事件。

## 四、工作区

### 做什么

- 产品配置里写 `[workspace]` 才有。不写就和现在一样。
- 两类系统能力：跑一条命令；读、写、改一个文件。
- 命令跑在隔离的进程里。它只看得见工作区的目录和只读的工具盘。默认没有网络。
- 工具盘是一个只读的 squashfs：busybox，以后按产品加。做法和 ADR 0010 的开发盘一样。

### 为什么用进程，不用 wasm

- shell 要起别的程序。wasm 模块不能起进程。
- 主流 agent 最小的一套就是「跑命令」加「改文件」。模型在这两样上练得最多。

### 隔离

运行时已经有一半（`crates/qmcp/src/isolate.rs`）：独立的 Linux 用户、cgroup、网络命名空间。音频进程就这样跑。

| 要加的 | 做什么 | 内核选项 |
|---|---|---|
| Landlock | 只能动工作区的目录 | `CONFIG_SECURITY_LANDLOCK` |
| seccomp | 禁掉用不到的系统调用 | `CONFIG_SECCOMP`、`CONFIG_SECCOMP_FILTER` |
| 挂载命名空间 | 看不见状态盘上别的东西 | `CONFIG_NAMESPACES` 已经开了 |

三块板子的内核配置现在都没有 Landlock 和 seccomp。每块要加，要重编内核。

### 守门人怎么管

| 动作 | 风险档 |
|---|---|
| 读工作区里的文件 | 本地 |
| 写、改工作区里的文件 | 本地 |
| 跑命令，没有网络 | 本地。进程出不了工作区，所以不逐条问 |
| 要网络 | 产品配置里列出地址才通（ADR 0041 的做法） |
| 把工作区里的东西交出去（装成 app、发给别人） | 不可逆，按确认键 |

要点：不靠看命令的字来判断危不危险。靠隔离保证它出不去。出去的那一步过守门人。

### 和 ADR 0010 的关系

0010 的两条不变：设备对外只承诺 wasm app；人用的 shell 只在开发者模式，只走串口。
新加一条：系统 agent 能在工作区里跑进程。要写一份新的 ADR。

### 风险

- 工作区通了网，网页里的话可能让 agent 跑命令。所以默认没有网络。
- 工具盘里的程序有漏洞，能不能逃出去取决于内核。seccomp 的名单要小。
- vibestudy 现在不开工作区：它现在不产出文件，定位是让孩子自己想。

## 五、记忆

调研看了十个项目：mem0、Letta、Graphiti、cognee、LangMem、memU、Anthropic 的 memory tool、Claude Code 的自动记忆、mempal、memvid。

- 六个主流项目都是 Python 或 TypeScript，都要向量库或图库。放不进运行时。
- Rust 的两个（mempal、memvid）几个月没有推送，也不是为嵌进别的程序做的。
- 重的是「自动抽取、图、向量」那一类。QingOS 的记忆约 200 行，不属于这一类。
- 各家的评测是英文长对话。QingOS 是几千条中文短句，问题不一样。
- mem0 在 2026 年 4 月从「改和删」退回「只加」。自动改写记忆这条路，它自己走了回头路。
- 各家都让模型直接写记忆。QingOS 的写入过守门人，来源存在模型写不到的字段里。换库会丢掉这一层。

建议保留自己的，补三样：

1. 检索：三个字以上用 SQLite FTS5 的 trigram，两个字的留着现在的比法。trigram 对两个汉字查不到，调研里实测过。
2. 加「被取代」的标记：偏好变了，旧的一条标掉，不留两条互相矛盾的。
3. 后台整理只提议：写入还是走 `qing.remember`，人看得见。

另一条路，现在不定：Letta、Claude Code、Anthropic 的 memory tool 都把记忆做成文件，让模型自己读、自己改。
有了工作区和读写文件的系统能力，QingOS 也可以这样做，代码更少。工作区做完以后再比一次。

## 五之二、从 clawhive 借什么（dragon 11-22 定：不依赖它，借代码）

clawhive 是 dragon 的另一个项目（longzhi/clawhive，Rust，MIT，2026-05 以后没有提交）。
两个子 agent 对着 QingOS 的代码读了它的主循环、会话、文件、命令、抓网页。没有跑它的代码。

结论：能原样搬的很少。它的逻辑绑在自己的消息类型、渠道和策略上。借的是说明书的形状、几个小算法和它踩过的坑。

| 部分 | 借什么 | 不借什么，为什么 |
|---|---|---|
| 取消 | 检查点放在哪 | 它只在四个点查，等模型时不查。QingOS 用 `tokio::select!`，被取消的调用补一条「已取消」的结果 |
| 步数 | 剩两成时提醒模型；走满后不带能力再问一次 | 走满后把最后一个结果的原文给人 |
| 压缩 | token 的估算（约 25 行，直接搬）；失败就退回原消息 | 它的切点会拆开调用和结果。QingOS 按轮切，用后端报的 `usage.input` 触发 |
| 结果太长 | 留头和尾，写明截了多少 | 它按字节截，新的结果不截 |
| 回答截断 | 续写最多两次 | 它只认 `length`，Anthropic 回的是 `max_tokens`，所以从不触发 |
| 重试 | 次数和间隔 | 它在报错的文字里找「429」来分类，不读 Retry-After |
| 会话 | 不借 | 它只存人的话和最后的回答。QingOS 的全文记录已经有调用和结果，加会话号和读回就行 |
| 读文件 | 分页和行号 | 路径检查 |
| 改文件 | 要改的那段必须恰好出现一次 | — |
| 跑命令 | 说明书；环境变量先清空 | 超时不杀进程；输出全读进内存再截；看命令的字来拦 |
| 抓网页 | 流程；50 行的去标签函数 | 防内网地址只比主机名的字，不解析 DNS |
| 搜索 | 后端的接口，先接一家 | 三家轮换和熔断 |
| 技能 | 一个技能一个目录；系统提示只放名字和一句话；模型要了才给全文 | 技能里的权限声明 |

不借的整块：记忆和整理（约 1.8 万行）、审批和访问门、corral 的隔离、子 agent、为聊天渠道和定时任务写的特例。

读的时候发现 QingOS 自己的两处，要先改：

- **截断时用空参数执行。** `model/anthropic.rs` 里，没拼完的参数解析失败就变成 `{}`，照样交给守门人。流里的停止原因也没读。我核对过代码。
- **文件能力不能由运行时按路径直接读写。** 命令可以在工作区里放一个指向外面的符号链接，再让运行时写出去。
  两个做法：文件操作也放在隔离的进程里；或者运行时用 `openat2` 加 `RESOLVE_BENEATH` 打开。写 ADR 时定一个。

## 六、要 dragon 定的

| 事 | 我的建议 |
|---|---|
| 工作区用隔离的进程 | 是 |
| 工作区里跑命令算本地档，不逐条问 | 是。出去的那一步才问 |
| 先在哪个产品上开 | orakimini |
| 记忆不换库 | 是 |
| 做的顺序 | ① 回合挪出事件循环 ② 会话、预算、压缩、第 4 到 8 条 ③ 工作区 ④ 记忆的三样 |

放到后面的（dragon 11-22 定）：评测、agent 包单独下发、在设备上开发 app。

## 七、还没核的

- DeepSeek Harness 只看了搜索的摘要，没读源码。
- Codex 有没有能嵌进别的程序的稳定库：没找到，没读它的仓库确认。
- 第三节第 1 条的丢事件没有实测。
- Landlock 和 seccomp 在 SpacemiT K1 的内核上能不能用：没试。这个 worktree 落后 main，里面没有板子 `musepipro`。
- 记忆调研里的星数、推送日期、评测分数，来自子 agent，我没有逐条复核。

## 出处

- [deepseek-ai/deepseek-harness](https://github.com/deepseek-ai/deepseek-harness)
- [Codex App Server](https://developers.openai.com/codex/app-server)
- [mem0](https://github.com/mem0ai/mem0) · [Letta](https://github.com/letta-ai/letta) · [Graphiti](https://github.com/getzep/graphiti) · [cognee](https://github.com/topoteretes/cognee) · [LangMem](https://github.com/langchain-ai/langmem) · [memU](https://github.com/NevaMind-AI/memU)
- [Anthropic memory tool](https://platform.claude.com/docs/en/agents-and-tools/tool-use/memory-tool) · [Claude Code 的记忆](https://code.claude.com/docs/en/memory)
- [mempal](https://github.com/ZhangHanDong/mempal) · [memvid](https://github.com/memvid/memvid)
- [SQLite FTS5](https://www.sqlite.org/fts5.html) · [Letta 的评测](https://www.letta.com/blog/benchmarking-ai-agent-memory) · [Zep 的评测](https://www.getzep.com/blog/lies-damn-lies-statistics-is-mem0-really-sota-in-agent-memory/)
