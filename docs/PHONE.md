# 手机端和设备之间的接口

手机端是产品里「QingOS 外面的部分」（docs/adr/0020）。它不在这个仓库里：iOS 的在私有仓库 second-state/vibeduck 的 `ios/`（ADR 0046）。这一页写设备给手机端的接口。
接口改了，先改这一页，再改两边。现在用到它的是小黄鸭的摇杆（docs/adr/0021「人直接控制」）和设置（docs/adr/0026）。

## 连上

- 手机和设备连同一个家里的 Wi‑Fi。设备的地址是 `http://qing.local/`（mDNS）。
- 热点上用不了：热点只在设备连不上 Wi‑Fi 时开，那头来的请求只给配网页。
- 没有 HTTPS。口令走明文，只在家里的网里用。

## 口令

- 每个请求带头 `X-Qing-Code: <控制台口令>`。口令是人在配网页上设的 4 到 8 位数字，和控制台网页的一样。
- 口令错了回 401。同一个地址连着错几次会锁一会儿，锁着时对的也不认；别的地址不受影响（ADR 0080）。
- 手机端存口令，不写进日志。

## 接口

| 方法和路径 | 做什么 |
|---|---|
| `GET /api/apps` | 装着的和在跑的 app。`stick` 不是空的，就能用摇杆开它，`stick` 是给人看的名字；`running` 是在不在跑；`version` 是 app 的版本（app.toml 里写的） |
| `POST /api/stick` | 推摇杆：`{"app":"duck","axes":[左x,左y,右x,右y]}` |
| `POST /api/call` | 直接调一个能力：`{"tool":"duck.tune","args":{…}}`，见下面「直接调能力」 |
| `POST /api/apps/file?app=duck&name=…` | 传一个文件给 app，请求体是文件本身，最大 8 MB。放进它的数据目录，叫 `in-<name>`（ADR 0028） |
| `POST /api/key` | 按一个键：`{"which":"A"}`，A、B、C。设备配了 `[console] keys` 才有，不然回 403 |
| `POST /api/halt` | 全部停下（body 是 `{}`） |
| `POST /api/resume` | 继续（body 是 `{}`） |
| `GET /api/events` | 事件流（`text/event-stream`）：`{"t":"halt"}`、`{"t":"resume"}` 这些 |
| `GET /api/state` | 设备现在怎么样。手机设置页的「系统」看 `device`（名字）、`version`（QingOS 的版本：版本号、那次提交的日期和短散列，比如 `0.1.0（2026-11-07 e8c12ca）`；带「改过」是工作区有没提交的改动）、`net`（网络）、`uptime_secs`（开了多久）、`slot`（系统在启动分区的哪个槽，a 或 b）。「部件」里系统那几张看 `sound_card`（声卡：`running` 音频进程在不在跑，`mic`、`speaker` 各是 `{"open","why"}`，没配是 `null`）和 `signal_dbm`（Wi‑Fi 信号，没连 Wi‑Fi 是 `null`） |
| `POST /api/ota` | 升级：`{"url":"…"}`，网址下面是 `scripts/ota-pack.sh` 出的包。要下几十 MB，做完才回（几分钟）：`{"ok":true,"message","slot"}` 或 `{"ok":false,"error"}`。写进另一个槽，重启后用新的；新的起不来自己退回。包要带签过的 `VERSION`；不在开发者模式下只装比镜像的 `[update] version` 新的，镜像没写版本的不装（ADR 0080 第 5 条） |
| `POST /api/reboot` | 重启设备（body 是 `{}`）。回了 `{"ok":true}` 就开始重启，连不上一会儿 |
| `GET /api/watch?app=duck` | 这个 app 最新交的现况：`{"app","age_ms","watch"}`。没交过回 404。手机端的设置页看它；开车那页一秒看一次 `watch.body.phase`，是 `Stuck`（爬不起来，等人扶）就提示 |
| `GET /api/setup`、`POST /api/setup` | 只在热点上：附近的 Wi‑Fi；交上 `{"ssid","psk","code"}` 去连家里的网（code 是新设的控制台口令） |

## 摇杆怎么发

- 四个数都在 -1 到 1，右和上是正。超出的设备夹到 ±1。
- 人按着摇杆时每 100 毫秒发一次，值没变也发。松手时发四个 0。
- 设备 0.5 秒没收到新值就停下。手机断了网，鸭子走不了多远。
- 2 秒没新值，或者发了四个 0，设备算这次驾驶完了，日志写一行。摇杆不过守门人（docs/adr/0022）。
- 全部停下打断正推着的这一次：后面发的不起作用。人松手（发了四个 0）再推，又能开，不用「继续」。
  手机端看到事件流里的 `halt`，让人知道停下了，等人松手。
- 回 404 是这个 app 没在跑。

小黄鸭怎么用这四个数：左边上下是前进后退，左右是横移；右边左右是转向。右边上下现在不用。
人开着的时候（推第一下到松手，或者 2 秒没新值），鸭子不做模型叫的动作，回一句「人正在用摇杆开」（ADR 0021 第 7 条）。
开发机上试：`../vibeduck/sim/stick.sh` 起仿真和运行时，用 curl 照上面发。

## 直接调能力

- 手机端的设置页用它（docs/adr/0026）。body 是 `{"tool":"能力名","args":{…}}`，args 不给算 `{}`。
- 设备交给大脑，大脑交给守门人：权限、问人、日志都照旧。日志里这一行是人自己做的。
- 回的是 `{"ok":true,"summary":"一句话","result":{…}}`，或者 `{"ok":false,"error":"为什么"}`。HTTP 都是 200；没给 tool 回 400。
- 要问人的（远端档第一次、不可逆档每次），请求一直等着，最多三分钟。问话卡从事件流来：
  `{"t":"card","card":{"kind":"ask","title","scope","options":[{"key":"A","label":"确认"},…]}}`。
  手机端弹出来，人点哪个就 `POST /api/key` 哪个。事件流里 `ring` 不再是 `needsyou`，就是问完了，收起来。
- 别处引出的问话（人对鸭子说话）也一样弹出来，一样按。
- 全部停下时不做，回「全部停下了：先「继续」」。
- 小黄鸭的设置用到的能力：`duck.status`、`duck.tune`、`duck.relax`、`duck.servos`、`duck.center`、`duck.servo_id`、
  `duck.gain`、`duck.gain_save`、`duck.protect`、`duck.servo_record`、`duck.play`（闲逛的开关）、`duck.skate`（轮滑模式）、`duck.policy`（换策略：传来的、原来的）。
  动作：`duck.sit`、`duck.stand`、`duck.roll`（翻跟头）、`duck.kick`（`side`）、`duck.pick`（叼东西）；校准：`duck.imu_cal`（`reset`）、`duck.range_cal`。
  叫声和唱歌：`duck.quack`、`duck.sing`（`song`、`part`、`at`）、`duck.hush`（别唱了）、`duck.choir`（一起唱的开关，`on`）、`duck.choir_call`（叫大家一起唱，`song`）、`duck.voice`（换个声音；`style` 是 `鸭子叫` 或 `哔哔`，给了只换叫法）。参数见 `../vibeduck/app/src/lib.rs`。
- 鸭子的现况里开车页要看的：`battery_v`（电池电压）、`battery_low`（电量低或快没了，提醒充电）、`body.phase`（`Stuck` 是爬不起来）。
- 鸭子的现况里设置页要看的：`body.imu_fixed`（IMU 校准过没有）、`body.imu_calibrating`（正在校准）、`wander`（开没开闲逛）、`roller`（轮滑模式）、`voice`（叫法）、`uploaded`（哪些策略用的是传来的）、`choir`（一起唱开没开）。
- `parts`：每个部件好不好（开机自查看的同一份），`[{"name","ok","what"}]`。`ok` 是 `true`、`false`，或者 `null`（还不知道：MCU 没连上、还没读到）。设置页的「部件」一行一个。
  鸭子的部件有七个：MCU、舵机、IMU、电池、前面的测距、后面的测距、策略。舵机那张写出有问题的号和原因（没回话、自己报错、太热）；测距芯片报错算不好；说过用传来的策略、开机没查过，也算不好。
- `servos`：每个舵机一行，`[{"id","temp_c","volts","ok","what"}]`，`what` 是不好的原因。体况 3 秒没来是 `null`。「部件」里点舵机看它。
- 开发机上试：`../vibeduck/sim/phone.sh`。
