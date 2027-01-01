# QingOS · 模型服务

> 模型是设备，不是 app。像显卡一样：有驱动、有统一的入口、由系统调度和计费。app 和 agent 不自己带 key、不直连模型厂。

## 角色

一台设备同时用的是一组模型，不是一个。系统把用法定义成**角色**，谁要用模型申请的是角色，不是模型名；
每个角色绑到哪个后端由策略定，换模型不改任何 app：

| 角色 | 干什么 | 现在谁在服务 |
|---|---|---|
| `chat` | 对话和规划：拿着上下文和能力说明书，决定说什么、调什么 | 配置里的大模型（云 / 局域网 / 本机）。人在等回答时流式问（OpenAI 兼容、Anthropic 都会），边出字边切句，前面的句子先说（ADR 0024） |
| `judge` | 小判断：这句话归谁、要不要打扰人、一段话的要点 | 默认和 chat 同一个；有本机小模型就绑本机 |
| `vision` | 看图：人说「看看前面有什么」，拍一张送去看（`qing.look`，ADR 0025） | OpenAI 兼容的 `image_url`，或 Anthropic 的 image 块。推荐百炼的 `qwen3-vl-plus`（11-05 量的：一张图 1.0 秒），和对话同一把 key。没绑就用 main：qwen-plus 不会看图，Claude 会 |
| `listen` | 识别：录音变文字 | 百炼实时接口（`realtime`，边说边传，ADR 0024），或 OpenAI 兼容的 `/audio/transcriptions`（整段）。音频进程断句，运行时送去识别。没绑就用 main，Claude 不会识别 |
| `speak` | 合成：文字变声音 | OpenAI 兼容的 `/audio/speech`（要 WAV）。**要绑了才用**，不退回 main。系统要说的话切成句子，最多三句一起合成，按顺序放；一句的声音边收边放（2026-10-24 加回来，ADR 0004 补记；10-27 改成并行、流式）。人开口时先和后端连上。16 个字以内的句子存下来，下次在本地放（ADR 0024）。app 的卡带 `sound` 的照旧放 app 的 |
| `search` | 上网搜一句话（`qing.search`，ADR 0092） | 百炼自己的接口（`dashscope`）。**要绑了才用**，不退回 main。2027-01-01 在开发机上试过一次：7.9 秒 |
| `embed` | 记忆检索的嵌入 | 还没有 |

## 后端：一张能力表

每个后端声明自己是什么（`BackendInfo`）：名字、种类（`mock` / `openai` / `anthropic` / `realtime` / `dashscope`）、型号、
**在哪**（`local` 本机 / `lan` 局域网 / `cloud` 云）、会不会用工具、每百万 token 的价。
局域网那一档很重要：家里一台大机器给所有小设备供模型，对可穿戴和嵌入式尤其要紧——
它就是 OpenAI 兼容接口指到 `http://<家里的机器>:11434/v1` 这类地址，系统按地址判断在哪。

```toml
[model]                              # 不写别的就只有这一个后端，叫 main，所有角色都绑它
backend  = "openai"                  # 推荐（2026-11-04 dragon 定）：百炼新加坡区的 qwen-plus，量过最快，见下面的表
base_url = "https://dashscope-intl.aliyuncs.com/compatible-mode/v1"
model    = "qwen-plus"               # key 和识别、合成是同一把（百炼新加坡区）
# listen_language = "zh"            # 写死识别的语言。不写用界面现在的语言（屏上改过的优先）

[[model.backends]]                   # 备用：Claude。主用调不通时换它，答得更细，慢 0.5 到 2 秒
name = "claude"
backend = "anthropic"
model = "claude-haiku-5-5"           # 不写型号就是后端默认的，也是它

[[model.backends]]                   # 多个后端：各有名字。人在屏上或控制台加的记在状态盘里（model.backends），key 在 main 的 key 旁边，叫 <名字>.key
name = "home"
backend = "openai"
base_url = "http://192.168.1.20:11434/v1"
model = "qwen3:8b"

[[model.backends]]                   # 识别用的：OpenAI 兼容接口，型号写识别模型。推荐硅基流动：国内直连，中文识别
name = "audio"                       # （2026-10-22 定的推荐。硅基流动没用真 key 试过；别的 OpenAI 兼容网关 11-01 试过，见下）
backend = "openai"
base_url = "https://api.siliconflow.cn/v1"
api_key_env = "QING_AUDIO_KEY"
model = "FunAudioLLM/SenseVoiceSmall"
# 用 OpenAI：base_url = "https://api.openai.com/v1"，model = "gpt-4o-mini-transcribe"

[[model.backends]]                   # 合成用的：同一家，型号写合成模型，多一个音色 voice
name = "voice"                       # （2026-10-24 加的，型号名和音色名还没照硅基流动的文档核对）
backend = "openai"
base_url = "https://api.siliconflow.cn/v1"
api_key_env = "QING_AUDIO_KEY"
model = "FunAudioLLM/CosyVoice2-0.5B"
voice = "FunAudioLLM/CosyVoice2-0.5B:anna"

# 百炼用新加坡区（国际站，2026-11-04 dragon 定）：设备在海外，连北京要出境，慢，长连接也容易断。
# 新加坡区的 key 在国际站开，和北京区的不通用。设备在国内用，换成 dashscope.aliyuncs.com 和北京区的 key。
[[model.backends]]                   # 推荐（ADR 0024）：百炼的实时接口，识别边说边传。地址写到 realtime 为止
name = "hear"
backend = "realtime"
base_url = "wss://dashscope-intl.aliyuncs.com/api-ws/v1/realtime"
api_key_env = "QING_DASHSCOPE_KEY"
model = "qwen3-asr-flash-realtime"

[[model.backends]]                   # 同一家的合成：型号里有 tts 的是合成。音色不写是 Cherry
name = "say"
backend = "realtime"
base_url = "wss://dashscope-intl.aliyuncs.com/api-ws/v1/realtime"
api_key_env = "QING_DASHSCOPE_KEY"
model = "qwen3-tts-flash-realtime"

[[model.backends]]                   # 看图（ADR 0025）：同一家，OpenAI 兼容
name = "eyes"
backend = "openai"
base_url = "https://dashscope-intl.aliyuncs.com/compatible-mode/v1"
api_key_env = "QING_DASHSCOPE_KEY"
model = "qwen3-vl-plus"

[[model.backends]]                   # 上网搜（ADR 0092）：同一家，同一把 key。只会搜。按次收钱，搜到的字另算 token
name = "web"
backend = "dashscope"
base_url = "https://dashscope-intl.aliyuncs.com"
api_key_env = "QING_DASHSCOPE_KEY"
model = "qwen3.7-plus"

[model.roles]                        # 角色 → 后端
chat  = ["main", "claude", "home"]   # 写一串：前一个调不通换下一个（百炼断了换 Claude，云都断了换家里那台）
judge = "home"
listen = "audio"
speak = "voice"                      # 不写就不合成：系统的话只有文字
search = "web"                       # 不写就没有上网搜。产品配置还要写 [web]
vision = "eyes"                      # 不写就用 main：main 不会看图，「看看」就报错

[model.reach]                        # 角色的话最远能出到哪：local / lan / cloud，没写是 cloud（2026-10-22）
judge = "lan"                        # 小判断只给家里那台；绑的后端太远就换近的，近的都没有就拒绝

[model.budget]
tokens_per_day = 2000000             # 每个主体一天的额度；人格在 [[agent]] 里可以单独写 tokens_per_day
```

真的识别、合成后端走一个来回（合成一句再识别回来）：`crates/qcore/tests/voice_real.rs`，要网、要 key，默认不跑，
地址和型号从环境变量读。2026-11-01 用一个 OpenAI 兼容的网关跑过：识别 1.8 到 2.4 秒；合成 3 秒左右，第一块 2.3 秒上下（晚上四次的数，上午第一次是 4.1 秒）。
2026-11-04 在开发机上对同一个网关量了五个合成型号（qwen3-tts-flash、minimax speech-2.8-turbo、speech-02-turbo、gpt-4o-mini-tts、mimo-v2.5-tts），
第一块都在 2.5 秒以上：慢在网关，不在型号。所以改直连百炼（ADR 0024）。
百炼的实时接口：`realtime_speak_then_hear_live`（同一个文件，读 `QING_DASHSCOPE_KEY`），量合成第一块和说完以后多久出字。
2026-11-04 在开发机上（海外）连新加坡区量过一次：
- 合成第一句「小黄鸭往前走三步，」：第一块 0.28 秒，整句 0.54 秒。
- 合成第二句（接着用第一条连接）：第一块 0.13 秒，整句 0.22 秒。
- 边听边认：说完以后 0.17 秒出字，两句都认对了。
原来的网关第一块要 2.5 秒以上。板子上还没量。

一整轮（同一天，开发机）：Mac 的 `say` 念的问话当麦克风（`[audio] wav`），识别、合成用百炼，对话模型也用百炼新加坡区。
运行时打的 `[voice] end of speech to first sound`（秒）：

| 问话 | 对话模型 | 一共 | 识别 | 想 | 合成第一段 |
|---|---|---|---|---|---|
| 今天几点了？ | qwen-plus | 0.8 | 0.1 | 0.5 | 0.2 |
| 讲一个小黄鸭的故事，三四句话 | qwen-plus | 1.8 | 0.2 | 1.3 | 0.2 |
| 番茄炒蛋怎么做？ | qwen-plus | 0.8 | 0.2 | 0.4 | 0.2 |
| 今天几点了？ | qwen3.6-flash | 3.2 | 0.1 | 2.8 | 0.2 |
| 讲一个小黄鸭的故事 | qwen3.6-flash | 3.5 | 0.2 | 3.1 | 0.2 |
| 番茄炒蛋怎么做？ | qwen3.6-flash | 2.5 | 0.2 | 2.1 | 0.2 |

- 识别和合成加起来不到 0.4 秒。剩下的都在「想」，换对话模型差好几倍。
- 讲故事那句分着念了（流式回答）：「想」算到第一句先念出来，要等第二句写完、第三句开头。
- 同一天 dragon 换了 Claude 的 key，又用 Claude 量了一遍：

| 问话 | 对话模型 | 一共 | 识别 | 想 | 合成第一段 |
|---|---|---|---|---|---|
| 今天几点了？ | claude-haiku-4-5（后端默认） | 1.4 | 0.1 | 1.0 | 0.3 |
| 讲一个小黄鸭的故事 | claude-haiku-4-5 | 2.4 | 0.3 | 1.9 | 0.2 |
| 番茄炒蛋怎么做？ | claude-haiku-4-5 | 1.7 | 0.2 | 1.2 | 0.3 |
| 今天几点了？ | claude-haiku-5-5 | 3.5 | 0.1 | 3.1 | 0.2 |
| 讲一个小黄鸭的故事 | claude-haiku-5-5 | 1.8 | 0.2 | 1.3 | 0.2 |
| 番茄炒蛋怎么做？ | claude-haiku-5-5 | 2.5 | 0.2 | 2.1 | 0.2 |
| 今天几点了？ | claude-sonnet-5-5 | 2.0 | 0.2 | 1.5 | 0.3 |
| 讲一个小黄鸭的故事 | claude-sonnet-5-5 | 3.0 | 0.2 | 2.5 | 0.3 |
| 番茄炒蛋怎么做？ | claude-sonnet-5-5 | 2.4 | 0.2 | 2.0 | 0.2 |

- Claude 比 qwen-plus 慢，「想」多 0.5 到 2 秒。每种只跑了一次，数会跳。
- 番茄炒蛋：claude-haiku-4-5 和 qwen-plus 都说「不知道」，大一些的型号都答了。

## 入口：一次请求

内核里只有一个入口 `ModelService::complete`，一次请求带着：**谁**（主体：`user:dragon`、`agent:旅行助手`）、
**什么角色**、消息和能力说明书、**约束**（必须不出门）。服务做这几件事，按顺序：

1. **路由**：按角色找后端。只用角色绑了的；绑的名字一个都没有就报错，不换成别的后端（2026-10-22 之前会悄悄换成第一个）。
   要求不出门的，后端不在本机就换一个本机的，没有就拒绝——而不是偷偷发出去。
   角色在 `[model.reach]` 里限了最远（比如 lan）的，同样只用不超过它的后端。
2. **预算**：这个主体今天用了多少 token，超了就拒绝（"今天的模型额度用完了"），不扣钱。
3. **出门前检查**（后端不在本机才做）：设置项里标了 `secret` 的值（日历链接、推送 key）一律替成 `<secret>`；
   能力结果里 app 标了 `_private` 的值（地址、电话）替成 `<私事>`（2026-10-22，APP.md）；
   图的数据不带。上下文是被管理的资源，这里是它离开设备前的最后一道。
   合成不替换：一句里有 key 或私事，这一句不发出去，只在屏上显示（替成 `<私事>` 再念，人听到的是错的话）。
4. **调用**。调不通（网断了、对方出错）换这个角色绑的下一个后端，每个都要重新过第 3 步。
5. **记账**：每次调用记一行 `model_calls`——时间、主体、角色、后端、型号、进出 token、有没有出门。
   `cached` 记输入里从模型那边的缓存读了多少（价格约一折）。型号记后端真在用的那个。
   缓存（ADR 0013）：系统提示一个任务里不变，Anthropic 后端在系统提示末尾打缓存标记，能力说明和系统提示从第二次调用起从缓存读；
   OpenAI 兼容的后端自己按前缀缓存，不用标记。缓存留五分钟，隔久了的第一次调用要重写一次（贵四分之一）。
   记元数据不记内容。控制台「模型」里按主体和后端看今天的用量。

## 没有模型的时候

意图匹配、命令词、权限、守门人的日志都不靠模型。回溯（「刚才做了什么」）2026-11-04 起交给模型（ADR 0023）。云挂了、额度用完了，设备不变砖：本地能力照常闭环，
远端的事告诉人"现在没有模型"。这是把 app 的词从运行时清干净的另一个理由。

## 还没做的

- 真正的本机后端（llama.cpp / ONNX）——接口是现成的 OpenAI 兼容，缺的是把运行时编进镜像。
- `judge` 真正用起来（大脑里的小判断现在是规则）、`embed`。
- 费用（按价表折成钱）、缓存、免打扰时段和预算的联动。
