# 机型 VibeDuck（小黄鸭）

照 XGO-Duck 的硬件：Arduino UNO Q、Luwu 扩展板、15 个飞特舵机、QMI8658 姿态传感器。没屏。
XGO-Duck 没有麦克风和喇叭：UNO Q 和扩展板上都没有（扩展板的物料表 2026-11-01 核过）。
擎多插一个 M5 Atom（固件 `firmware/qatom`）当声卡，用来听和说。
方案在 docs/adr/0021。这一页是硬件到了那天照着做的事。

## 到货前已经做好的

| 什么 | 在哪 | 怎么验过 |
|---|---|---|
| 机型的配置：没屏、MCU 走二进制帧、配网热点 | `qing.toml` | `MACHINE=vibeduck ARCH=arm64 image/docker/build.sh` |
| 鸭子 app：八个策略、控制回路 | `apps/duck` | `sim/vibeduck/e2e.sh`（开发机上对着仿真） |
| 策略是文件：跟着 app 装，能传新的、查过才换、能退回 | `apps/duck/src/onnx.rs`（ADR 0028） | `sim/vibeduck/policy.sh`（十一项） |
| 测距：前面没地、有东西就停，后面没地不退，闲逛的掉头 | `firmware/qduck`、`apps/duck` | `sim/vibeduck/edge.sh`（十七项，桌上走、箱子前停）；没上板 |
| 行为层：没人管时东张西望、打盹、闲逛（默认开，说「别乱跑」关） | `apps/duck/src/idle.rs` | `sim/vibeduck/idle.sh`（十五项） |
| 叫声、唱歌：每只鸭子一个声音，鸭子叫或哔哔声，唱《两只老虎》能轮唱 | `apps/duck/src/sound.rs`、`sing.rs`（ADR 0027） | `sim/vibeduck/sing.sh`（十九项）；声音好不好听要人听 |
| 轮滑：换上带轮子的脚，只往前滑、会刹 | `apps/duck`（策略 `roller`） | `sim/vibeduck/skate.sh`（十项，地上、桌上） |
| MCU 固件：舵机、IMU、超时放松、太热放松、体况、键、日志 | `firmware/qduck` | 编过（97 KB）；没上板 |
| 舵机发热、电池低：先坐下再放松，推卡 | `apps/duck`、`firmware/qduck` | `sim/vibeduck/protect.sh`（九项） |
| 擎自己刷 STM32（三根 GPIO 模拟 SWD） | `crates/qbridge/src/swd.rs` | 按位模拟的芯片（`cargo test -p qbridge`）；没上板 |
| 镜像在 QEMU 里对着仿真走 | `image/duck-test.sh` | 七项都过 |
| 配网热点：手机连上来填家里的 Wi‑Fi | `crates/qnet/src/ap.rs` | `image/setup-ap-test.sh`（QEMU，模拟网卡）；没上板 |

## 到货那天

### 1. 出厂系统上先走一遍（ADR 0021 顺序第 3 步）

用 XGO 的程序装好、校准、走起来。先确认硬件没问题，再换擎。顺手抄下这些（擎要用）：

```sh
cat /proc/asound/cards                          # 插上 Atom 看：应该有一块叫 qatom
ls /dev/ttyHS*                                  # MPU 和 MCU 之间那条线
cat /opt/openocd/openocd_gpiod.cfg              # SWD 的三根线：应该是 gpiochip 的 26、25、38
```

- 校准（零点）：XGO 的「Calibration」页，每个关节用手扳到机械中位，点「Set center & hold」。
  零点存在舵机自己身上，不在 XGO 的文件里（见下面「零点」一节）。所以在出厂系统上校准一次，换擎以后照样用。
- 舵机号：10–14 左腿、20–24 右腿、30–33 脖子和头、34 嘴。和 `firmware/qduck/duck.cpp` 的 `IDS` 对一下。

### 2. 出擎的镜像，装上

```sh
firmware/qduck/build.sh                         # MCU 固件 → image/out/mcu/
sim/vibeduck/get.sh                             # 鸭子 app 要的策略文件，拷到 apps/duck/assets/（镜像带上）
MACHINE=vibeduck ARCH=arm64 image/docker/build.sh
```

装法和桌屏一样（image/board/unoq/README.md），先 `install.sh --try --dev` 只试一次。
控制台口令在配网页上自己设（4 到 8 位数字，存在状态盘上，恢复出厂就没了）。开发者模式下是 `1234`（`dev_code`）。
它和热点口令 `qing1234` 不是一个。三处和桌屏不一样：

- 设备树用 USB 主机的那份：Atom 插在板子的 USB‑C 上。`DTB=qrb2210-arduino-imola-host.dtb`。
  这样就没有 USB 串口了，日志走 Wi‑Fi（`scripts/board-log.sh`）。所以先连上 Wi‑Fi（下一步）。
- 声卡按名字找（`[audio] alsa = "qatom,0"`）。Atom 上电先是 ESP32‑S3 的 USB 串口，固件起来后才换成声卡，开机后断一次再连是正常的。
- **Atom 的电要另接**（2026-11-02 查过两边的原理图）：UNO Q 的 USB‑C 当主机时不往外给 5 V。
  USB‑C 的 5 V 经一个二极管进板子，只进不出（UNO Q 原理图第 22 页 D2801）。排针的 5V 也不通到 USB‑C：
  原理图画的是通，Arduino 2026-08 在论坛说除了最早一小批都不通。扩展板 V1.1 把电池接到 UNO Q 的 VIN，所以 USB‑C 上没有电。
  桌屏上认到 Atom 那次，电是扩展坞给的。
  扩展板上有一个 5 V 出口 CN2（2 针 PH 2.0，原理图 1 脚 5V、2 脚 GND；板上降压芯片出 5.0 V，最大 6 A）。用它给 Atom 供电：
  买一根带供电口的 USB‑C OTG 一分二线，公头插 UNO Q，母口接 Atom，供电口接 CN2。上电前用万用表对一下 CN2 的正负。
  这样 USB‑C 上的 5 V 也会经那个二极管进 UNO Q，和 VIN 那路并着，不冲突。
  验：Atom 的灯亮，`/proc/asound/cards` 里有 qatom。不行就退回带电源的集线器，或者换普通 USB 声卡（`alsa` 写它的名字）。
- 确认键：鸭子身上只有电源开关。要确认的事在手机端按（`[console] keys = true`，docs/adr/0026）。

### 听和说

识别和合成走云上的后端（docs/MODEL.md「角色」）。后端的地址和 key 不进仓库：连上 Wi‑Fi 以后在控制台加，存在状态盘上。
`QING_AUDIO_URL`、`QING_AUDIO_KEY` 和下面三个型号放在 Mac 的 `.env` 里（先把它们导出到环境里），`CODE` 是控制台口令：

```sh
curl -H "X-Qing-Code: $CODE" http://qing.local/api/model -d '{"name":"audio","backend":"openai","base_url":"'"$QING_AUDIO_URL"'",
  "key":"'"$QING_AUDIO_KEY"'","model":"'"$QING_LISTEN_MODEL"'","roles":["listen"]}'
curl -H "X-Qing-Code: $CODE" http://qing.local/api/model -d '{"name":"voice","backend":"openai","base_url":"'"$QING_AUDIO_URL"'",
  "key":"'"$QING_AUDIO_KEY"'","model":"'"$QING_SPEAK_MODEL"'","voice":"'"$QING_SPEAK_VOICE"'","roles":["speak"]}'
```

2026-11-01 在开发机上用一个 OpenAI 兼容的网关走过一个来回（`crates/qcore/tests/voice_real.rs`，加控制台的同一条路）：
识别 whisper-large-v3-turbo 1.8 到 2.4 秒；合成 qwen3-tts-flash（音色 Cherry）一共 3 秒左右，第一块声音要 2.3 到 2.4 秒
（11-01 晚上又跑四次的数；上午第一次是 4.1 秒）。所以鸭子回话前要等两秒多。嫌慢就换一个真流式的合成后端。
四次里有一次把「小黄鸭」识别成「小黄牙」（同音字），别的字都对。

### 3. 开机看这几行

| 看什么 | 日志里是 | 不对的话 |
|---|---|---|
| 刷 MCU | `[mcu] 刷固件：…`，最后是写好、跑起来 | 连不上：对一下第 1 步抄的三根线，改 `[bridge] swd` |
| MCU 起来了 | `[mcu] …`（固件的 `LOG`）、桥的 `HELLO` | 帧对不上：`[bridge] baud` 两头都是 2 Mbps |
| 舵机都在 | 没有 `舵机只回了 n 个` | 说「放松」再说「查舵机」：总线上有哪些号，少了谁、多了谁。查线、改号（下面「换舵机」） |
| IMU | 没有 `IMU 读不到` | 地址 0x6A 还是 0x6B；线在 D20、D21 |
| 配网热点 | `[ap] 热点「VibeDuck」开了` | `没有无线网卡`：modem 没起来，看 `scripts/board-log.sh state` |

手机连「VibeDuck」（口令 `qing1234`），会弹出配网页；不弹就开 http://192.168.4.1/ 。
填家里的 Wi‑Fi，再设一个控制台口令。升上去两声是连上了，降下来两声是没连上（热点再开）。连上以后手机回到家里的网，开 http://qing.local/ 。

### 4. 先不装腿，对方向和零点

- 先说「只转不用力」（`duck.dry`，照 XGO 的 Inference only）：策略照算，舵机不出力，不判摔倒。
  人扶着鸭子说「站起来」「往前走」，`状态` 能力的 `joints` 里看每个舵机现在几度（`now_deg`）、要它几度（`want_deg`）。
  用手扳一个关节，看 `now_deg` 往哪边变，和 XGO 的图对。对好了说「可以用力」，鸭子从现在的角度开始用力。
- 发站姿（控制台里说「站起来」），对照 XGO 的图看每个关节。方向反了的改 `SIGN`（现在 15 个都是 −1）。
  零点偏了的：先说「放松」，把那个关节扳到机械中位，说「校准 12 号舵机」，按确认键（见下面「零点」）。
- 躺平、竖起来，看 app 算的重力方向（`状态` 能力）。IMU 的轴在 `readImu` 里换。
- 嘴的增益是临时的（KP 10、KD 20），夹太紧就调小：「34 号舵机增益改成 KP 6 KD 20」，这次开机有效。
- 体况：`状态` 能力里有 `battery_v`（电池几伏）和 `hottest`（最热的舵机几度）。对一下万用表量的电池电压。
  电压、温度不对：寄存器地址（`duck.cpp` 的 `ADDR_PRESENT`、`PRESENT_LEN`）照的是飞特 STS 系列的表，和实物对。
- 第 1 步在出厂系统上看一眼：XGO 的「All-servo protection」是 Enable（舵机自己过热、过流卸力）。
  擎里也能开：说「放松」，再说「开舵机保护」（`duck.protect`，写进舵机，要按确认键）。保护电流 XGO 默认 1.5 安。

### 5. 装上腿，量

开发机上一直开着 `QING_CODE=<口令> scripts/duck-watch.py`：要它做的、实际在做的、为什么不一样、每个关节要几度实际几度，一秒刷五次。
站着不动时差过 5° 的关节标「!」。`--json > run.jsonl` 存下来，和仿真里同一个动作比。

- 调参不用重编（`duck.tune`，照 XGO 网页上的滑块）：说「调参」列出每个数现在的值、默认值、范围、说明。
  说「调参 leg_smooth 改成 0.5」当场改，马上存到 `/var/qing/data/duck/tune.json`，重启还在；「改成 默认」改回默认。
  能调的：动作幅度 `action_scale`，平滑 `leg_smooth`、`head_smooth`，姿态滤波 `gyro_alpha`、`vel_alpha`、`gravity_tau`，
  电压 `low_v`、`empty_v`、`back_v`，温度 `hot_c`、`cool_c`，拿起来 `lift_rad`、`down_rad`。
  出了范围、电压和温度的线先后不对，不改。现况（`scripts/duck-watch.py`）最后一行是改过的数。
  调好的数抄回 `apps/duck/src/tune.rs` 的默认值，再删掉 tune.json。
- 走路软、抖：一个关节一个关节调增益（`duck.gain`，这次开机有效，用着力也能改），对着 `scripts/duck-watch.py` 看差。
  调好了存进舵机（`duck.gain_save`，「13 号舵机增益存成 KP 40 KD 10」，要放松、按确认键）。
- 定频一次算多久：每五分钟一行 `[wasm] duck：一次平均 … 毫秒，最长 … 毫秒`。一个周期 20 毫秒，最长要明显小于它。
- 走一段，和仿真比：仿真里要 0.15 米/秒，走出 0.10 米/秒。
- 被拿起来（调参的 `lift_rad`、`down_rad`，数是仿真里量的）：走着时拿起来，1 秒内腿停在站姿；放回地上接着站。
  站着、走着、转弯时没人碰，日志里不能有「被拿起来了」。放下后不交还策略，就把 `down_rad` 调小。
- 要摔了先放软（`control.rs` 的 `FALL_TILT_Z`、`FALL_PREDICT_Z`，照 Microduck 的数）：站着时从侧面轻推一把，推倒它，
  日志里有「先放软」，落地后 1 秒挪到站姿，再爬起来。走路、踢球、叼东西时不能有「先放软」。真机上放软得太晚，就把 `FALL_PREDICT_Z` 调小。
- 摇杆推着时说「坐下」：不坐，回一句「人正在用摇杆开」。松手以后再说，坐下。
- 按住一个实体键三秒：全部停下。拔掉 MPU 和 MCU 之间的线（或者 `/quit`）：0.5 秒内舵机放松。
- 连跑几天以后问「舵机记录」（`duck.servo_record`）：每个舵机用力几小时、转了几圈、最热几度、60°C 以上几秒、报过哪些错。
  报过错的说「建议检查」。哪个比别的热得多、报错多，先看它的线和齿轮。记录在状态盘的 `/var/qing/data/duck/servos.json`。
- 阈值（调参的 `low_v`、`empty_v`、`hot_c`，MCU 那头是 `duck.cpp` 的 `HOT_C`）：走十分钟看舵机最热几度；电池从满走到没电，
  看电压怎么掉、走路时往下掉多少。照着调「电量低」7.0 伏、「电快没了」6.6 伏、「太热」60°C。
  电池充满，地上空出来，开发机上跑 `QING_CODE=<口令> scripts/duck-drain.py`：随机走、转、坐、站，十秒一行，
  到鸭子说「电快没了」停。最后几句是：跑了多久、到 7.0 和 6.6 伏各是第几分钟、走路时比旁边站着的低多少、最热的舵机。
  每一行在 `image/out/drain.csv`。跑完再问「舵机记录」。

## 测距

两个测距。都是 2026-11-05 定的。
- 前面：TOF400C（芯片 VL53L1X），看前面约 20 厘米的地和前面的东西。前面是桌边、台阶、箱子，鸭子停下。
- 后面：TOF050C（芯片 VL6180X，带光学盖片），11-08 到。看退的那边有没有地。后退到桌边，鸭子停下。

接线：两个的地址都是 0x29，所以各接一条线。
- 前面接 Qwiic 口（Wire1）。VIN 接 3.3V，GND、SCL、SDA 接对应线。要一根 Qwiic 转杜邦的线。
  它和 Modulino Distance 地址一样，两个不能一起接。
- 后面接 IMU 那条线（Wire，D20、D21）。VIN 接 3.3V，GND 接地。扩展板上这两个脚能不能引出来，到货先看。
- GPIO1、XSHUT 都不接。

装法：都装在躯干下部，离地约 10 厘米。
- 前面的朝前下方斜 30°。站着量到地约 190 毫米。
- 后面的朝后下方斜 60°。站着量到地约 110 毫米。
- 仿真里也这么装（`sim/vibeduck/body.py` 的 `RANGES`）。装得不一样，改调参 `front_edge_mm`、`back_edge_mm`。

固件要 Pololu 的 VL53L1X 库（`firmware/qduck/build.sh` 里写了怎么装）。
开机看日志：MCU 说「前面的测距：VL53L1X 找到了」「后面的测距：VL6180X 找到了」。
鸭子 app 说「前面的测距来了」「后面的测距来了」。现况里 `range.front`、`range.back` 一秒十次。

1. 站在地上看现况的 `range.front.mm`、`range.back.mm`：前面应该在 170 到 210，后面在 100 到 120。
   差得多，量一下装的角度。再调 `front_edge_mm`、`back_edge_mm`：地的读数加 50 左右。
2. 前面有东西：量到比 `front_near_mm`（默认 140）近就算。在鸭子前面放一个箱子，看现况的 `range.ahead`。
3. 校准后面的串扰：拿一张黑色、不反光的卡片，挡在后面的测距后面 10 厘米，说「校准 测距」，卡片别动两秒。
   鸭子说「后面的测距校准好了：……串扰补偿 X」，存进调参 `range_xtalk`。卡片不在 7 到 13 厘米之间就不改。
   前面的 VL53L1X 不校准串扰：Pololu 的库没有这一步。读数偏了再看 ST 的 ULD 驱动。
4. 放在桌上，离桌边 30 厘米，说「往前走 5 秒」：应该停在桌边以内，说「前面没地了，停下」。人在桌边接着。
   再转过来，说「后退」：应该说「后面没地了，停下」。
5. 深色地毯、黑地砖上走一走：读不到地，鸭子会以为没地、不走。读不到就记下来，再想办法。

它管不了的：
- 每个测距只看一条线。闲逛时斜着走到桌边，躯干离边最近约 10 厘米（仿真里量的）。
- 横着挪没有测距管。
- 坐着、翻、踢、歪着的时候不看。

## 叫声和唱歌

鸭子自己合成声音，交给系统放（ADR 0027）。合成在 `apps/duck/src/sound.rs`，16 kHz 单声道。
每只鸭子的声音不一样：第一次连上 MCU 时，按 MCU 的序号定一个，存进 app 的数据 `voice`。说「换个声音」换一个。
声音有两种叫法：鸭子叫（默认）和哔哔声（机器人那样，音高快速滑动）。说「换成哔哔声」「换成鸭子叫」换，音高还是这只鸭子的。唱歌也跟着换，调不变。
只为人做的事出声：连上、拿起来、放回地上、摔了、叫它「叫一声」、叫它唱歌。打盹、闲逛不出声。

唱歌：「唱两只老虎」「唱小星星」「唱生日快乐」。《两只老虎》能轮唱：`duck.sing` 给 `part`（第几声部，1 到 4）和 `at`（一起开始的 Unix 秒）。
几只鸭子一起唱，要有人给每只同一个 `at`。现在只能分别调每只的 `duck.sing`。鸭子之间互相叫还没做。
说「别唱了」停下，在放的那段也停掉。全部停下时也不唱了。
各自的钟差几十毫秒，要联网对过时。

到货要看：
1. 喇叭放得出来，音量合适。声音像不像鸭子、好不好听，要人听（开发机上 `QING_DUCK_WAVS=目录 cargo test -p duck write_wavs -- --ignored` 出样本）。
2. 唱的时候嘴跟着张合（嘴的舵机 16 号）。

## 轮滑

换上带轮子的脚，说「轮滑模式」。换回来说「走路模式」。马上存，重启还在。
策略是 XGO 的 `roller`，训练时只练了往前：前进那一格大于 0 是蹬，0 是滑着，小于 0 是刹。
所以轮滑时只往前滑，不转、不退、不横着挪。一次最多蹬 1.5 秒，蹬完刹 1 秒。不坐、不踢、不翻、不叼。
仿真里量的：蹬 0.2 满 2 秒到 0.15 米/秒，不刹还能滑 0.44 米；刹 1 秒，滑 0.11 米停住。刹久了会往后滚。
前面的测距在轮子上高一些，平地量到 225 到 267 毫米。所以轮滑时「前面没地」多加 100 毫米。

到货要看：
1. 轮子装上以后，零点要不要另调。
2. 真地上滑多远、刹得住不。地滑的话刹的时间要改。

## 换策略

策略是文件（ADR 0028）。跟着装来的在 `/apps/duck/assets/`。镜像里没有就说「没有策略：没有 xgoduck_walk.onnx」。
开发机上重训了一个，传到鸭子上（鸭子要站好、停下）：

```sh
QING_HOST=鸭子的地址 QING_CODE=口令 scripts/duck-policy.sh walk 新的走路.onnx
QING_HOST=鸭子的地址 QING_CODE=口令 scripts/duck-policy.sh walk 原来的      # 退回
```

鸭子先查：读得懂、站姿和原来的差不过 0.5 弧度、站着算一步不离谱。查不过不换。
查只挡明显的错。新策略先在仿真里走过（`sim/vibeduck/duck.py`），再传。第一次在真鸭子上用，先「只转不用力」看。

## 零点

零点是舵机读数 2048（一圈 4096 格，2048 是一半）对着关节的哪个角度。策略的输出是「离站姿多少弧度」，
固件把它换成「2047 加多少格」（`firmware/qduck/duck.cpp` 的 `CENTER`）。零点不准，每个关节都差一个固定角度，鸭子站歪、走偏。

XGO 怎么做（`xgoduck_runtime_arduino` 的 `sketch/sketch.ino` `advanceCalibration`、`sketch/scs_bus.h` `servoMid`）：
人把关节扳到机械中位，固件给那个舵机连发五次飞特的 `0x0B` 指令（中位校准），等 0.1 秒，再让它上力停在 2048。
`0x0B` 让舵机把「现在的位置」记成 2048：舵机自己算偏移，存进自己的 EEPROM，断电也在。
XGO 的程序（Python 那边、固件）都不存零点；控制时只用固定的 2047。

所以：
- 一只校准过的鸭子，换成擎不用再校。擎的固件和 XGO 用同一个中心值。
- 换了舵机，或者装腿时错了齿，要重校。擎里能做：

  1. 说「放松」。舵机都不出力。
  2. 把这个关节用手扳到机械中位。
  3. 说「校准 12 号舵机」（`duck.center`）。它改的是舵机自己存的中位，原来的就没了，所以要按确认键。
  4. 日志里出 `12 号舵机中位校准好了`。没出：舵机在用力，或者它没回话、读数不在中位。

  MCU 那头和 XGO 一样：连发五次 `0x0B`，等 0.1 秒，再看读数离 2048 在不在 10 步以内。一次一个舵机。
  校准时不能走、不能用力。仿真里验过（`sim/vibeduck/e2e.sh`）；真舵机上没验过。

## 换舵机

新舵机出厂多半是 1 号。只换一个、新的是 1 号，鸭子自己认，照 Microduck：

- 关机，换上新舵机，开机。开机时有舵机没回话，鸭子不用力，日志里记 `开机时 12 号舵机没回话：先不用力`。
- 放松着过 3 秒，鸭子自己查总线。正好少一个鸭子的号、多一个 1 号，就把 1 号改成少的那个号，告诉人一句。
  没认上（新的还没插好）就 10 秒再查。鸭子放松着时拔、插舵机，也是这样。
- 改完，这个关节的舵机记录重新开始。零点不对再照上面「零点」校准。
- 少了两个以上，或者多出来的不是 1 号：鸭子猜不准是哪个，只告诉人，人照下面改。
- 自己认不按确认键（dragon 定的）。改号写 EEPROM，撤不回：所以只认上面那一种样子。
- 自己查总线约 0.3 秒，这时叫它动会回「上一件舵机的事还没做完」。人在用舵机工具时，10 秒以内不自己查。

仿真里验过（`sim/vibeduck/adopt.sh`）；真舵机上没验过。

自己不认的时候，人来改：

1. 说「放松」，再说「查舵机」（`duck.servos`）。回一句：总线上几个，少了几号，多了几号。
2. 说「把 1 号舵机改成 12 号」（`duck.servo_id`），按确认键。改的是舵机的 EEPROM。
   一分钟内要查过总线：原来的号要在，新号不能有人用。两个同号的，回话撞在一起，查不出来：总线上最好只接这一个新舵机。
3. 再查一遍，回「15 个都对」。然后照上面「零点」校准这个关节。
   改成鸭子的号那一下，这个关节的舵机记录重新开始，旧的收起来。换了一个本来就是这个号的舵机，看不出来，记录接着记。

仿真里验过（`sim/vibeduck/servo.sh`）；真舵机上没验过。
