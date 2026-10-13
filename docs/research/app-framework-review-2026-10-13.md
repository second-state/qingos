# app 开发框架评审（2026-10-13）

dragon 在板子到货前要一次评审：app 的框架和架构合不合理，开发者方便不方便，系统给 app 的东西够不够，有没有安全问题。
这份是只读评审。没改代码。每条都给文件和行号。

读了：docs/APP.md、docs/ARCHITECTURE.md、ADR 0003 / 0006 / 0008、crates/qapp、crates/qtypes、crates/qmcp（wasm.rs、client.rs、apps.rs、isolate.rs）、
qcore 的 capability.rs / guard.rs / config.rs / mind.rs 的推卡段、qconsole 的设置段、qdevice 的 appcmd.rs、apps/list、apps/family、apps/qcaps、
docs/research/first-app-2026-10-08.md 和 wasm-apps-2026-10-09.md。

## 一、结论

框架的方向对：app 只声明和返回数据，不画、不问人、不碰硬件。一个清单 app 两百行写完，一个家庭时光屏九百行写完。这说明框架够薄。

但有四件事要在第一个外来 app 出现前改。按严重程度排：

| # | 问题 | 严重度 | 在哪 |
|---|---|---|---|
| S1 | app 能读运行时进程的全部环境变量，包括别的 app 的 secret | 高 | wasm.rs `setting`，isolate.rs 传 `QING_*` |
| S2 | wasm app 的一次调用没有超时，也没有 CPU 上限。一个死循环让大脑永远等 | 高 | client.rs `request` 的 Wasm 分支，wasm.rs `engine()` |
| S3 | 能力名前缀运行时不查。后装的 app 可以登记 `family.sync` 或 `qing.xxx` 顶掉别人 | 高 | capability.rs `Registry::add`，apps.rs 装包不查 |
| A1 | app 自己联网的动作不进账本。守门人管不到，账本也看不到 | 架构缺口 | wasm.rs `http` |

其余是开发者方便度和缺的功能，见第三、四节。

## 二、安全

### S1：设置项读到整个进程的环境变量

`host::setting(key)` 在运行时这头先查这个 app 的 `env`，查不到就 `std::env::var(key)`（crates/qmcp/src/wasm.rs，`"setting"` 那个 `func_wrap`）。
运行时进程的环境里有什么，app 就能读什么。

- 开发机：talk.sh 把 `.env` 全部装进环境。任何 app 调 `host::setting("QING_MODEL_KEY")` 就拿到模型 key，`QING_MESSAGE_URL`、`QING_CALENDAR_URL` 同理。
- 设备：模型 key 在 `/var/qing/model.key`，Wi‑Fi 口令在 `/var/qing/wifi.key`，这两样不在环境里。但 QEMU 测试钩子 `qing.wifi_psk=` 会 `set_var`（crates/qdevice/src/main.rs:110），
  控制台给没登记的进程存设置时也 `set_var`（crates/qconsole/src/lib.rs:714）。
- 进程 app 更宽：isolate.rs 把所有 `QING_*` 原样传给每个进程（crates/qmcp/src/isolate.rs，`std::env::vars().filter(...)`）。

app 的 `network = true` 加上这一条，等于能把别的 app 的 secret 发出去。

改法：`setting` 只认两处。一是清单和控制台给这个 app 的 `env`；二是这个 app 在 `tools/list` 里声明过的 `settings` 的 key。
别的 key 一律回空。进程 app 同样只传声明过的。开发机上 talk.sh 的环境变量照样走 `cap.<app>.<KEY>` 那条路，不走全局。

### S2：wasm 调用没有超时，没有 CPU 上限

进程 app 的请求有 30 秒超时（client.rs `request` 的 Process 分支）。wasm 分支是 `spawn_blocking(...).await?`，没有超时。
wasm 引擎用 `Config::new()` 默认值，没开 `epoch_interruption`，也没有 fuel（wasm.rs `engine()`）。

后果：一个 app 在 `call` 里死循环，或者一个 tick 里同步卡住，这个 app 的 Mutex 永远不放。
大脑的工具循环等这次调用，永远等。tick 转发的任务也等。人说什么都没回应。只能重启。

改法：引擎开 `epoch_interruption`，运行时每秒 `increment_epoch`；每次 `request` 设 deadline（比如 30 秒），超时 trap。
trap 之后这个实例要重建（见 S6）。

### S3：能力名的前缀只在 `app check` 查

`Registry::add` 按名字 `insert`，重名就覆盖（crates/qcore/src/capability.rs）。前缀只在 `qing app check` 里警告（crates/qdevice/src/appcmd.rs）。
装包（qcore/apps.rs `stage_*`、`commit`）和开机登记（qmcp/apps.rs `start`）都不查。

后果：

- 后装的 app 登记一个 `family.tell`，就顶掉家庭时光屏的那个。人格「家庭助手」的白名单是 `family.*`，它调的就是冒牌的。
- 登记 `qing.remember` 这种名字，守门人对所有 agent 放行（crates/qcore/src/guard.rs:97，`tool.starts_with("qing.")`）。

改法：`McpProcess::tools()` 拿回清单时，名字不是 `<app>.` 开头的直接丢掉并打日志。`Registry::add` 遇到已有的名字且来自不同 app 时拒绝。

### S6：app 崩一次就死到重启

qapp 把 app 放在 `static APP: Mutex<Option<App>>` 里（crates/qapp/src/lib.rs）。能力的 `call` 里 panic，wasm32 上是 trap，锁不会释放。
下一次 `APP.lock()` 在单线程 std 里直接 panic。所以一次 panic 之后，这个 app 每次调用都失败。
运行时这头 `request` 只把错误往上报，不重建实例；进程 app 退出也没有拉起（qmcp 里没有 restart 逻辑）。

改法：运行时收到 trap 就重新 `load` 一次（实例很便宜，0.9 ms）。app 的内存状态会丢，所以 APP.md 要写明：跨调用的状态要 `data_write`。

### 其余

- **`http` 不限目标**。要网的 app 能打 `127.0.0.1` 的控制台和局域网里任何地址。控制台有配对口令，所以只是中低。记一笔，等 A1 的账本一起看。
- **常驻卡没有每小时上限**，但 qscreen 留的张数有上限（crates/qscreen/src/lib.rs:635）。够了。
- **数据目录的 key** 查了 `/` 和 `..`（wasm.rs `data_path`）。够了。
- wasm app 的 host 函数以运行时的身份（root）读写文件。路径都是运行时算的，app 只给 key，可以接受。

## 三、架构

### A1：app 主动出门的事不记账

ARCHITECTURE.md「人和 agent 都是 app 的调用方」一节写：守门人只管 agent 发起的动作，app 自己联网、自己推卡靠两样约束，前提是 app 被动。
家庭时光屏已经不被动：每分钟 tick 里拉计划、回传结果、下照片（apps/family/src/lib.rs `do_sync`）。这些 POST 不经守门人，账本上没有一行。

守门人管行动权的说法还成立，因为 app 的出门动作都是清单里 `network = true` 换来的，人装的时候点过头。
但「记账」这一条断了：人在账本里看不到这台设备今天往外发了什么。

建法：`http` 这个 host 函数每次调用记一行账（app 名、方法、主机名，不记路径和正文）。不问人，只记。
这和「风险档决定问不问」是两回事：问不问归守门人，记不记归账本。

### A2：同步模型 + 一把锁

一个 wasm app 一个实例、一把 Mutex。tick、动作、能力调用、定时都排这一把锁。
家庭时光屏的 tick 里做同步：几次 `http`，每次最长 20 秒。这段时间里人点「已完成」，动作要等同步完。老人点了没反应，会再点。

这不是 bug，是模型的限制：wasm 里没有线程，`http` 是同步的。两条路：

1. 运行时给异步网络：`http_start(req) -> id`，回来时以事件 `{kind: "http", id, status, body}` 进 `on_event`。app 的 tick 立刻返回。
2. 不改运行时，APP.md 写明「同步要拆小，一次 tick 只做一件事」。

推荐 1。desk 设备上响应是第一位的。

### A3：文档和代码的差

- APP.md 清单示例还写 `command = "bin/agenda"`、「系统起它，MCP 挂在 stdio」、「进程名」。实际是 `.cwasm`。
- ARCHITECTURE.md 的分层图和「进程模型」一节还写「能力：各自一个进程、独立 Linux 用户」。wasm 之后不是了。
- CONTEXT.md 的「wasm app」「app 进程」两条是对的。

这两份要按 wasm 改一遍。第一个外来开发者读到的是文档，不是代码。

### 对的地方

- 卡不是像素，版面是数据（ADR 0008）。app 做不了界面，所以做不坏界面。
- 风险档自报 + 要网的 app 没有本地档（client.rs `risk_of`）。清单的 `network` 是唯一客观信号，用对了。
- 能力声明在代码里，清单只管身份和权限。不会两处不一致。
- ABI 够小：四个导出、十个导入、来回 JSON。换一种语言写 wasm app 也能照着做。

## 四、开发者方便度

### 好的

- `qing app new` → `build-apps.sh` → `app check` → `--app` 四步能跑起来。`app check` 把意图、预览、设置项的错一次报完。
- `qapp::prelude::*` 一行引全。`Capability` 只要两个函数。
- 本机 `cargo test` 能测能力：host 的数据在内存里。
- first-app 那次记的 14 个问题当天都改了。

### 要改的

| # | 问题 | 在哪 | 建议 |
|---|---|---|---|
| D1 | 每次调用漏内存：`qing_call` 读完请求不释放，运行时只 `free` 回复 | qapp lib.rs `main!`；wasm.rs `request` | `qing_call` 里 `Vec::from_raw_parts` 接管请求。家庭时光屏每分钟一个 tick，一年五十万次 |
| D2 | 没有 `data_list` / `data_delete` | qapp host | 家庭时光屏按「名字@版本」存照片和声音，换图后旧的永远留着，状态盘会满。加这两个 host 函数 |
| D3 | 本机测不了要网的逻辑：`host::http` 在 native 下直接报错 | qapp host `http` | native 下给一个 `host::test::set_http(Fn)`，测试里装假服务端。家庭时光屏的 `do_sync` 现在只能在 QEMU 里验 |
| D4 | 事件没类型：app 自己 `ev["kind"]`、`ev["key"]` | qapp `on_event` | 给 `enum Event { Tick, Action { key, item, card }, Timer { tag }, Near, Mute, Notice }`，`Value` 的版本留着 |
| D5 | `Card::text("list", ...)` 第一个参数要写 app 名，系统又盖掉 | qtypes card.rs | 去掉这个参数。两个 app 都写了自己的名字，纯粹多打字 |
| D6 | `after` 定时不跨重启，样板 timer 自己做了 `re_arm` | qcaps lib.rs | 这个模式进 qapp，或 APP.md 明写「定时要自己存」 |
| D7 | `build-apps.sh` 每次编全部 app | scripts | 加 `qing app build <目录>` 只编一个 |
| D8 | 数据格式变了只能 `unwrap_or_default` 丢掉 | list、family 都这样 | APP.md 写明：state 结构要 `#[serde(default)]`，字段只加不改 |
| D9 | `data_write` 不是原子写 | wasm.rs `data_write` | 写临时文件再 rename。desk 设备会被拔电 |

## 五、系统给 app 的东西够不够

app 能用的：声明能力、意图、设置项、简报、人格、版面；返回卡（六种）、动作、条目、记号、常驻、紧急、声音；主动推卡；数据读写；http；时间；定时；日志；四种事件；撤销。

对照「一个 app 想做的事」：

| 想做 | 现在 | 判断 |
|---|---|---|
| 存东西、删东西、列东西 | 只有读写 | 缺列举和删除（D2） |
| 联网不卡人 | 同步 http | 缺异步（A2） |
| 知道设置变了 | 每次调用读 `setting` | 够。设置项少 |
| 用模型 | 没有 | 按 ARCHITECTURE.md 等第一个要用的 app 出现再定。对 |
| 两个 app 互相调 | 没有 | 对。串联是 agent 的事，不是 app 的事 |
| 读距离、按键 | 只有 `near` 开关 | 对。键归守门人 |
| 录音 | 没有 | 对。麦克风不给 app |
| 知道自己被卸了 | 没有 | 低。确认 `uninstall` 删不删数据目录 |
| 看自己的账 | 没有 | 低 |

结论：app 能做的事，系统基本都给了。缺的两样（D2、A2）是家庭时光屏已经撞上的，不是猜的。

## 六、建议的顺序

到货前能做，都不用板子：

1. S1 设置项只认声明过的（半天）。
2. S2 epoch 超时 + S6 trap 后重建实例（一天）。
3. S3 前缀校验（两小时）。
4. D1 内存泄漏（半小时）。D2 列举和删除 + 家庭时光屏清旧照片（半天）。
5. A1 http 记账（半天）。
6. A2 异步 http（一到两天，家庭时光屏的 tick 要改）。
7. A3 文档按 wasm 改（半天）。D3 到 D9 顺手。

1 到 4 是安全和稳定，第一个外来 app 之前必须有。5 到 7 是架构完整，可以等板子到了之后。

## 七、10-13 改了什么

dragon 定：A1（app 联网记账）先不做，别的都做。按上面的顺序改完了。

| # | 改法 | 验 |
|---|---|---|
| S1 | wasm app 的 `setting` 只认清单和控制台给它的、它自己声明过的 key；`QING_MODEL*`、`QING_WIFI*` 声明了也不给。进程 app 不再继承运行时的 `QING_*`，音频进程只拿 `QING_VAD_THRESHOLD` | `runtime_secrets_are_never_given`；天气 app 补声明了两个接口地址，彩排靠它们指到假服务器 |
| S2 | 引擎开 epoch，一次调用自己算的时间最多 30 秒，等网络的秒数由 epoch 回调补回；大脑那头 60 秒不回就不等 | `runaway_call_is_cut_and_instance_rebuilt`：手拼的死循环模块，1 秒打断 |
| S3 | 能力名不是 `<app>.` 开头的，登记时丢掉；app 不能叫 qing；`app check` 照样报 | `tools_must_carry_the_app_prefix` |
| S6 | trap（超时、panic、内存超）之后实例重建，声明过的设置项带过去 | 同 S2 的测试：打断之后下一次照常回 |
| D1 | `qing_call` 接管请求的内存，用完释放 | 走 ABI 的测试都过 |
| D2 | `data_list`、`data_delete`；家庭时光屏同步后删掉计划里没有了的照片和声音 | `tick_sync_runs_on_http_events` |
| D3 | `host::test::set_http`、`pump`、`reset`、`pending`：本机测要网的逻辑 | 同上 |
| D4 | `qapp::Event` 和 `app.on(...)`；清单 app 改用它 | `event_parses_every_kind` |
| D5 | 卡的构造函数不要 `from`；系统代码用 `.with_from(...)` | 全仓库编过 |
| D6 | `host::after` 记在数据里，重启接着等，过了点起来就给；`host::cancel`。计时样板删了自己那一套 | `timers_are_remembered_until_fired` |
| D7 | `scripts/build-apps.sh apps/<名字>` 只编一个 | 手跑过 |
| D8 | APP.md 写了：格式只加字段、`#[serde(default)]` | 文档 |
| D9 | 数据先写临时文件再换名 | `write_atomic_leaves_no_tmp` |
| A2 | `host::http_start`，结果以 `Event::Http` 回来。家庭时光屏 tick 里的同步改用它；能力调用（同步一下、捎话）还是当场做 | `tick_sync_runs_on_http_events`；`apps/family/demo.sh` 一条线全通 |
| A3 | APP.md、ARCHITECTURE.md 按 wasm 改 | 语言检查干净 |

改的时候抓出一个原来就有的毛病：守门人等人按确认键时替大脑读总线，读到 app 的推卡就丢了。
家庭时光屏的到点提醒正好在这时来，就再也不响（app 记了「响过」）。原来 tick 里同步要等网络，碰巧躲过去；改成异步后露出来。
现在等按键时推卡攒着，按完放回总线（`cards_pushed_while_waiting_for_a_key_are_kept`）。

`.cwasm` 和引擎配置绑在一起：开了 epoch 之后旧的 `.cwasm` 读不进来，要重编（`scripts/build-apps.sh`）。
编本机码和装本机码现在用同一个 `qmcp::wasm::config()`。
