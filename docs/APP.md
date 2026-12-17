# 在 QingOS 上开发一个 app

> app 是一包能力加声明。它被调用，不被打开；它"说"，不"画"；它不认识屏幕，也不认识用户。

这页是给开发者的：一个 app 长什么样、怎么声明、怎么跑、怎么调、怎么装。界面的规矩在 [FACE.md](FACE.md)，
系统和 app 的边界在 [ARCHITECTURE.md](ARCHITECTURE.md)。第一个按这页写的 app 是 [`apps/agenda`](../apps/agenda/)（日程），照着抄就行。

## 一个 app 是什么

一个目录：

```
agenda/
  app.toml            清单：我是谁、要什么
  bin/agenda.cwasm    一个 wasm 模块（编成了本机码）：运行时装上它，问它"你有哪些能力"
```

app 用 Rust 写，编成 wasm32，再编成设备的本机码。运行时把它装进自己的进程里隔离着跑（wasmtime）：
它没有系统调用，能用的只有运行时给的几个函数（联网、存数据、推卡、时间、日志、定时）。内存上限、要不要网由清单定。
一次调用（能力、事件）自己算的时间最多三十秒，等网络的时间不算。超了、或者 panic 了，运行时打断这次调用、把 app 重新装一遍：
内存里的状态（`static` 里的）丢掉，数据（`data_write` 存的）还在。
人说话、模型决定、守门人放行，系统才调它。它的结果以**卡**的形式回来，系统画在屏上、念出来，守门人写一行日志。
一个 .wasm 到处跑：开发机、QEMU、板子只差编本机码那一步。

app 不能：画像素、拥有页面、自己问人要确认（`ask` 卡只有系统能发）、自己带模型的 key、直接碰硬件、读别人的记忆。
app 能：声明能力、意图、设置项、简报、订阅事件；返回卡；主动推卡（受系统节奏管）；带一个人格。

## 清单 `app.toml`

```toml
[app]
name        = "agenda"            # 日志里的名字、卡上的"谁发的"。能力都叫 agenda.*，别的前缀装上时丢掉。不能叫 qing
title       = "日程"
version     = "0.1.0"
description = "从你的日历取今天明天的安排，开会前提醒"
command     = "bin/agenda.cwasm"  # 相对这个目录：编好的 wasm 模块（scripts/build-apps.sh 出）
network     = true                # 要不要网。false 的 app 调 http 只拿到错
location    = false               # 要不要知道设备的所在地（家在哪）。true 才拿得到，装的时候人看得到
mic         = false               # 要不要录一段话（docs/adr/0018）。只在人点了你的按钮时能开始录，装的时候人看得到
call        = false               # 要不要打电话（docs/adr/0019）。只在人点了你的按钮时能开始打、接，装的时候人看得到
mcu         = false               # 要不要和 MCU 收发帧（docs/adr/0021）。一台设备只给一个 app，装的时候人看得到
body        = false               # 要不要身体：给机器人发「做什么」「目标」（docs/adr/0051）。一台设备只给一个 app，集市不收
lan         = false               # 要不要和局域网里别的设备上同名的 app 互相广播（docs/adr/0029）
listen      = 0                   # 在局域网上等别人连进来的端口，1024 以上，一个 app 一个。0 是不等（docs/adr/0035），装的时候人看得到
mdns        = ""                  # 系统替你回的 mDNS 服务，比如 "_vibebuddy-vibeplay._tcp"，端口就是 listen。要先写 listen
lan_probe   = false               # 要不要探本网段的设备和端口、看附近的 Wi‑Fi、测本机网速（docs/adr/0064、0078）。只有镜像里带的 app 能写，集市和后装的都不收
rate_hz     = 0                   # 要系统按固定频率调你（docs/adr/0021），最多 200。0 是不调
screen      = ""                  # 写 "full" 是整屏页：一整块屏的画面，没有系统栏，要配 rate_hz = 60（docs/adr/0030）
frame       = ""                  # 整屏页交哪种画面：不写是 240×160、256 色；"640x480" 是真彩，系统不放大（docs/adr/0036）
cover       = ""                  # 整屏 app 在家上的封面：app 目录里的 PNG，比如 "assets/cover.png"（docs/adr/0033）
stick       = ""                  # 收摇杆：人看到的名字（「开着走」）。空的是不收（docs/adr/0021「人直接控制」）
memory_mb   = 64                  # wasm 的内存上限
files       = []                  # 收人传来的哪几种文件：扩展名，小写，不带点，比如 ["epub", "txt"]。空的是不收（docs/adr/0061）

# 想收哪些系统事件（没写就一个都收不到）：
#   tick    每分钟一次（主动提醒靠它）
#   near    有人走近 / 走开
#   notice  外设报的事
#   mute    静音开关
#   listen  设备开始听人说话 / 听完了（按键、唤醒词都算，ADR 0073）
events = ["tick"]
pushes_per_hour = 6               # 主动推卡的上限，超了系统只画不念

# 可选：随 app 来的人格。有自己的身份（agent:日程助手）和白名单；tools 不写就是 agenda.* 全部
# [[agent]]
# name    = "日程助手"
# aliases = ["日程"]
# prompt  = "你管日程。……"
# tools   = ["agenda.list", "agenda.find"]

# 可选：建议的版面（docs/adr/0008）。家按它摆：槽是你自己的 ref 常驻卡，或系统块 sys:clock / sys:date。槽一到八个。
# 怎么摆，两种写一种：grid（格子）或 coords（坐标）。grid 写名字是用系统现成的：stack（一列）、side（第一个槽占 3/5，其余叠在另一边）、
# photo（第一个槽的图铺满，其余叠在图下半截）；或者自己写一棵树，节点是：row = [...]（一行，竖屏退成一列）、col = [...]（一列）、
# slot = 2（第几个槽，从 1 数；big = true 画大的）、photo = 1 加 over = [...]（图铺满，over 叠在下半截）、rest = "col" / "row"（还没摆的槽）。
# 槽还能写画法：look = "plain"（裸字，没框）、"hero"（kv 卡键大字）、"button"（大按钮，点了弹出那张卡，label 是按钮上的字）；
# go = "app/页" 是点了去那一页（button、hero 都认）；icon = "shield" 这样的图标名，hero 画在小标题那一行；
# scale 字放大几倍；tint 底色（主题色名字或 "#rrggbb"）。text = "……" 是一行静态字，line = true 是一条线。系统块多一个 sys:date-full（2026年10月11日 星期日）
# 和 sys:settings（齿轮和「设置」，点了进系统设置；look = "button" 时是一个大按钮）。
# 节点的 w 是在一行里占几分，默认 1。字号的基数、间距、字体归系统，这里只能按倍数放大。
# 农历不是系统块：要的 app 用 `qapp::lunar` 算，自己钉一张卡。
# 设置里存的版面优先；再是镜像 qing.toml 的 [screen.layout]；再是第一个带 [layout] 的 app 的。槽都空着时退回通用家。
# 镜像 qing.toml 的 [screen.layout] 也能写 coords：文件相对 qing.toml 所在的目录，图放在坐标文件旁边的 assets/（产品的首屏，docs/adr/0057）。
# [layout]
# grid = "side"
# slots = ["photo", "today", "sys:clock"]
# 自己摆的例子：时钟大的在左上，日期和清单在它下面，照片占右边 2/5。
# grid = { row = [{ col = [{ slot = 3, big = true }, { slot = 2 }], w = 3 }, { slot = 1, w = 2 }] }
# 带几个版面就写 [[layout]]，每个有 name；第一个是默认的，别的人在设备的设置 → 屏幕里选。家庭时光屏的 app（family-moments 仓库的 display/app）有三个。
# 到点要人的卡（带动作的）来了，系统盖在版面上画成大卡大按钮，点完露出版面；不带动作的卡直接进卡流。
# 或者 coords（坐标）一个元素一个元素按坐标摆，能照设计图像素级做（docs/adr/0014）：写 coords = "layouts/xxx.toml"。坐标文件里：
#   background = "#F4F1E9" 或 "asset:底图.jpg"（app 目录 assets/ 下的）；night = "layouts/xxx-night.toml"（夜里换的那份）
#   [[item]] 一个元素：at = [x, y, 宽, 高]（1280 × 800 的设计单位），内容三选一：
#     text = "{next.time}"（字；{ref.字段} 从槽里那张常驻卡取，{sys.clock} / date / date-full / weekday / ymd / md 是系统的）
#     image = "asset:icon.png" 或 "{photo}"（槽里那张图卡的图）
#     [[item.span]] 一行几段（字、图、竖线），gap 是段间距
#   字：font = sans / serif / kai / hand / display / mono，weight = 100–900，size，color，tracking，leading，align，valign，
#     shrink（放不下缩字号），vertical（竖排），rotate（度），glow = [颜色, 散开]，shadow = [颜色, x, y, 散开]
#   框：radius，fill = "#rrggbb(aa)" 或 "linear(角度, 颜色 位置, …)" / "radial(cx, cy, r, 颜色 位置, …)"，border，drop（影子），frost（毛玻璃）
#   图：fit = cover / contain / fill，opacity，veil = [[边, 占几成, 颜色, 起点透明度, 终点透明度]]，soften = [[边, 占几成, 最虚多少]]
#     frames = [["asset:a.png", 秒], …]：几张图轮着放，放完从头来（眨眼，docs/adr/0057）；只在家在屏上时放，image 是不放时画的那张
#   行为：tap = "today"（点了开那张常驻卡；tap = "sys:ask" 是系统的说话按钮：点了开始听，问 QingOS 的 agent，屏画在听、等回答、回答、没连上几屏），when = "{next.time}"（空了不画），colors = { "妈妈" = "#F2DAD6" }（color、fill 写绑定时按值查）
#   [overlay] 到点的提醒盖在版面上的样子：width、radius、pad、card、title / head / body = [字号, 颜色]、button = [高, 圆角, 字号]、primary / secondary = [底, 字]、dim、blur
# 卡给坐标里的字用 `.with_field("time", "20:00")`。家庭时光屏的 app 有三份照设计图写的（`display/app/layouts/`）。
```

能力本身（工具、意图、设置项、卡）**不写在清单里**，由 app 在 `tools/list` 里声明——代码是唯一的来源，清单只管身份和权限。

## 声明能力

一个能力 = 一个 MCP 工具加几样 QingOS 自己的东西（放在 `_meta.qing`）：

| 字段 | 必填 | 是什么 |
|---|---|---|
| `name` | 是 | `<app>.<动作>`：`agenda.today`。前缀必须是 app 的名字：不是的，运行时登记时丢掉（不然一个 app 能顶掉别人的能力） |
| `description` | 是 | 一句话。守门人问人的时候念的是它："要联网查日程，允许吗"——所以要短、要像人话 |
| `inputSchema` | 是 | JSON Schema，给模型看的参数 |
| `risk` | 是 | `local`（本地可逆：灯、计时）/ `remote`（出门但可逆：查询）/ `irreversible`（花钱、发出去、开锁） |
| `preview` | 建议 | 不可逆的事守门人念给人听的模板：`给{to|你的手机}发消息：{text}`。`{参数}`、`{参数|默认值}` |
| `intents` | 可选 | 本地闭环的句式，见下 |
| `settings` | 可选 | 设置项，见下 |
| `briefing` | 可选 | `true` 的话，人打招呼时系统会调它，把 spoken 念出来（天气、今天的安排） |

Rust 里这是 `ToolSpec`；用 `qapp` 框架的话直接填结构体。别的语言照 JSON 来（见最后一节）。

### 风险档决定一切

| 档 | 守门人怎么做 | 日志 |
|---|---|---|
| `local` | 不问，做完灯闪一下（说话问的再念一句摘要） | 写一行 |
| `remote` | 第一次问："这一次 / 以后都行 / 不行"；人按了常设就不再问；升级改了远端可逆的能力（名字、说明、参数）会再问一次 | 写一行 |
| `irreversible` | 每次都问，哪种键按的确认都算（ADR 0068），嘴上说"好"不算 | 写一行，写上谁按的键 |

没有撤销（docs/adr/0023）。要能改回去，就给一个反着做的能力（`list.add` 和 `list.remove`）。人说「撤销」，模型用它。

声明错档是最严重的错：把花钱的声明成 `remote`，人就会在没按键的情况下被扣钱。拿不准就往高了报。

**要网的 app 没有 `local` 档。** 清单里 `network = true` 的进程，它声明的 `local` 能力系统按 `remote` 对待：
进程能出门，系统就不信它"只在本地"。第一次问一次，人按了常设就不再问。想让某个动作真的不问，把它放到一个不要网的 app 里。

### 意图：哪些话是找我的

```json
"intents": [
  { "pattern": "今天 有什么 安排", "args": { "day": "今天" } },
  { "pattern": "明天 有什么 安排", "args": { "day": "明天" } },
  { "pattern": "{day:word} 几点 {what:text}" }
]
```

句式按空格分段：字面段按顺序都要在话里出现（中间可以隔别的字，"把客厅的灯调到三十"能对上 `灯 调到 {b:percent}`）；
`{名字:类型}` 是槽，取两段字面之间那截。类型：`percent`（0–100）、`number`、`duration`（秒：三十分钟、两小时）、
`word`（一个词，去掉头尾的虚字）、`text`（原样一句话）。`args` 里是句式里没有的固定参数。

意图是给**本地闭环**用的：`local` 档的能力对上意图就直接做，不上模型、不花钱、不出门。其它档对上了也只是帮模型少猜。
运行时不认任何 app 的词——"灯""日程"这些字只存在于你的声明里。别写太宽的句式（`{x:text}` 一个槽会吃掉所有话）。

### 设置项：系统替你画

```json
"settings": [
  { "key": "QING_CALENDAR_URL", "label": "日历地址", "kind": "secret",
    "hint": "iCal / ICS 的私密链接，Google 日历在「设置 → 私密地址」里" },
  { "key": "QING_MESSAGE_TO", "label": "默认发给谁", "kind": "text" },
  { "key": "QING_MESSAGE_KIND", "label": "通道类型", "kind": "choice", "choices": ["", "bark", "ntfy"] }
]
```

控制台「app 设置」里按声明画表单；值存在设备的状态盘上，`host::setting(key)` 读得到。`secret` 不回显。
app 不自己存配置文件，不自己做设置页。
**只读得到自己声明过的 key。** 没声明的 key 一律是空，就算运行时的环境里有。开发机上声明过的 key 也看运行时的环境变量
（`QING_CALENDAR_URL=… qing --app apps/agenda`），但模型的 key（`QING_MODEL*`）和 Wi‑Fi 口令（`QING_WIFI*`）声明了也拿不到。

### 所在地：系统给，不用自己做设置项

设备放在哪是**设备设置**（所在地，docs/adr/0016）：人第一次开机时在屏上或控制台设一次，所有 app 共用。
清单里写 `location = true`，`host::location()` 就回 `Place { name, region, country, lat, lon }`；人还没设、没声明都是 `None`。
人换了马上就是新的。别自己再做一个「家在哪个城市」的设置项。开发机上在 qing.toml 的 `[device] place` 写一个。

### 录一段话：系统录，录完交给你

清单里写 `mic = true`（docs/adr/0018）。人点了你卡上的按钮，你在处理这个 `Event::Action` 时调 `host::record_start(tag)`：
系统叮一声开始录，不断句，最长 60 秒。人再点你的按钮时你调 `host::record_stop(id, true)`；「不发了」是 `false`。
录的时候点旋钮、按 A 也是发送，按 C 是不发了，这些系统管。录完给你一个 `Event::Recorded { id, tag, result }`：
成功是整段 WAV（16 kHz、单声道、16 位），不成是为什么（「不发了」、没有麦克风、静音）。
别的时候（tick、定时、联网回来、agent 调你的工具）`record_start` 回 0。录的那段时间里，卡带的声音不放。

### 动身体：MCU 的帧和定频调用

清单里写 `mcu = true` 和 `rate_hz = 50`（docs/adr/0021）。一台设备只有一个 MCU，只给一个 app：后装的那个起不来。
系统给你一条单独的线程，每 1/rate_hz 秒调一次你交给 `app.every(f)` 的函数。`f` 不能等，要在一个周期里算完；
超过 2 秒实例重建。晚了不补，跳到下一个周期，一分钟记一行日志。

- `host::mcu_recv()` 取 MCU 发来的最早一帧，没有回 None。系统最多替你留 64 帧，旧的先丢。
- `host::mcu_send(&bytes)` 发一帧，最长 1024 字节。没要 MCU、线没接上回 false。
- 帧里是什么，你和 MCU 固件自己约定。系统只管收发，不看内容。线由设备的 qing.toml 接：`[bridge] mcu = "/dev/ttyHS1"`
  （串口），开发机上可以是 `"tcp:127.0.0.1:7600"`（仿真）。
- 人要「全部停下」时，你不用订阅也收到 `Event::Halt`。要动的东西马上停。
- 安全分三层：你的控制回路自己判断；「全部停下」由你停；MCU 固件在一段时间没收到目标时让执行器放松，这一层不靠你。

`../vibeduck/app` 是例子：每个周期读传感器帧、跑策略、发目标角度。`../vibeduck/sim/mcu.py` 是仿真的 MCU。
鸭子一秒交十次现况（`host::watch`）：要了什么、实际在做什么、为什么不一样、每个关节要几度实际几度。`../vibeduck/scripts/duck-watch.py` 画在终端里。

### 动机器人：身体接口

清单里写 `body = true`（docs/adr/0051）。一台设备只给一个 app，后装的起不来。集市不收要身体的 app，它只能预装。
身体是运动进程（docs/adr/0050），运行时经身体接口（docs/adr/0049）给它发命令。

- `body_task(名字, 参数)` 发一个「做什么」，参数是 JSON，返回编号。名字是机器人配置里姿势的名字（比如「站起来」）。
  没有身体、身体没心跳、全部停下了，回 -1。
- `body_target(角度)` 发一个「目标」：每个关节一个 f32（弧度），按机器人配置的关节顺序。停着的身体不理它，要先发一个「做什么」。
- `body_recv()` 取最早的一条「做到哪了」：`{"id": 1, "progress": "accepted" | "done" | "refused" | "failed", "note": "…"}`。
- 这三个 qapp 里还没有，直接用 `qing` 模块的导入函数。例子是 `sim/robot/app`。
- 能力的风险档照 docs/adr/0051 报：原地的姿势是本地档；走去家里的一个地方、手臂拿放东西是远端档；
  收不回来的事、用力推拉、碰人、开门出门是不可逆档。
- 速度上限归系统，你改不了：运动进程照它限速度。人要改，说「速度上限改成 30」，每次要人确认。
- 人要「全部停下」时，你不用订阅也收到 `Event::Halt`。身体自己也停，不靠你。

### 整屏页：每帧交画面、读键、发音调

清单里写 `screen = "full"` 和 `rate_hz = 60`（docs/adr/0030）。系统每帧调一次你交给 `app.every(f)` 的函数，调完取画面。
不用权限：这四样都不读人的东西。

- 画面：`qapp::full::Frame` 是 240×160 个像素，一个像素是调色板的一格；调色板 256 格，你自己定。
  画完 `frame.show()`。一帧交一次；这一帧没交，系统接着放上一帧。
- 键：`qapp::full::Keys`。每帧开头 `keys.read()` 一次，再问 `held`（按着）、`pressed`（这一帧刚按下）、`released`。
  键有十字键、A B X Y、L1 R1、Start、Select。菜单键、电源、音量归系统。
- 音调：`qapp::full::tone(声道, 频率, 毫秒, 音量)`。声道是两个方波、一个三角波、一个噪声（噪声的频率是它变的快慢）。
  音量 0–100，毫秒是 0 就停。同一个声道上新的顶掉旧的。音乐写成音符，你每帧自己发。
- 短录音：`qapp::full::tone_wav(&wav)`，16 位 PCM，最长 2 秒，和音调混着响。长的用 `host::sound`。
- 开始听的声音（ADR 0073）：产品配置 `[audio.listen_sound] app` 指定的 app 能用 `host::listen_sound(&wav)` 交一段，最长 1.5 秒。人叫设备以后放它，不放叮。
- 状态都放在自己的内存里（静态变量）。系统存下整块内存就是一个随时存档，你不用写代码。

#### 真彩画面：640×480，系统不放大

240×160、256 色画不出的画面，清单里多写一行 `frame = "640x480"`（docs/adr/0036）。只能和 `screen = "full"` 一起写。

```toml
screen  = "full"
frame   = "640x480"
rate_hz = 60
```

- 画面：`qapp::full::Frame565`，`pixels` 是 640×480 个像素，一个像素两个字节，RGB565，高字节在前。
  第 (x, y) 个点在 `pixels[(y * 640 + x) * 2]` 和它后面一个字节。画完 `frame.show()`。
- 系统一直显示最后交的那一帧。画面没变就不用交，省电。
- 系统不放大：一个像素就是屏上一个像素，放在屏中间，四周涂黑。720×480 的掌机上左右各 40 个黑点。
- 屏比 640×480 小的机型上，app 起不来，日志写着原因：`[app] cannot start color, skipped: cannot install color: it needs a 640×480 screen (frame in the manifest), this screen is 480×320`。
- 写了 `frame` 的 app 只交 `Frame565`：调 240×160 的 `Frame::show()` 回 false。没写的调 `Frame565::show()` 也回 false。
- 键、音调、短录音、随时存档、等连都照旧。
- 截图（菜单键加 A、`vibeplay shot`）存 640×480 的 PNG，不放大。`vibeplay run` 的窗口是 720×480，画面在中间。网页版还不认。
- `crates/full-color` 是例子：八条色带，一个白块跟着十字键走，画面变了才交。`image/frame-test.sh` 在 QEMU 里验。

开发机上试、出网页版、打包、推到设备：用公开的 VibePlay（`github.com/second-state/vibeplay-sdk`，ADR 0034）。

```sh
vibeplay run <app>                                       # 开窗口玩：放大 3 倍，方向键、X=A、Z=B，Esc 退出
vibeplay run <app> --headless --frames 60 --input 脚本   # 不开窗口，印出发的音调
vibeplay shot <app> --frames 30 --input 脚本 --out a.png # 第 30 帧存成 PNG
vibeplay push <app>                                      # 推到设备上，设备屏上按 A 装（POST /api/apps/push）
```

画面、按键、声音的代码在 qingos-sdk 的 qfull 里：设备的运行时和 `vibeplay` 用同一份。
`qapp::full` 里还有精灵、地图块、镜头、点阵字、音乐这几样小工具（只在 app 里，系统不认）。VibePlay 的 Skill 里有写法。

设备这头装整屏 app 有两条路，都只收不要权限的整屏 app：

- `POST /api/apps/push`，请求体是包。设备屏上问一句，列出要的权限，人按 A 才装；装完打开。不要开发者模式（ADR 0080 第 9 条）。
  不在开发者模式时每次都问。开发者模式下同名的直接换，只有新的、多要权限的、换集市装的或预装的才问。
- 机型配置写了 `[card]` 的，开机时装插着的卡上 `dir` 目录里扩展名是 `ext` 的包。卡是人插的，不问。
  和预装的、集市或控制台装的 app 同名时不装，日志里说一句（ADR 0034 第 10 条）。

### 和别的设备上的自己说话：局域网的通道

清单里写 `lan = true`（docs/adr/0029）。同一个网段里，别的设备上同名的 app 收得到你发的，你也收得到它们的。

- `host::lan_send(&bytes)` 广播一段，最长 1200 字节。自己收不到自己发的。没要、太长、网还没起来回 false。
- `host::lan_recv()` 取收到的最早一段，没有回 None。系统最多替你留 32 段，旧的先丢。要轮着取：定频调用里取，或者定时取。
- 写了 `lan` 的不能从卡上装、从开发机推（ADR 0034 第 10 条）：在控制台「装 app」里装。
- 内容是什么你自己定。系统不看，不配对，不验来源：同一个局域网里谁都能发。收到的别当成人说的。
- 所以收到以后能做的事要小，要有开关、默认关。小黄鸭的「一起唱」是例子：开着才跟着唱，最坏是吵。
- 包会丢，也会重复：要紧的发几遍，按编号去重。每发一段，系统记一行日志。
- 开发机上：`QING_LAN_PORT` 换端口，`QING_LAN_IF=127.0.0.1` 只走本机（`../vibeduck/sim/choir.sh` 这样起三只鸭子）。

### 等别人连进来：端口和 mDNS

清单里写 `listen = 7342`（docs/adr/0035）。系统开这个端口、收连接，一行一行交给你。你不碰 socket。
再写 `mdns = "_vibebuddy-vibeplay._tcp"`，系统替你回这个服务：别的设备用 mDNS 找得到你。

- 连接上的事是 `Event::Conn { id, what }`：`Conn::Open { peer }` 连上了（`peer` 是 `192.168.1.20:51234`），
  `Conn::Line(text)` 来了一行（不带换行），`Conn::Close` 断了。`id` 认是哪一条。
- `host::conn_send(id, line)` 发一行，系统补上换行。行里有换行、超过 8192 字节、连接不在回 false。
- `host::conn_close(id)` 关掉一条，之后来一个 `Conn::Close`。
- `host::mdns_set("小黄的掌机", &[("key", "...")])` 定实例名和 TXT，再调一次就换。实例名不能空、不能有点，最长 63 字节。
  没调之前，实例名是 app 的名字，TXT 是空的。钥匙这种运行起来才有的东西放进 TXT 用它。
- `host::random(32)` 给随机字节（最多 4096 个），从系统的随机源来。做钥匙、配对码用。不用写清单，谁都能调。
- 只收局域网（10/8、172.16/12、192.168/16、169.254/16）和本机来的连接，别的直接关。同时最多 4 个，多的直接关。
  超过 8192 字节的一行整行丢掉，连接不断。对方 5 秒不收你发的，系统断掉那条。
- 系统不看内容，不配对。谁能连进来、连进来能做什么，你自己管：VibeBuddy 用 Noise 握手，没配对的钥匙过不去。
  不做 TLS，要加密就在行里做。
- 整屏 app 停下（不在前台、按了菜单键、合盖）时，系统关掉端口和所有连接，撤掉 mDNS。回到前台再开。
  清单再写 `background = true` 的例外（docs/adr/0042），见下一节。
  普通的 app 装上就开，卸了才关。你的实例重建（panic、死循环）时，系统断掉所有连接：你记着的握手状态都没了，让对方重连。
- 两个 app 要同一个端口，后装的装不上。
- 日志：开端口、撤端口、每条连接来和走，各记一行（`[listen] echo 7343 connected 192.168.1.20`）。收发的内容不记。
- 不要权限的整屏 app 才能从卡上装、从开发机推（ADR 0034）。写了 `listen`、`mdns` 的不算：在控制台「装 app」里装，人看得到。
- 开发机上：`vibeplay run` 照清单真开端口，`QING_LISTEN_PORT` 换端口，几个仿真互不串。mDNS 只记日志，不发。
  连接上的事在每一帧开头交给你。`crates/full-echo` 是例子：收一行回一行，收到 `bye` 关掉。
- 单元测试里：`host::test::conn_event(id, Conn::Line(..))` 排一件事，`pump()` 送进 app；`conn_sent()`、`conn_closed()`、`mdns()` 看你做了什么。

### 不在前台也收连接，有事叫人

清单在 `listen` 之外再写 `background = true`（docs/adr/0042）。只有镜像里带的 app 能写：后装的写了装不上，
状态盘上的不算（开发者模式下算，给写 app 的人和验收用）。一台设备只给一个。

- 不在前台、叠着菜单层时，端口、连接、mDNS 都留着，连接上的事照常交给你。只有合盖才撤，开盖再开。
- 不在前台时一秒调两次 `qing_tick`，按键交 0，画面不上屏，声音不放。
- `host::call_person("Claude needs you", "Claude 要你")` 叫人：前台的游戏停下（和菜单层一样，存档还在），
  系统叠一层，写着你的名字和这句话，两个按钮「去看看」「接着玩」。「去看看」把你换到前台；B 或菜单键是接着玩。
  英文和中文各一句，界面是哪种用哪种，中文空着用英文。最多 60 个字。字是系统画的，你画不了这一层。
- 30 秒里最多叫一次。没写 `background`、合着盖、叫得太勤、text 空着回 false。你自己就在前台时不叠。
- 日志：`[call] echo accepts connections in the background`、`[call] echo paused skyfire`、`[call] the person opened echo`。那句话不记。
- 单元测试里：`host::test::called()` 看你叫了什么。

### 让人直接开你：摇杆

清单里写 `stick = "开着走"`（docs/adr/0021「人直接控制」）。人在手机端推摇杆，你收到 `Event::Stick { axes }`：
左 x、左 y、右 x、右 y，都在 -1 到 1，右和上是正。一秒十次左右。每个数是什么意思，你自己定。

- 不经过大脑和守门人，所以只给本地档的事用：走、转头这种。有后果的事还是做成能力。
- 四个都是 0 是松开了。等不到下一个也当松开：手机可能断了网。鸭子每个值只走 0.5 秒。
- 「全部停下」时人正推着，你收不到后面的值，直到人松手再推。你自己在 `Halt` 里停下。
- 系统一次驾驶写一行日志（开了几秒），不过守门人（docs/adr/0022），你不用记。

### 打电话：系统转声音，你管信令

清单里写 `call = true`（docs/adr/0019）。声音是 16 kHz、单声道、16 位，一帧 20 ms，走 WebSocket 的二进制消息，
系统在连接和喇叭、麦克风之间转（消掉回声），你看不到。你只管文字消息（信令），格式你和你的服务端约定。

- 打出去、接起来：人点了你的按钮，在处理这个 `Event::Action` 时调 `host::call_start(url, token, who)`。
  系统连 `url`（口令放 `Authorization: Bearer`），叮一声，开麦。之后来 `Event::Call { id, state }`：
  `Open`（连上了）、`Text(t)`（服务端来的文字）、`End(why)`（结束了）。文字用 `host::call_send(id, t)` 发，挂断是 `host::call_stop(id)`。
  别的时候、已经有一通在打或在录一段话，`call_start` 回 0。
- 等来电：`host::call_listen(url, token)`。系统替你一直连着，只传文字，断了自己重连。来的文字是 `id` 为 0 的 `Event::Call`。
  来电时推一张急卡，带「接听」「不接」；人点「接听」你再 `call_start`。「不接」用 `call_send(0, …)` 告诉服务端，不用开麦。
- 通话时系统管：点旋钮、按 C 是挂断（连接正常关，code 1000）；静音开关只停麦克风；大脑不听；最长一小时。
  每通记一行账：你给的 `who`、通了几秒。

### 结果：卡 + 念出来的话

`tools/call` 返回：

```json
{
  "content": [{ "type": "text", "text": "今天 3 个安排" }],
  "structuredContent": {
    "result":  { "events": [ … ] },              // 给模型看的原始结果
    "summary": "查了今天的日程：3 个安排",          // 写进日志的一句话，「最近做过」里也是它
    "effect":  "none",                            // none | reversible | permanent：留下什么痕迹
    "card": {
      "kind": "list", "title": "今天",
      "items": [ { "primary": "10:00 产品周会", "secondary": "会议室 A" }, … ],
      "spoken": "今天三个安排：十点产品周会，下午两点和小明，六点接孩子。"
    }
  }
}
```

- `card.kind`：`text` / `list` / `kv` / `image` / `progress` / `notice`。字段见 FACE.md。**不能发 `ask`**，发了会被丢掉。
- `card.actions`（可选，最多三个）：`[{ "key": "snooze", "label": "再提醒我" }]`。系统画成统一的按钮；人点了、或者**念出标签**，
  你收到的是 `notifications/qing/event { kind: "action", key, card }`——动作名，不是坐标。这是 app 唯一的输入方式。
- `card.ref`（可选）：你给这张卡起的记号（提醒的 id）。动作回来时带在 `card` 里，你就知道人点的是哪张。
- `list` 卡的条目可以带 `key`：带了就能点，屏上点、手机上点、嘴上念条目的字都行。你收到 `{ kind: "action", key: "item", item: <那个 key>, card }`。
- `card.pin: true`：常驻卡。不进卡流，钉在家上，同一个 app 的新一张顶掉旧的（带 `ref` 的按 `ref` 顶，一个 app 能钉几张）。照片、今天的安排用它。不受每小时上限管。
- `card.urgent: true`：到点的事。免打扰、人正在说话都不攒，现在就放。静音时还是只画不念。吃药、开会的提醒用它；别的别用。
- `card.spoken` 是要念出来的：**数字和时间用汉字**，不用符号、不列清单。模型会照念或者精简。
- `card.sound`（可选）：念 `spoken` 用的声音，`{ "mime": "audio/wav", "data": <base64> }`（qapp：`.with_sound("audio/wav", &bytes)`）。
  **合成不是系统的事**：你自己合成（设备上调你的语音服务，或者你的服务端提前合成好、同步时下下来），系统只放。
  没带就只有文字。16 kHz 单声道 16 位的 WAV 最省。家庭时光屏的做法：子女端设提醒时合成一次，设备同步时和照片一起下。
- `from` 不用写，系统盖上你的名字（`Card::text` 这些构造函数也不要它）。
- 没有卡也行（本地动作：灯调了，闪一下就够了）。
- 要人确认的能力（`remote`、`irreversible`），系统问人之前先调 `qing/check`（params：`{ name, args }`）。
  现在做不了就回 `{ why }`，系统直接把为什么告诉人，不让人白按一次确认键；能做回 `{}`。不实现就当能做（qapp：`fn check`）。
- `result._private`（可选）：一串不该出设备的值，比如地址、电话：`"_private": ["杭州市西湖区文三路 90 号"]`。
  系统不把这个字段给模型；这些值发去局域网、云上的模型之前替成 `<私事>`（结果、卡里的都替），本机的模型看得到原文。
  屏上的卡照样画原文。少于四个字的不收：「妈妈」这种词替掉了话就没法懂。日程 app 把会议地点标成私事。

### 简报

`briefing: true` 的能力，人早上说"早上好"时系统会不带参数调一次，把卡的 `spoken` 接在问候后面念。
天气、今天的安排是典型。别把不该每天念的声明成简报。

### 订阅事件、主动推卡

清单里 `events` 写的事件会以通知的形式进你的 app：

```json
{ "jsonrpc": "2.0", "method": "notifications/qing/event", "params": { "kind": "tick", "at": "2026-10-05T09:50:00+08:00" } }
```

你想主动给人看一样东西（开会前十分钟）就反向发一条通知：

```json
{ "jsonrpc": "2.0", "method": "notifications/qing/card", "params": { "kind": "notice", "body": "十分钟后产品周会", "spoken": "十分钟后产品周会。" } }
```

系统决定什么时候、要不要给人看：静音时只画不念；一个 app 一小时超过 `pushes_per_hour` 张，超出的只画不念（没写是 6；提醒类的 app 写大一点）。
免打扰时段和人说话的时候先攒着，过了一起放。常驻卡（`pin`）不算在上限里。
时间用 `host::local_now()`，是设备的本地时间（`[device] timezone`）；tick 的 `at` 也是本地时间。wasm 里没有钟，`chrono::Local::now()` 不对。
主动推的卡**不能**要人拿主意——要人拿主意的事走能力和守门人。

### 自己的页（ADR 0062）

卡的形状是系统定的。想要一整屏自己排，登记**页**。一页有一个地址：页的名字加参数（`reader?book=12`）。
系统记着前台的地址，向你要这一页。你必须在任何时候都能交出任何一个地址的页：只看地址和你存着的数据，不记「上次显示的是什么」。

```rust
qapp::main!(|app| {
    app.add(Chapter);                      // 能力照常登记
    app.entry(|| if signed_in() { "shelf".into() } else { "login".into() });   // 人从家进来去哪一页
    app.page("shelf", |_| Page::new("", "书架", Node::covers(books()).unit("本")));
    app.page("reader", |a| {
        let book = a.get("book").unwrap_or_default();
        Page::new("", &title_of(book), Node::col(vec![
            Node::long_text(chapter_id(book), paras(book), para, ch)
                .titled(chapter_title(book))
                .edges(None, Some(Do::call("weread.chapter", json!({ "book": book, "to": "next" })))),
        ]))
        .with_parent("shelf")              // 上一层：系统在页头画「回」，人点了去这个地址，不问你
        .bare()                            // 不要系统栏：内容占满屏
        .hand(vec![Node::link("目录", format!("toc?book={book}"))])   // 交给系统的按钮：放在出口引出的层里
        .with_spoken("《朝花夕拾》，读了 37%。")
    });
});
```

- **怎么走。** 你不画「回」和「回家」，系统画在页头里。跳转只有一个动作：去某一页。
  你能主动说两件事：`qapp::changed("shelf")`（这一页变了，框架再交一次）和 `qapp::go("shelf")`（去自己的某一页，只在你在前台时管用）。
  去一页不改变任何东西；要改东西，调能力。
- **按钮只做两件事之一**：去某一页（`Node::link("目录", "toc?book=12")`），或调一个能力（`Node::action("换一个新码", "weread.login", json!({}))`）。
  人点按钮和 agent 调这个能力走同一份代码。人自己点的，守门人不问，日志记一行。没有 `on_action`。
  只在某一页上说得通的能力写 `ToolSpec::on_page("reader")`：agent 只在这一页在前台时看得到它。
- **页的状态。** 正常、在等、出错。你只报：`Page::waiting("书架", "在取书架。")`、`Page::failed("书架", "没取到书架\n设备没有连上网。")`，
  或给有内容的页 `.with_state(...)`。系统画，出错时系统给「再试」（再向你要一次这一页）。你不画「稍等」。
- **放不下归控件。** 清单（`Node::list` 一条一行，`Node::covers` 一格一张图）和长文字（`Node::long_text`）自己处理放不下。
  你交全部内容，不分屏，不知道一屏放几条。长文字每翻一屏给你一个 `Event::Position`：第几段的第几个字。原样存，交页时原样写回。
- **图。** `Node::image_file("cover-12.jpg", "封面")` 是你数据里的一个文件；`Node::image_bytes("image/png", &png, "登录的二维码")` 直接带字节。第二个参数是这张图的旁白。
- 别的节点：`col`、`row`、`text`、`choice`、`item`、`group`、`fill`、`icon`、`tag`、`progress`、`switch`、`divider`。
  图标只能选名字（`Icon`）。字号（`Size`）和颜色（`Tone`）只能选名字。页里没有坐标、像素、字号的数字。
- **任务表**（ADR 0067）：一件正在做的、分很多项的事（扫描、升级、同步）。
  `Node::run(rows).stages(&["找设备", "看端口", "细看"], 1, 0.62).counts(vec![Count::new(23, "台设备"), Count::new(1, "严重").tone(Tone::Red)])`。
  一行是 `RunRow::new("群晖 NAS").sub("445 5000").note("看端口 54/90").state(RunState::Doing)`；状态有等着、正在做、做完了、有问题。
  行放不下能拖着滚；没人碰时跟着正在做的那一行。每次有变化说 `qapp::changed`，交整页（一秒一次够了）。
- **缺控件时停下来提**，不拿别的东西拼（ADR 0062 第 14 条）。
- **输入框**（ADR 0062 第 27 条）：`Node::input("q").label("书名或作者").hint("…")`，种类用 `.kind(InputKind::Number | Password)`。
  人点它，系统出键盘。打的字留在页上，app 不收事件。这一页上的按钮调能力时，系统把每个输入框的值当参数带过去，参数名是输入框的名字。按钮自己写了的参数不盖。
  密码在屏上是圆点，不进旁白。能力的预览（`preview`）里不要写密码那个参数：预览进日志。
  键盘现在只有字母、数字、符号，不能打中文。
- `spoken` 是旁白，必须写：一句完整的话，单独听得懂。
- 本机测试：`host::test::page_at("reader?book=12")` 像系统那样要一页，`host::test::call("weread.chapter", json!({...}))` 像人点了按钮，
  `host::test::event(json!({"kind":"position", ...}))` 送一个事件，`host::test::went()` 看你说过去哪。

旧的写法（`host::page(Page::new("today", …))`，按钮带 `key`，收 `action`）还能跑。新写的 app 不用。

### 存数据

app 自己的数据按名字存字节：`host::data_write("state.json", &bytes)`、`data_read`、`data_list`、`data_delete`。
设备上在状态盘的 `/var/qing/data/<name>/`，只有这个 app 看得到，升级不丢，卸了 app 也留着。名字是一个文件名：没有斜杠，不以 `.` 开头。
写是整个换掉的：先写临时文件再换名，拔电不会留下半个。清单 app（`apps/list`）是例子：一个 JSON 文件。
- **不用了的要删。** 按版本存的东西（照片、声音）换一次留一份，状态盘会满。家庭时光屏每次同步后用 `data_list` 找出计划里没有了的删掉。
- **格式只加字段，不改、不删。** 新字段写 `#[serde(default)]`。不然升级后读不出旧数据，`unwrap_or_default()` 会把它当空的丢掉。
- `timers.qapp.json` 归 qapp（定时的账），别用这个名字。
- `in-` 开头的名字归控制台：人从控制台传给你的文件（`POST /api/apps/file`，网页上是 app 列表里的「传文件」）放成 `in-<文件名>`（ADR 0028、0061）。
  - 清单里写 `files = ["epub", "txt"]` 才收，只收写了的那几种。没写的 app 在控制台上没有「传文件」，直接调接口也不收。
  - 文件名照人给的原样，可以是中文，最长 200 字节。别把它当成只有字母数字。
  - 文件到齐了你收到事件 `{kind: "file", name: "in-<文件名>", size}`（用 `app.on_event` 收），`name` 直接给 `data_read`。
    app 没在跑时传不进来；但别只靠事件：起来的时候用 `data_list` 把 `in-` 开头的都看一遍，上次没处理完的在那里。
  - 一个文件最大 512 MB，状态盘放不下的在收之前就回掉。`data_read` 是把整个文件读进你的内存，大文件要算一下 `memory_mb` 够不够。
  - 用不用、先查什么，你定。用完不留的要自己 `data_delete`。

跟着 app 装来的文件放在 app 目录的 `assets/` 下，`host::asset_read("名字")` 读，只读（ADR 0028）。镜像带 `.toml`、`.png`、`.jpg`、`.onnx`。

### 几个 app 都对得上一句话

"牛奶买到了"既对得上清单的 `买 {item}`，也对得上它的 `{item} 买到 了`。系统取**字面最多**的那条（后者），一样多才按声明顺序。
所以句式尽量写长、写具体；`买 {item}` 这种短的只当兜底。

## 用 `qapp` 框架写（Rust）

```rust
use qapp::prelude::*;

struct List;

impl Capability for List {
    fn spec(&self) -> ToolSpec {
        ToolSpec::new("agenda.list", "联网查日程", json!({ "type": "object", "properties": { "day": { "type": "string" } } }))
            .risk(Risk::Remote)
            .preview("联网查日程")
            .intent_with("今天 有什么 安排", json!({ "day": "今天" }))
            .setting(SettingSpec::secret("QING_CALENDAR_URL", "日历地址", "iCal 私密链接"))
            .briefing()
    }
    fn call(&self, args: Value) -> Result<Outcome> {
        let url = host::setting("QING_CALENDAR_URL").ok_or_else(|| anyhow!("没配日历地址"))?;   // 上面声明过，才读得到
        let events = parse(&host::http_get(&url)?, host::local_now());
        let card = Card::list("今天", items(&events), spoken(&events));
        Ok(Outcome::with_card(json!({ "events": events }), format!("查了今天的日程：{} 个安排", events.len()), Effect::None, card))
    }
}

qapp::main!(|app| {
    app.add(List);
    // 订阅的事件：app.on(|ev| match ev { Event::Tick { .. } => …, Event::Action { key, item, card } => …, _ => {} })
    // 要原始 JSON 的用 app.on_event(|v: &Value| …)
});
```

能力是同步的：一次 `call` 从头做到尾。wasm 里没有线程、没有钟、没有文件，要什么找 `host`：

| `host::` | 干什么 |
|---|---|
| `setting(key)` | 设置项：只认你声明过的 key。开发机上声明过的也看环境变量 |
| `http(method, url, headers, body)` / `http_get` / `http_json` / `http_post_json` | 联网，同步：等的时候你的 app 收不到别的（人点的按钮排在后面）。清单里要了 `network` 才通，走底座自己的 DNS，二十秒超时 |
| `http_start(method, url, headers, body, tag)` | 联网，异步：马上回，做完给你一个 `Event::Http { tag, result }`。tick 里同步一堆东西的用它 |
| `data_read(key)` / `data_write(key, bytes)` / `data_list()` / `data_delete(key)` | 自己的数据，按名字存一段字节 |
| `asset_read(name)` | 跟着 app 装来的文件（app 目录 `assets/` 下的），只读 |
| `now()` / `local_now()` | 现在：Unix 秒和时区偏移 / 设备时区的本地时间。别用 `chrono::Local::now()` |
| `after(secs, tag)` / `cancel(tag)` | 过几秒给我一个 `Event::Timer { tag }`。记在数据里：重启之后接着等，过了点的起来就给。同一个 tag 只留最后一个 |
| `record_start(tag)` / `record_stop(id, send)` | 录一段话，录完给你一个 `Event::Recorded { tag, result }`。清单要了 `mic`、人点了你的按钮才通 |
| `call_start(url, token, who)` / `call_send(id, text)` / `call_stop(id)` / `call_listen(url, token)` | 打电话、等来电，事件是 `Event::Call { id, state }`。清单要了 `call`；开始打要人点你的按钮 |
| `net_info()` / `arp_table()` / `udp_exchange(to, data, wait_ms, tag)` / `tcp_probe(to, timeout_ms, tag)` / `tcp_exchange(to, tls, steps, timeout_ms, tag)` / `http_start_lan(…)` | 探本网段：本网段是什么、ARP 表、收发 UDP、看端口开没开、连上收发几步。只连本网段的私有地址。事件是 `Event::Probe { id, tag, op, result }`。清单要了 `lan_probe`（docs/adr/0064） |
| `wifi_scan(bands, tag)` / `wifi_link()` / `wifi_survey()` / `lan_speed(to, mode, secs, tag)` | 看附近的 Wi‑Fi：扫一遍（事件里每个热点带信息元素原样）、设备自己连着哪台、每个信道多忙。测设备到本网段测速服务的下行、上行、延迟。扫描和测速的事件也是 `Event::Probe`。清单要了 `lan_probe`（docs/adr/0078） |
| `push(card)` | 主动给人看一张卡。系统按节奏放；常驻的 `card.pinned()` |
| `log(text)` | 一行日志，前面带你的名字 |
| `watch(&json)` | 交一份现况（最长 16 KB）。系统只留最新的一份，控制台 `GET /api/watch?app=<名字>` 原样给人看。控制回路一秒交几次，调参的时候对着看 |
| `name()` | 清单里的 name。一个模块装成几个 app 时靠它分 |

卡的构造：`Card::text / list / kv / notice / image / progress`，`.with_title()` 标题（要人的大卡上是强调色的一行小字，正文第一行是大字，后面的行是说明），`.with_actions()` 加按钮，`.with_ref()` 记号，`.pinned()` 常驻，`.urgent()` 不攒。
`ListItem::new("买牛奶").key("milk")` 是能点的条目；`.badge("待提醒")` 右边一个小标，`.done()` 是做完了的（打勾、绿色）。
`.tone(Tone::Red)` 是等级色（ADR 0067）：角标画成那个颜色的小标签。红、橙、黄、绿只用来说多要紧，角标上要有字。整张卡的等级色写 `Card::with_tone`：版面的大字画成那个颜色。
条目开头写「08:30  」这样的钟点，人点开清单看整页时，钟点单独画一列，`secondary` 画成小胶囊（谁）。
`.section("明天 10月13日 星期二")` 说这条属于哪一段：段名变了，整页上画一行小字再起一个框；没有段的条目在第一框。
清单卡的按钮（`with_actions`）只在点开的整页底下画，版面里的清单不画它们。`qapp::spoken` 里有把数字念成汉字的工具（`cn_num`、`clock`、`duration`）。
状态放 `static Mutex<…>` 里：模块起来之后一直在，直到关机或这次调用出错被重装。要留住的用 `data_write`。

**什么时候用异步联网。** 能力被调用时，人在等结果，同步的 `http` 就好。tick 里的活（同步、拉照片）人没在等，
用 `http_start`：发出去就返回，结果作为事件回来。不然一次同步十几秒，这期间人点按钮没反应。家庭时光屏两种都有：
`family.sync` 当场下完（`do_sync`），tick 里只发请求（`start_sync`），回来的在 `on_http` 里落地。

## 从零开始

```sh
cargo run --bin qing -- app new shopping     # 起一个 apps/shopping/：清单、Cargo.toml、一个会打招呼的能力
```

然后照它打印的四步：加进 workspace、`scripts/build-apps.sh`、`app check`、`--app` 跑起来说「打个招呼」。

## 本地调试

```sh
scripts/build-apps.sh             # 所有 app：编成 wasm32，再编成本机码放进各自的 bin/
qing app check apps/agenda        # 读清单、装上它、要 tools/list，检查声明：意图句式、设置项、预览模板、风险档
qing --app apps/agenda            # 开发机上装这一个 app，终端里直接跟它说话（要样板的话 --app apps/samples/light 这样一个个加）
QING_CALENDAR_URL=… qing --app apps/agenda   # 开发机上 host::setting 读得到运行时的环境变量
scripts/build-apps.sh apps/agenda # 只编这一个，快
cargo test -p agenda              # 能力的单元测试在本机跑：host 的函数有本机的替身（数据在内存里）
```

本机测要网的逻辑：`host::test::set_http(|req| …)` 装一个假的联网（按 `req["url"]` 回 `host::Response`），
`http` 和 `http_start` 都走它；`http_start` 的结果攒着，`host::test::pump()` 送进 app；`host::test::reset()` 清掉数据。
例子在家庭时光屏的 app（family-moments 仓库的 `display/app/src/lib.rs`）的 `tick_sync_runs_on_http_events`。
录音：`host::test::recording()` 看在录的那段，`host::test::finish_record(Ok(wav))` 让它录完（`pump()` 送进 app），`host::test::stops()` 看 app 调过的 `record_stop`。

`check` 会把每个能力的声明打成一张表：名字不带前缀、意图句式写错、预览里引用了不存在的参数、不可逆没有预览、
设置项的 kind 不对、简报能力有必填参数，都会红。

## 装到设备上

出厂的 app 在 `/apps/<name>/`（只读），后装的在 `/var/qing/apps/<name>/`（状态盘）。系统开机扫这两个目录，同名的后装的盖过出厂的。

```sh
scripts/build-apps.sh x86_64-unknown-linux-musl   # 给设备编本机码（板子是 aarch64-unknown-linux-musl）
qing app pack apps/list                     # 打成 list-0.2.0.tar.gz（清单 + bin/list.cwasm）
qing app install family-0.1.0.tar.gz        # 设备上的命令行：校验清单、拷进去、下次开机起（目录也行）
```

后装的 app 只用包里的 `.wasm`（2026-12-13 起，ADR 0034 第 9 条）。包里的 `.cwasm` 在装的时候删掉，设备第一次起它时从 `.wasm` 编，放在 app 目录的 `.native/` 里。
所以包里一定要有 `.wasm`，command 要是包里的 `bin/<名字>.cwasm`。没有 `.wasm` 的包装不上。包里也不能有符号链接。
`.wasm` 不能超过 32 MB，包解开不能超过 128 MB。
`.cwasm` 和 wasmtime 的版本绑在一起。运行时升级换了 wasmtime，旁边有 `.wasm` 的 app 开机自己重编，不用重新打包。

人用的路在控制台「app」：填包的网址，系统拿下来、解开、把清单给人看（要不要网、收哪些事件、带不带人格），
人点「装上」才装。装完立刻起：能力和人格当场登记，不用重启。卸也是立刻停。出厂的卸不掉。屏上的「设置 → app」能看、能卸。
签名、商店，格式不变，之后做。

## 和运行时的约定（ABI）

模块导出 `memory`、`qinit()`、`qing_alloc(len)`、`qing_free(ptr, len)`、`qing_call(ptr, len) -> u64`
（高 32 位回复地址，低 32 位长度）。来回都是 JSON：`{"method", "params"}` 进，`{"result"}` 或 `{"error"}` 出，
方法名和 MCP 一样（`tools/list`、`tools/call`、`qing/check`、`notifications/qing/event`）。
导入在 `qing` 模块里：`log`、`push`、`sound`、`sound_stop`、`asset_read`、`data_read`、`data_write`、`data_list`、`data_delete`、`now`、`tz_offset`、`http`、`http_start`、
`setting`、`location`、`name`、`after`、`record_start`、`record_stop`、`call_start`、`call_send`、`call_stop`、`call_listen`、
`mcu_send`、`mcu_recv`、`body_task`、`body_target`、`body_recv`、`lan_send`、`lan_recv`、`conn_send`、`conn_close`、`mdns_set`、`random`、`call_person`、`net_info`、`arp_table`、`udp_exchange`、`tcp_probe`、`tcp_exchange`、`wifi_scan`、`wifi_link`、`wifi_survey`、`lan_speed`，签名见 qingos-sdk 的 `qapp/src/lib.rs` 和 `docs/ABI.md`。
整屏页的几个在同一个模块里：`frame(pixels, palette) -> i32`、`frame565(pixels) -> i32`（清单写了 `frame = "640x480"`）、`buttons() -> u32`、`tone(channel, hz, ms, volume) -> i32`、`tone_wav(ptr, len) -> i32`，
签名和位图见 `crates/qmcp/src/full.rs`。请求是运行时用 `qing_alloc` 放进去的，`qing_call` 用完自己释放。
异步联网的结果和定时一样，走 `notifications/qing/event`（`{kind: "http", id, tag, status, headers, body_b64}` 或 `{…, error}`）。
联网的回复里有响应头：`headers` 是 `[[名字, 值], …]`，同名的头各占一项。qapp 的 `Response` 还不带它，要读响应头的 app 直接用导入函数（vibepaper 仓库的 `apps/weread/src/net.rs` 是例子）。
录音也是（`{kind: "recorded", id, tag, wav_b64}` 或 `{…, error}`），通话也是（`{kind: "call", id, state: "open" | "text" | "end", text?, why?}`）。
清单写了 `rate_hz` 的，运行时按频率调模块导出的 `qing_tick()`。「全部停下」是 `{kind: "halt"}`。
摇杆是 `{kind: "stick", axes: [左x, 左y, 右x, 右y]}`。
人传来一个文件是 `{kind: "file", name, size}`（清单写了 `files`，docs/adr/0061）。
连进来的连接是 `{kind: "conn", id, what: "open" | "line" | "close", peer?, text?}`。
`qapp::main!` 把这些都接好，自己写 app 不用碰。

## 不用 Rust：直接说 MCP（外来 app）

任何语言都行，协议就是 MCP over stdio（JSON-RPC 一行一条），加三样 QingOS 自己的。
这种 app 是一个进程：独立 Linux 用户，cgroup 限内存，不要网络就没有网卡。
它直接调内核，隔离比 wasm 弱：设备上只在开发者模式下起（docs/adr/0010），开发机上照常能起。它只拿到清单和控制台给它的环境变量，
运行时自己的一个都不给；数据目录在环境变量 `QING_DATA_DIR`。一次请求三十秒不回就算失败。

1. `tools/list` 返回的每个工具带 `_meta.qing = { risk, preview, intents, settings, briefing }`。
2. `tools/call` 返回 `structuredContent = { result, summary, effect, card }`。
3. 要人确认的能力可以实现 `qing/check`（见上面「结果：卡 + 念出来的话」一节）。

通知：`notifications/qing/event`（系统→app：订阅的事件，和自己卡上的动作 `{ kind: "action", key }`）、`notifications/qing/card`（app→系统）。
别的 MCP 工具（没有 `_meta.qing` 的）也能装，系统按 `readOnlyHint` / `destructiveHint` 猜风险档，猜不出就当不可逆。

## 规矩，再说一遍

- 风险档往高了报。
- 不要试图画界面：卡就是你的全部界面。
- spoken 是给喇叭的：汉字数字，一两句。
- 设置项声明给系统，别自己存。
- 不要带 key、不要直连模型：要模型找系统要（模型服务，做了会写在这里）。
- 一个 app 一个名字，工具都带这个前缀；日志里记的、卡上写的都是它。
