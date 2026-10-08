# OpenAI Intelligent UI 调研（2026-10-08）

> 调研日期：2026-10-08。只用一手来源：OpenAI 官方博客、帮助中心、开发者文档、MCP 规格、Google 和 CopilotKit 的官方文档。
> 每条结论后面带出处。没有一手来源的地方，直接写"没找到"。
> 对照的是本仓库的 docs/FACE.md、docs/ARCHITECTURE.md「三张脸」「人和 agent 都是 app 的调用方」、CONTEXT.md。
> 术语按 CONTEXT.md。说别的项目时，"工具"指它们的 tool 定义；说擎时用"能力"。
> 二手报道（TechCrunch、gHacks 等）只用来定位，不作为结论的出处。

## 一句话结论

Intelligent UI 是 ChatGPT 里的一个功能。模型自己决定每个回答的版式。模型从一套封闭的组件库里挑组件。
组件格式没有公开。开发者不能用它。它不支持 Voice。
擎能借一个思路：让大脑也能发卡。卡仍然只用擎定的那套词汇。
擎不能借的是"模型现场造一个工具"。那是"画"，FACE.md 不允许。
代码改动很小。落点是 mind.rs 和 FACE.md 的一条规矩。现在不急着做。

---

## 零、名字对不对得上

对得上。OpenAI 在 2026-10-07 发了博客《GPT‑6 and Intelligent UI for everyone》。
官方名字就是 "Intelligent UI"。帮助中心有同名文章《Intelligent UI in ChatGPT》。
出处：https://openai.com/index/gpt-6-for-everyone/ · https://help.openai.com/en/articles/20001598-intelligent-ui-in-chatgpt

它是 OpenAI "28 天改进"系列的第三天。DevDay 2026（2026-09-29）没有提这个名字。
出处：https://community.openai.com/t/gpt-6-and-intelligent-ui-for-everyone-day-3-of-28-days-of-quality-of-life-improvements-and-or-a-full-reset/1403525 · https://openai.com/index/devday-2026-recap/

本稿查过的一手来源：

| 来源 | 内容 | 结果 |
|---|---|---|
| openai.com 博客 | 发布说明、工作原理一节 | 找到 |
| help.openai.com | 开关、范围、状态保存 | 找到 |
| developers.openai.com/plugins | 开发者文档 | 找到，但没有 "Intelligent UI" 这个词 |
| 系统卡（deploymentsafety.openai.com/gpt-6-october） | 安全评估 | 找到，没有提 Intelligent UI |
| 组件协议、规格、SDK 仓库 | 格式 | 没找到。OpenAI 没有公开 |
| 发布视频文字稿 | — | 没找到 |

---

## 一、它是什么

### 1. 谁生成

模型生成。不是 app。
OpenAI 说："We've trained GPT‑6 to compose responses using text, visuals and interactive elements, choosing how they fit together based on your question."
模型在训练里学会了用组件库，学会了什么时候只给文字。
出处：https://openai.com/index/gpt-6-for-everyone/「How Intelligent UI works」

只有 GPT‑6 Sol（付费）和 GPT‑6 Luna（免费）支持。Pro 的 GPT‑6 Astra 不支持。
出处：https://help.openai.com/en/articles/20001598-intelligent-ui-in-chatgpt

### 2. 用什么描述

OpenAI 说有两样东西：一套"native, streamable components"的库，一个"compiler"。
编译器在模型生成的同时处理界面，让界面逐步出现。
出处：https://openai.com/index/gpt-6-for-everyone/「How Intelligent UI works」

组件的格式没找到。OpenAI 没说是 HTML、JSON 还是别的。
没有规格，没有 schema，没有 SDK。开发者文档里没有这个词。
出处：https://developers.openai.com/plugins（全站没有 "Intelligent UI"）

"native" 这个词说明组件由 ChatGPT 客户端画，不是模型写 HTML。这是本稿的推断，不是 OpenAI 的原话。

### 3. 在哪渲染

ChatGPT 的 Chat 标签页，web 和手机。
不在 Work 标签页。不在 Voice。
出处：https://help.openai.com/en/articles/20001598-intelligent-ui-in-chatgpt

人可以调低：Personalization → Layout and Visuals → Simple。调低之后还会有一些组件出现。
出处：同上

### 4. 状态怎么回传

有的组件能保存状态。帮助中心举的例子是清单（checklist）。刷新同一个会话还在。换会话就没了。
出处：https://help.openai.com/en/articles/20001598-intelligent-ui-in-chatgpt「Will my inputs or progress be saved?」

点按钮之后发生什么、状态怎么回到模型：没找到。

### 5. 动作怎么确认

没找到。博客说 ChatGPT 能"combine UI, data, and actions"。它没说动作要不要确认，也没说谁确认。
出处：https://openai.com/index/gpt-6-for-everyone/

### 6. 它能造什么

三类：把回答画得更直观（菜谱和时间线并排、路线上地图）；交互式解释（改输入看结果）；现场造一个工具（计算器、分账、小游戏）。
出处：https://openai.com/index/gpt-6-for-everyone/

第三类是关键。模型不只是挑版式，它能造一个带逻辑的小程序。这一点和擎的原则冲突，见第三节。

---

## 二、和已有东西的关系

### 1. MCP Apps

MCP Apps 是 MCP 的第一个官方扩展。2025-11-21 公布，规格 2026-01-26 定稿。
服务端用 `ui://` 这个 URI 声明界面资源。MIME 是 `text/html;profile=mcp-app`。
工具用 `_meta.ui.resourceUri` 指向它。宿主在隔离的 iframe 里放这段 HTML。
界面和宿主之间走 JSON-RPC over postMessage：`ui/initialize`、`tools/call`、`ui/update-model-context`、`ui/notifications/tool-result`。
宿主给界面 `theme`、`displayMode`（inline / fullscreen / pip）、`containerDimensions`。
不支持的宿主只显示文字结果。
出处：https://blog.modelcontextprotocol.io/posts/2025-11-21-mcp-apps/ · https://github.com/modelcontextprotocol/ext-apps/blob/main/specification/2026-01-26/apps.mdx

和 Intelligent UI 的区别：MCP Apps 里 app 画，模型不画。Intelligent UI 里模型画，app 不参与。

### 2. OpenAI plugins（原 Apps SDK）

OpenAI 的 ChatGPT plugins 实现了 MCP Apps。界面是 React 打包成 HTML，在 iframe 里跑。
`window.openai` 是 ChatGPT 自己加的扩展：`widgetState`、`setWidgetState`、`callTool`、`sendFollowUpMessage`。
OpenAI 建议先用 MCP Apps 的公共字段，再用自己的扩展。
出处：https://developers.openai.com/plugins/build/chatgpt-ui

DevDay 2026（2026-09-29）加了"plugin extensions"：侧栏、会话面板、文件查看器。
声明方式是工具 `_meta` 里的 `"openai/ui": { entrypoints: [{ type: "global" | "thread" | "file" }] }`。
出处：https://openai.com/index/devday-2026-recap/「Plugin extensions」 · https://developers.openai.com/plugins/build/extensions.md

OpenAI 的设计规范限制 app 的卡。一张卡最多两个动作，放底部。动作只能是一个会话回合或一次工具调用。不许嵌套滚动。ChatGPT 总在卡前面加 app 的名字和标志。
出处：https://developers.openai.com/plugins/concepts/ui-guidelines.md

所以 OpenAI 现在有两条界面路：

| | Intelligent UI | plugins / MCP Apps |
|---|---|---|
| 谁画 | 模型 | app |
| 用什么 | 封闭组件库，格式未公开 | HTML + JSON-RPC，公开规格 |
| 开发者能不能用 | 不能 | 能 |
| 在哪 | 只在 ChatGPT Chat | 任何支持 MCP Apps 的宿主 |

两条路会不会合并：没找到。帮助中心只说 plugins "will continue to work"。
出处：https://help.openai.com/en/articles/20001598-intelligent-ui-in-chatgpt

### 3. A2UI（Google）

A2UI 是 Google 2025-12-15 开源的协议。现在是 v0.9.1，v1.0 是候选版。
agent 发一段声明式 JSON，说"我要什么组件"。客户端用自己的原生组件画。
客户端维护一个"catalog"，agent 只能从里面挑。agent 的输出不是代码，客户端不执行任何东西。
JSON 是平的组件列表，用 ID 互相引用。这样模型能一点一点生成。
传输层用 A2A 或 AG-UI。
出处：https://developers.googleblog.com/introducing-a2ui-an-open-project-for-agent-driven-interfaces/ · https://github.com/google/A2UI

Google 的博客自己对比了 MCP Apps：A2UI 是"native-first"，MCP Apps 是取 HTML 放 iframe。
出处：https://developers.googleblog.com/introducing-a2ui-an-open-project-for-agent-driven-interfaces/

A2UI 和 Intelligent UI 形状一样：模型生成，从目录里挑，客户端画。区别是 A2UI 公开了格式，Intelligent UI 没有。

Gemini app 里有没有自己的生成式界面：本稿没查。

### 4. AG-UI（CopilotKit）

AG-UI 是 agent 后端和前端之间的事件协议。CopilotKit 发起，LangChain、CrewAI 参与。
它把生成式界面分三种。静态：模型输出进固定组件。声明式：agent 提树，app 校验再装。工具渲染：工具结果画出来。
它支持 A2UI 作为声明式那一种。
出处：https://docs.ag-ui.com/introduction

### 5. 四样东西放在一起

| | 谁生成 | 描述方式 | 谁画 | 确认谁管 |
|---|---|---|---|---|
| Intelligent UI | 模型 | 未公开 | ChatGPT | 没找到 |
| MCP Apps | app | HTML | 宿主的 iframe | 规格没说 |
| A2UI | agent | JSON，客户端目录 | 客户端原生 | 规格没说 |
| AG-UI | agent | 事件流 | 前端 | 没说 |
| 擎 | app（能力的结果） | JSON 卡，七种 | 脸（运行时） | 守门人 |

四样东西都没有把"确认"放进协议。擎有。

---

## 三、对照 FACE.md

擎定的四条：界面是状态的投影；app 只能说卡不能画；问话卡只有守门人能发；脸属于运行时。
出处：docs/FACE.md

### 1. 和擎一致的

**卡的词汇是封闭的。** Intelligent UI 有"组件库"。A2UI 有"catalog"。擎有七种卡。三者是同一个做法：发内容的一方只能从固定集合里挑。
这证明擎 2026-10-04 的决定在主流里有同行。

**按钮由系统画。** OpenAI 的规范说 ChatGPT 总在卡前面加 app 的名字。擎的 `from` 字段也是系统盖上去的。
出处：https://developers.openai.com/plugins/concepts/ui-guidelines.md · crates/qing-core/src/card.rs

**一张卡最多几个动作。** OpenAI 限两个，擎限三个。都是"动作是声明，不是像素"。

**没屏的时候没有它。** Intelligent UI 不支持 Voice。OpenAI 自己也没解决"只有声音怎么办"。
擎的每张卡带 `spoken`。这一点擎比它完整。

**可以调低。** ChatGPT 有 Simple 档。擎有形态（desk / watch / band）。擎的形态是设备定的，ChatGPT 的是人定的。

### 2. 能用在擎上的思路

**思路一：大脑也能发卡。**
今天擎的卡只从能力的结果来。大脑说话是对话气泡。
出处：docs/FACE.md「卡从哪来」

Intelligent UI 的要点是：模型根据问题决定版式。
搬到擎上就是：大脑拿到几个能力的结果，自己组一张卡。卡的种类是 `kv` 或 `list`。
卡的词汇不变。`from` 是 `agent:qing`。
用处：人问"明天几点开会、要不要带伞"。大脑把日程和天气合成一张卡。现在只能念两段话。

**思路二：有状态的清单卡。**
ChatGPT 的 checklist 能记住勾选。擎的 `list` 卡没有状态。
list app 的清单正好需要它：屏上勾一下，app 收到动作。现在 `actions` 只有卡级别的三个按钮。没有条目级别的动作。

**思路三：边生成边显示。**
Intelligent UI 的编译器让界面逐步出现。擎的控制台是 SSE，一张卡一条事件。
小屏一次只显示一件事，不需要逐步出现。控制台可以，但收益小。

### 3. 和擎冲突的

**模型现场造工具。** 计算器、分账、小游戏，都是带逻辑的交互。
这超出了"说"的范围。这是"画"。FACE.md 第一条："要画像素的（游戏）不是这个系统的目标。"
擎的小屏是 DRM 直接画，没有浏览器，也画不了。

**动作不经守门人。** Intelligent UI 里按钮做什么、要不要问人，没找到说明。
擎里任何动作都过守门人。模型组的卡上可以有按钮。按钮只能映射到一个能力调用。调用照样过守门人。
`ask` 还是只有守门人能发。大脑组的卡不能有 `ask`。

**MCP Apps 的 HTML。** 如果擎接第三方 MCP 服务器，它可能带 `ui://` 资源。擎要丢掉它，只用 `structuredContent` 里的卡。
现在 `qing-mcp/src/client.rs` 只读 `structuredContent`，已经是这样。
出处：crates/qing-mcp/src/client.rs:328

**大屏假设。** Intelligent UI 的例子是地图、并排对比、交互图。擎的第一台设备是手环，可能只有灯和声音。
这些例子一个都用不上。能用的只有控制台这张脸。

### 4. 设备没有大屏怎么看这件事

Intelligent UI 不支持 Voice。OpenAI 把它当"屏的功能"。它不是"回答的功能"。
擎相反：`spoken` 是必填，屏是可选。
所以擎借的不是组件，是"由谁来组卡"这一个决定。组件本身擎已经有，而且比它少、比它能念。

---

## 四、落到代码

前提：只借思路一和思路二。不借"造工具"。不借 HTML。

### 改动一：大脑能发卡

| 落点 | 改什么 | 量 |
|---|---|---|
| `crates/qing-core/src/mind.rs` | 给模型一个"给人看一张卡"的内置动作，参数就是 `Card` 的 JSON；收到之后盖上 `from = agent:qing`，丢掉 `ask`，发到总线 | 半天 |
| `crates/qing-core/src/card.rs` | 不改。词汇不变 | 0 |
| `crates/qing-core/src/guard.rs` | 这个动作是本地档、无痕迹。守门人已经会丢 app 的 `ask`，大脑的也走同一处 | 一小时 |
| 系统提示 | 告诉模型什么时候组卡、什么时候只说话。要和真模型过几轮 | 一天 |
| `docs/FACE.md` | 改一句："agent 说话是对话气泡不是卡"改成"agent 可以发卡，`from` 是 agent 名，不能发 `ask`" | 一小时 |
| `demo-day.txt` | 加一个场景：两个能力的结果合成一张卡 | 半天 |

三张脸不用改。它们画的是同一种卡。
合计两到三天。风险：模型乱组卡。靠系统提示和彩排收住。

### 改动二：条目级动作

| 落点 | 改什么 | 量 |
|---|---|---|
| `crates/qing-core/src/card.rs` | `ListItem` 加可选的 `key`；`Event::Action` 加可选的 `item` | 半天 |
| `crates/qing-screen/src/lib.rs` | `list` 卡的条目能点；点了发 `Action { from, key, item }` | 一天 |
| `crates/qing-console/src/console.html` | 同上，条目变按钮 | 半天 |
| `crates/qing-core/src/mind.rs` | 念条目也能触发，和现在念标签一样 | 半天 |
| `apps/list` | 收到动作把条目标成完成，返回新卡 | 半天 |
| `docs/FACE.md` | 卡的表里 `list` 加 `key?` | 一小时 |

状态不存在卡里。app 存在自己的数据目录，返回新卡。这和 FACE.md「界面是状态的投影」一致。
合计三天。

### 不做的

- 整页卡、分组卡（并排对比）。FACE.md 第七条：等真实的 app 需要再说。
- 控制台里放 HTML。违反第一条。
- 逐步渲染。收益小。
- 照抄 Intelligent UI 的组件格式。没公开，抄不了。

### 什么时候做

这两项都不在 AGENTS.md 的待办里。它们不帮助回答四个要验证的问题。
建议放在"板子到之后"的第 5 项后面。或者等真模型跑出"两个结果要合成一张卡"的用例再做。

---

## 五、能不能用、用在哪

能用一半。用在大脑：让大脑从擎已有的七种卡里组一张。不碰词汇，不碰脸。
不能用的另一半是"模型造工具"。擎的设备没有屏做这件事，擎的原则也不让。
