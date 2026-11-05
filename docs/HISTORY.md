# 交接记录

这里是 2026-10-06 到 11-01 写在 AGENTS.md 里的交接记录，原样挪过来。
AGENTS.md 现在只写现在的状态和规矩。要查一件事是什么时候做的、为什么这样做，来这里找。
新的记录加在末尾「之后」一节，一天一段。

## 跟真模型过一天（现在在做的）

```sh
./talk.sh anthropic            # key、QING_CALENDAR_URL、QING_MESSAGE_URL 都在 .env 里；家在哪在 qing.toml 的 [device] place
```
打字就是说话；`/a /b /c` 三个实体键；`/ledger` 账本；账本和记忆在 image/out/talk.db。
`qing --model openai:<型号>@<地址>` 可以换任何 OpenAI 兼容的后端（本地 Qwen 也行）。

真模型 + 真日历已经抓出并修掉：工具名带点、键盘坏字节退出、工具没成就收场、ICS 不认 RRULE/TZID；
2026-10-06 本地又修了：「撤销上一步」认不出、「周例会」被更早的「早会」抢走、模型不知道几点（提醒算错时间，
现在系统提示给当前时间，计时能力多一个 `at` 钟点参数自己换算）、「清单加个面包」记成「个面包」、demo-day 清掉 talk 的清单。
已验证：Google 日历周期会议能看到（22 条重复都展开），Bark 推送能发到手机。
10-06 晚上做了一轮设计评审（docs/research/design-review-2026-10-06.md），按它的第五节改了：事件引出的回合不用常设授权、
不改记忆；控制台的触摸键 `keys` **默认不算实体键了**（开发机 qing.toml 里显式开着），口令错五次锁一分钟；撤销只撤同一主体的事；
追问窗口里带前几轮对话（Sleep 或两分钟清）；要网的 app 没有本地档。三份 ADR 在 docs/adr/。
**下一步**：继续找真模型的毛病。三个旧毛病 10-12 晚修了：「帮我记一下：买牛奶」走了记忆（内核「记一下 {话}」字面三个字赢过清单的「买 {item}」，
清单加了「记一下 买」「记住 买」两条更长的意图抢回来；词槽开头的冒号也去掉了）；控制台端口被占改用空端口，地址照样打出来；
日程能「记一个安排：明天十点开会」（`agenda.add`，存 app 自己的 local.json，查和提醒和日历合在一起，可撤销；app 要网所以第一次会问）。
计时持久化 10-09 已做。
在 git worktree 里跑 talk.sh 要先 `ln -s <主仓库>/.env .env`（.env 不跟仓库走）。
10-06 深夜按 docs/adr/0004 和 0007 把本地识别、合成、唤醒词都从音频进程里拿掉了。sherpa 不再依赖，`image/sherpa/` 删了。
音频进程现在是纯 Rust：管声卡，人按 A 之后按音量断句，每句录音写成 WAV 交给运行时（`recorded` 事件）。
`say` 可以带 `wav` 路径，音频进程负责放。`listen` 的后端 10-22 接上了（见下面 10-22 那段），`speak` 后来拿掉了（合成是 app 的事）。
接后端是下一个代码任务。音频进程在 Mac 上能编、能测。
10-07 做了时间同步：`qnet::sntp`，联网之后对一次，每小时一次，root 才拨时钟；`[net] ntp` 配服务器；控制台「网络」一行显示对时状态。
`cargo test -p qnet -- --ignored` 真问一次 pool.ntp.org。时区也做了：内核只有 UTC，镜像没有 tzdata，`[device] timezone = "+08:00"`，
启动时换成 POSIX 格式设 `TZ`，`chrono::Local` 就认了。开发机不写，用系统的。

10-08 定了第一台设备是 UNO Q 外接 8 寸触摸屏，于是做了小屏的样子：dragon 给了三张拟物凹凸样子的手机截图，照着来。
`crates/qui` 是画屏的库，纯 Rust（tiny-skia 画，cosmic-text 排字），纸色底、凹凸按钮、真高斯模糊的软阴影、一个砖红色。
规则：能点的凸起，按下凹进去，不能点的平。`qscreen` 用它画，三个入口：家、卡流、设置（一列入口进七页：系统、模型、agent、权限、账本、记住的事、app）。
效果图在 docs/face/mockups-*.html（Chrome 无头模式截图），`cargo run -p qui --example pages --release -- image/out/fonts /tmp/qui` 出 qui 画的对照图。
Mac 上出 x86 镜像：`image/docker/build.sh`（docker 里交叉编译，第一次要编内核，十几分钟）；`brew install qemu` 之后
`image/screen-tour.sh` 开机走一遍截图到 image/out/shots/；`image/demo.sh` 开一个 QEMU 窗口给人看，鼠标点就是触摸，终端是串口。
字体在数据盘：思源黑体 + JetBrains Mono，image/get-fonts.sh 拉。
系统画面也有了：开机（小屏在联网前就开）、第一次开机的配对口令、在听、全部停下、升级进度、关机、没网和有人走近的横条。
10-09 早上补了：列表跟着手指拖（够一行翻一行）、手指一落下按钮就凹、模型用不了时家上挂横条（大脑调模型没成就发「模型」通知，成了摘掉）、设置里四个列表页也按段搭。还没有：竖屏在真机上看。
10-08 深夜写了第三个 app「家庭时光屏」（apps/family），只看 APP.md 写，当第一个外来开发者。遇到的问题和改掉的系统
都在 docs/research/first-app-2026-10-08.md：卡带记号和常驻、动作回传带卡、条目能点、图卡构造、词槽后面能跟数槽。
`apps/family/demo.sh` 跑通「下发 → 同步 → 到点提醒 → 已完成 → 回传」。装卸做了：`qing app pack / install`，控制台和屏上都有 app 页。
10-09 凌晨：设置加「模型」「agent」两页（大脑想完一轮发 `Event::Round`，屏留最近五轮）；屏上能加、改、删模型后端，
qui 有字母键盘（`kit::keyboard`）和文字格，后端的增删改在 `ModelService::save_backend / remove_backend`，后装的记在 store 的
`model.backends`，key 写在 main 的 key 旁边；kit 加了「段」`section`、线条图标 `Glyph`（二十一个）、带图标的行和入口；
设置不用页签了，一列入口进七页，左上角回去。串口 `/ps` 末尾打整机内存和 CPU。
app 的语言定为 Rust，开发机编译、`qing app pack` 打包、设备上只跑编好的东西；协议是 MCP，别的语言不提供框架。
10-09 早上 app 全部改成 **wasm app**（dragon 定的：要纯 Rust，所以是 wasmtime）：app 编成 wasm32，再编成设备的本机码 `.cwasm`，
运行时装进自己的进程里隔离着跑，只带 wasmtime 的运行时（加 0.8 MB），不带编译器。app 没有系统调用，能用的只有 `host` 里的函数。
数在 docs/research/wasm-apps-2026-10-09.md。写 app 看 docs/APP.md；`scripts/build-apps.sh` 把所有 app 编好放进各自的 bin/
（demo-day.sh、talk.sh、apps/family/demo.sh 都先跑它）。七个样板共用 apps/qcaps 一个模块，装成哪个看清单的 name。
外来 app 还能走进程 + MCP stdio 那条路（qmcp::client），擎自己的不用了。设备上进程 app 只在开发者模式下起（ADR 0010）。
同一天早上又做了：装卸 app 不用重启（qmcp::Apps 起、停；登记簿和人格清单是共用的一本，守门人和大脑立刻看到），
计时存进 app 的数据（重启接着等，过点的补一声），包里留着 .wasm（.cwasm 和 wasmtime 版本绑死的事记在 longzhi/qing#3，先放着）。
10-09 下午到 10-10：模块名从 qing-xxx 改成 q 连写（qcore、qscreen、qui……；bin `qmcu-sim`、`qwasm-compile` 的中间短线留着；ABI 名 qing_* 不变）。
Modulino 三件套（Pixels、Buttons、Distance）的固件在 firmware/qmcu，Mac 上 arduino-cli 能编（README 里有 ctags 的绕法）。
dragon 自己走了一遍 16 步演示（docs/demo.md），抓出并修了：本地做完的事屏上留六秒、在听时按 C 是取消、静音时说话有提示、tick 日志只每五分钟一行。
会话内的定时不可靠，经验在 LESSONS.md。开源 harness 核了一遍（docs/research/open-harnesses-2026-10-09.md）：不拿来用，借三处。
10-10 晚定了 ADR 0008：app 不接管屏，一个 app 占满屏是家的**版面**（版式 + 槽；槽是 app 的 ref 常驻卡或**系统块** sys:clock / sys:date）。
`qcore::layout`；清单 `[layout]` 建议，设置 `screen.layout` 优先；app 的槽都空着退回通用家。family 带了建议版面。
10-11：版式从枚举改成一小段数据（`qcore::layout::Node`：row / col / slot / photo / rest），三种自带的也是这段数据；镜像 qing.toml `[screen.layout]` 能自己写，
优先级设置 > qing.toml > app 清单。「产品」这个词 dragon 说先缓一缓，没进统一语言。主题加了 `card`。拿家庭时光屏设计稿三个主屏重画验证过（qscreen 截图测试 product-*）。
定了不给 app 自己画界面（ADR 0008 补记）。
10-11 下午起把家庭时光屏往设计稿做（dragon：「彻底做出来」，边做边补系统）：子女端是 `apps/family/server/`（Python 服务端 + 网页，
`apps/family/play.sh` 起服务端和 QEMU 一起玩）；app 加了备忘、详情卡、下一条提醒、occurrence 记号、换天报「没有确认」、节气（`qapp::lunar::term_of`）、
延后分钟数跟子女端设置；清单 `[[layout]]` 带三个版面，设置 → 屏幕里选；要人的卡盖在版面上画大卡大按钮；夜里按 `[rhythm]` 免打扰时段调暗；
照片卡认 JPEG（zune-jpeg）。对照表在 docs/research/family-display-design-2026-10-10/对照.md。
10-11 中午照设计稿第一张（大字时钟）把「时间优先」做到接近像素级（字体、颜色除外）：模板多了槽的画法 look（plain / hero / button）、
scale、tint、label，静态字 text、线 line、系统块 sys:date-full；按钮点了弹卡，底下「回主屏」；清单条目整行能点（只有框能带 id）；
设置里存的版面改成指向 {app, name}，清单更新了跟着变。`apps/family/tour.sh` 是 QEMU 巡礼（真服务端、真照片、三种版面、到点、已完成、稍后、回传）。
demo-day 的 12:05 那条在 docker 出镜像的时候会因负载失败，单独跑是过的。
10-11 中午后：三张效果图都照着量了（时间优先、照片优先、农历优先），模板多了 photo 的 shade = "left"（叠层在左）、槽的 color、tint = "none"；
qcaps 的天气样板订阅 tick 钉 `weather:now` 卡，时间优先放它；人点开的详情卡有「回主屏」；槽上限八个。QEMU 巡礼三种版面、详情、到点、回传都过。
跳转的说法定了：app 的「跳转」= 收到动作、推一张卡；版面上的按钮由系统直接开那张常驻卡；没有页栈，返回只有回主屏。
10-11 中午后半：效果图剩下的都补了（联系家人卡和按钮、药丸图标 Glyph::Pill、农历优先的底图和两个按钮、节气短句）；模板又多了 icon、rows、shade = "none"。
真模型过了一天（`apps/family/real-day.sh`，真 Claude、真服务端）：抓出并修了 today 不带状态模型猜错下一条、农历 agent 摸不到（加 family.lunar）、「二件」。
10-11 午后：dragon 说和设计图比还是丑，往回靠了一轮：镜像 qing.toml 开了设计那组暖色（默认主题还在代码里）、版面里的卡不带卡头（`card_frame_bare`）、
按钮有厚度（`Surface::Tint`）、条目用点、照片换暖调；照片名单带版本标记（同名换图设备才重新下）。
设计图的字体是 SF Pro Display + 苹方（苹果的，不能发），第三张是宋体；能用的对应是思源黑体 Black 和思源宋体，要扩数据盘，dragon 还没定。
10-11 傍晚：子女端能给爸妈捎话（服务端 /api/message，设备同步时弹卡，「看到了」回传 seen）；要人的卡在版面上改成浮层
（qui 的框多 under 一层，`El::stack`；蒙层接住点击 `Act::Nothing`），dragon 定的：通知弹在主屏上。真机巡礼全过。
10-12 上午照设计稿第四、五张改浮层和清单：浮层盖整屏（底下整屏虚掉，qui 的 `blur_area`），要人的卡居中占六成宽、高度固定、两个按钮各一半；
卡多 `with_title`（强调色小字说给谁，正文第一行大字，后面是说明）。人点开的清单是一整页（`list_page`：回主屏、钟、标题、日期、条目、按钮）；
清单条目多 `done`（打勾）和 `section`（段名变了另起一框，「明天」一段）；版面里的清单不画卡的按钮。family 的今天卡叫「今天的事情」，
带「我的备忘」「我的闹钟」两个按钮，明天的事加在后面。人点开的东西顶掉不要人的前卡（原来「同步好了」要挡 45 秒）。
画屏提速三倍：照片缩放和虚化放大都自己写像素（tiny-skia 的缩放管线在 QEMU 里一帧几秒），解码过的图按散列留八张。
`apps/family/tour.sh` 的点击坐标对着现在的位置。设计稿里没做的只剩「全部 / 爸爸 / 妈妈」筛选（app 的词）。
10-12 中午定了：**合成不是系统的事**（docs/adr/0004 补记）。卡多一个 `sound`（WAV 字节），系统只放：presence 发 `Event::Sound` 再发 `Say`，
qmcp/audio.rs 存成文件（0644，临时目录，下一句来时删），`say` 带路径给音频进程。app 怎么拿到声音自己定：设备上调自己的语音服务（key 放 `secret` 设置项），
或者服务端提前合成。family 用后者：`apps/family/server/server.py` 设提醒、捎话时合成 16 kHz WAV：先 `uvx edge-tts`（Edge 浏览器的朗读接口，音色晓晓，不要 key，常断），断了退回 macOS `say`（婷婷），`plan.json` 各条带 `sound` 文件名，
设备同步时按名字下（`fetch_sound`），准点那句带声音；过了点的说法不一样，只有文字。`speak` 角色从模型服务里拿掉；大脑临场说的话没有声音，这台设备上先不管。
识别（`listen`）先不做：爸妈用触摸和按钮。issue #1 只剩识别。Edge 的朗读接口不公开，微软用 Sec-MS-GEC 令牌拦，经常 403；dragon 听过 say 说难听，换成它。
巡礼末尾检查 QEMU 录下的 `image/out/said.wav` 有没有声音，剪一段放 family-shots/said.wav。
顺手修了：人点开的页（今天那页）自己带按钮，原来被当成要人的卡，详情卡排队上不来；现在 `opened` 的前卡不挡新卡（qscreen `View::show`）。
10-12 下午：dragon 说板子约 10-19 到，屏是**微雪 8-DSI-TOUCH-A**（800×1280 竖屏，接 Media Carrier）。查出 **CI 从 10-05 起没跑过**：GitHub Actions 额度用完
（check-run 批注 "Actions budget"），只有 dragon 能在 Billing 里放开。所以 docker 也能出板子镜像：`ARCH=arm64 image/docker/build.sh`
（Apple 芯片上容器是 arm64，本机编；colima 调到了 8 核 8 GB）；`ARCH=arm64 image/smoke.sh` 在 Mac 上走 HVF，两分钟一轮，**全过**。
验收脚本修了四处 CI 死掉期间漏的：wasm 之后进程清单、问话卡 A 键坐标（横屏 553,700）、假 Claude 认 `flight__search`、板子内核加 `VIRTIO_INPUT`。
硬件清单在 image/board/unoq/hardware.md（每个部件接在哪、归 MPU 还是 MCU、支持到哪、到货对什么）。
屏的调研在 docs/research/unoq-dsi-screen-2026-10-12.md：面板驱动主线 7.2 才有（jadard + gpio-waveshare-dsi），6.18 没有；
QCM2290 硬件转不了 90 度，横用要 qscreen 自己转像素和触摸坐标。
10-12 傍晚 dragon 定了：板子内核换 `qualcomm-linux/kernel` 的 **`qcom-7.2`**（屏的驱动在里面；年底新的长期维护版出来再换过去钉住）。
7.2 上 `USB_QCOM_EUD` 默认是 m，会把 DWC3_QCOM 拖成 m，kernel.config 里关掉了。arm64 验收在 7.2 上全过。
旋转做了：`[screen] rotate = 0/90/180/270`（qscreen `Rotation`：画面按转过的宽高排，blit 时一个点一个点转，evdev 坐标转回来；
内核命令行 `qing.rotate=`，QEMU 里 `QING_ROTATE=90 QING_SCREEN=800x1280 ARCH=arm64 image/run.sh` 验过，截图和点击都对）。
板子的 qing.toml 里 rotate 先注释着，90 还是 270 上板看；设置 → 屏幕里也能选（存 `screen.rotate`，开机 overlay_settings 叠上，重启生效）。
10-12 晚：屏的内核配置和设备树写了、编过、QEMU 里照样开机，**没上板验**：kernel.config 加 DRM_MSM 那组（LLCC、OCMEM 默认 m 会拖 DRM_MSM，关了）、
面板 jadard、控制芯片 gpio-waveshare-dsi、CCI、goodix；设备树 image/board/unoq/qrb2210-arduino-imola-screen.dts（照 Arduino 的 overlay 改，
get-kernel.sh 现在编 board/unoq 下所有 .dts；install.sh 和 first-boot.sh 都带上它）。到货：启动项 devicetree 换成 -screen.dtb 试。
Wi‑Fi 的内核部分也编了（CFG80211、MAC80211、ath10k SNOC、Q6V5 PAS 远程处理器、GLINK；RFKILL 默认 m 会拖 CFG80211，开成 y）；
固件（ath10k 的、modem.mbn）是高通的，first-boot.sh 第 4 步从出厂系统拷到状态盘 /var/qing/firmware，install.sh 的启动项带 `firmware_class.path`。
连 Wi‑Fi 的用户态 dragon 定了自己写（10-12 晚）：`crates/qnet/src/wifi.rs`，纯 Rust，只做 WPA2‑PSK（CCMP）：
netlink/nl80211 自己封包（编号从 7.2 的头文件抄），扫描 → CONNECT（内核管认证关联，802.1X 门我们开）→ EAPOL 走 AF_PACKET 四次握手
（PBKDF2 算 PMK、PRF‑384 算 PTK、HMAC‑SHA1 做 MIC，ring 提供；AES‑128 和 RFC 3394 解包自己写）→ NEW_KEY 装 TK / GTK → SET_STATION 放行 → DHCP。
配置 `[net] wifi_ssid`，口令 `QING_WIFI_PSK` 或 /var/qing/wifi.key。验法：板子内核编进 mac80211_hwsim（板子启动项 radios=0 不建，
qnet 也让真卡优先），测试盘里放静态编的 hostapd（image/get-hostapd.sh，docker 里编，不进 initramfs），`image/wifi-test.sh` 在 QEMU 里
两块模拟卡上走完握手。测试钩子：内核命令行 qing.wifi / qing.wifi_psk / qing.exec。
10-13 做了一次 app 框架评审（docs/research/app-framework-review-2026-10-13.md），dragon 说除了「app 联网记账」都做，当天改完（第七节）：
wasm app 的设置项只给它声明过的 key（模型 key、Wi‑Fi 口令声明了也不给）、进程 app 不继承运行时环境；一次调用自己算的时间最多 30 秒（epoch），
超时或 panic 后实例重建；能力名不带 `<app>.` 前缀的丢掉；`data_list / data_delete`、原子写；`http_start` 异步联网（家庭时光屏 tick 里用它）；
`host::after` 跨重启；`qapp::Event`；卡的构造函数不要 from；本机测试替身 `host::test`。顺手修了守门人等按键时丢 app 推卡的老毛病。
**`.cwasm` 跟引擎配置绑着**：改了 `qmcp::wasm::config()` 要重跑 `scripts/build-apps.sh`。
10-16 定了 ADR 0009：app 和 agent 都能出**页**（一整屏的界面树，系统画；画布做退路；改状态只走能力；回家是系统栏按钮；颜色字号只能选主题里的）。
原型：家庭时光屏「今天的事情」改成 app 交的页（`host::page`、`qtypes::page::Node`、qscreen `page_el`），结果写在 ADR 0009 末尾。
还没做：agent 读页、画布、页上按钮走能力和记账。agent 画页暂缓，先做 agent 发卡（ADR 0009 第 8 条）。
10-20 板子到了，**擎第一次在 UNO Q 上开机，小屏出画面**（800×1280 竖屏，触摸认到）。过程和坑在 image/board/unoq/hardware.md「2026-10-20」两节：
出厂系统升到 7.0 内核点亮屏验过硬件；没有串口线，用 install.sh --try 只试一次、灯、USB 当串口（-gadget.dtb）看开机；
qcom-7.2 的 MPM 不注册电源域导致 psci 死循环，qing-board.dtsi 修掉；GPU 关掉；没字体不再崩；数据盘放 ESP，状态盘借 home 分区的目录。
板子上 `/etc/sudoers.d/qing` 让 arduino 免密码跑 install.sh 和 reboot（dragon 同意的），文件放 /home/arduino/qing。
10-20 下午**擎在板子上自己连上 Wi‑Fi**：modem 要主系统帮两件事（rmtfs、TFTP），擎不用通用发行版，所以 `qnet::modem` 用 Rust 自己做；
屏上「设置 → Wi‑Fi」能扫、能输口令连，连上才存，下次开机自己连。对时、`qing.local`、控制台都通。细节在 hardware.md「2026-10-20 联网」。
查到的硬件事实：RTC 只能读不能写，断电从 1970 重走（dragon 说先不做记差）。
10-20 晚**板载声音通了**：载板下面右边的口是 Line out，有源喇叭插这里；adsp 要 qinit 在状态盘挂好后补起（固件在状态盘上）；
qaudio 按板子 qing.toml 的 `[audio] mixer` 接通路。串口 `/beep` 试音。细节在 hardware.md「2026-10-20 板载声音」。
**看板子的日志不用回出厂系统**：`QING_CODE=1234 scripts/board-log.sh [now|all|prev|state] [词]`，走控制台，只读。
`prev` 是上次开机的（qinit 存在状态盘 /var/qing/log），`state` 是远程处理器、等着的驱动、声卡、网卡、进程这些的快照。
「回出厂系统」：串口 `/factory`，设置 → 系统。install.sh 默认设备树是 `-screen.dtb`。
口令框能「显示」、mDNS 答 IPv6 的否定（qing.local 不再等 5 秒）也做了，没上板验。
10-20 晚 dragon 定了 ADR 0010：擎是嵌入式操作系统，**设备上不兼容别的 Linux 程序**，只认 wasm app。调试靠**开发者模式**：
状态盘上 `/var/qing/dev-mode` 在就开（`install.sh --dev` 或屏上设置 → 系统点两次，重启生效），开着时串口 `/sh` 进开发盘
（`qing-dev.squashfs`，静态的 busybox、strace，`image/get-devtools.sh` 编）里的 shell，控制台口令用 `dev_code`（1234），能起进程 app；
关着时口令开机随机。右上角一直标着，开关和进出 shell 记账。QEMU 里 `QING_DEV=1` 开，arm64 验收走一遍 shell。
10-20 夜里：有屏的设备第一次开机不靠手机（家上不画配对，没网、没模型的横条点了去设置那一页）；换 Wi‑Fi 的逻辑挪到 qdevice/wifi.rs。
**硬件看门狗**：qinit 一开机就喂 /dev/watchdog0（板子上 qcom_wdt，QEMU 里 i6300esb），30 秒没喂硬件重启；内核卡死、qinit 没了靠它。
**运行时卡死**（10-21）：运行时在异步执行器上每 5 秒往 /run/qing.alive 写一个往上数的数；qinit 看内容 60 秒不变
（`qing.hang_secs` 可改）就杀掉重起，十分钟卡三次就停喂看门狗让硬件重启。`image/hang-test.sh` 用 kill -STOP 验过。`image/watchdog-test.sh` 在 QEMU 里停喂验过真重启；板子上 `qing.watchdog_stop=<秒>` 同样能验。
**升级包签名**：SHA256SUMS.sig 是清单的 Ed25519 签名，设备只认 /etc/qing-ota 里的公钥（image/ota-keys/，dragon.pub 是真的；
私钥在 dragon 的 Mac 上 ~/.config/qing/ota-signing.key）。QEMU 的镜像多一把测试钥匙（image/out/ota-test.pem），smoke 验了改过的清单被拒。
出板子的包：`scripts/ota-pack.sh`。
**掉线重连、续租**（10-21）：`qnet::keep` 每 10 秒看网卡的载波，断了照最后一次的配置重连（10 秒起翻倍，最多 5 分钟；
开机就没联上、只有链路本地地址的也算断），租约过半续租；屏上「没有网络」跟着变。`image/wifi-reconnect-test.sh` 在 QEMU 里
用开发者模式的 shell 当路由器那头（udhcpd、杀 hostapd 再开）验过。板子上还要拔一次真路由器看。
**恢复出厂**（10-21）：设置 → 系统点两次，或串口 `/reset 确定`。写状态盘上的 reset-requested 再重启，qinit 开机时
（运行时开账本之前）删掉状态盘上除固件、modem、日志、数据盘、开发盘以外的一切。smoke 第三次开机验过。
**断电**（10-21）：要留的文件都走 `qcore::write_atomic`（临时文件、刷盘、换名、刷目录）：Wi‑Fi 口令、模型 key、loader.conf、
启动项、升级包、app 数据、modem 存的文件。启动分区（FAT）平时只读挂，记「启动成功」、升级、回出厂系统、试装日志那一下才换成可写。
`image/powercut-test.sh` 在 QEMU 里随机 kill -9 八次再开机：状态盘、账本、启动分区都好。板子上还要真拔几次电。
做嵌入式操作系统还缺的（10-20 排的）：不靠出厂 Debian 的独立安装（要 dragon 一起定分区）。
**10-21 转正了**：板子开机默认进擎（`EXTRA=console=ttyGS0,115200 install.sh --default --dev`）。控制台在 USB 串口上：
Mac 读写 `/dev/cu.usbmodem1101`（Gadget Serial），开机日志、`/sh` 都走它。上板验过：`/sh`、启动分区只读、qing.local 不等、
卡死杀掉重起、硬件看门狗、`/factory`、控制台重启（当天修了：屏上、控制台要重启时运行时卡在读串口的线程上退不出来）。
装新版：出厂系统里装（先 `/factory` 回去），或者控制台在线升级（`scripts/ota-pack.sh` 出包，Mac 上 `python3 -m http.server` 递出去，`/api/ota` 再 `/api/reboot`；10-21 上板验过）。
下一步：板子上验恢复出厂（在线升级 10-21 验过：正常包、坏包三次后退回老槽都走通；掉线重连 10-21 自然发生过一次；拔电 10-21 验过，修了账本最后一条会丢）。在线升级的退回 10-21 修了：只写 `default qing-b*` 会一直选坏掉的 b，改成启动项带 sort-key、version，`default qing-*`（ota.rs 开头）；独立安装（分区方案要 dragon 定）。
**麦克风**（10-21）：耳麦口录不到，出厂系统也录不到，耳机检测的中断一直是 0（hardware.md「2026-10-21 麦克风」）。
qaudio 能单独配录音端 `[audio] capture`；板子上录音没开。要用录音先插 USB 声卡。
10-21 晚**家庭时光屏三端做全**（apps/family/README.md）：服务端从 Python 换成 Rust（`apps/family/server`，axum，crate `family-server`）：
家庭、邀请码、成员口令、屏的六位配对码（用一次就换），口令只存散列；计划带版本号，屏每分钟问一次，没变回 304；
屏到点回传 `fired`，响了半小时没人点、屏半小时没联网、确认了、爸妈捎话，都推到子女的 Bark。网页子女端改成登录用。
`apps/family/ios` 是 SwiftUI 的子女端（xcodegen 出工程），「今天」照设计站的手机稿。屏这边加了配对（设置项 `QING_FAMILY_CODE`）、
每周几的提醒、照片说明、今天那页的「全部 / 爸爸 / 妈妈」、「联系家人」卡上点一下就捎的三句。`apps/family/server/dev.sh` 给脚本起服务端、建家庭；
`apps/family/demo.sh` 现在走真服务端，全过。这台 Mac 没装 iOS 模拟器的运行时，iOS 只编过，没在模拟器里跑过。
10-21 夜里 dragon 定：**家庭时光屏是第一个产品，照设计图像素级做**，系统做不到的一起定方案再补。设计图在设计站（要登录），
三张原图存进 docs/research/family-display-design-2026-10-10/preview/。dragon 选的：开源近似字体、按宽缩（竖向收空白）、
夜里照设计稿深色底自己做一版、素材从设计图切。为它做了 ADR 0014：版面多一种写法**设计稿**（`design = "layouts/x.toml"`），
每个元素写位置、字体、颜色、效果，动态的字从常驻卡的**字段**取（`Card::with_field`，`{next.time}`）；qui 多了按坐标摆的层、
带透明和遮罩的图、渐变框、毛玻璃、字的柔光和转角度、按角色选字体（`qui::Font`：黑、宋、楷、手写、大数字）。
字体目录整个载入（`[screen] fonts` 默认 `/usr/share/qing/fonts`），新字体 image/get-fonts.sh 拉、image/font-subset.py 裁到常用字。
family 的三个版面、夜里三份（layouts/make-night.py 换色出来，别手改）、提醒浮层（设计稿的 `[overlay]`）都照设计图写了；
素材 apps/family/assets/cut.py 从设计图切；`QING_SHOTS=目录 cargo test -p qscreen family_design` 出图，
`python3 -I apps/family/compare.py 目录 clock-hub` 逐元素比（数在 docs/research/family-pixel-2026-10-21.md）。
控制台加了 `/api/screen`（开发者模式下取真屏的 PNG）。升级包（scripts/ota-pack.sh）带上数据盘，设备写进状态盘。
同一夜加了「问 AI」（dragon 给的图，只留语音）：三个版面底下第三个绿按钮 `tap = "sys:ask"`，系统画在听、等回答、回答、没连上四个画面
（`qscreen::view::ask_screen`，状态 `follow_ask` 跟总线走），「说完了」是新的 `Event::Done`。识别后端（#1）和 USB 麦克风没到，板子上还用不了语音。
10-23 dragon 定：**服务端和 iOS 子女端搬出擎的仓库**，在平级的 `../family-moments`（自己一个 git 仓库）；擎的仓库只留屏那一头（`apps/family`）。
`apps/family/` 的 demo、play、tour、real-day 用 `with-server.sh` 去那边起服务端（`FAMILY_MOMENTS` 可改路径）。
10-24：设备上的程序换成 musl 静态链接，运行时用 mimalloc（ADR 0015）。**所在地是设备设置**（ADR 0016，dragon 定）：
`device.place` 存地名和经纬度，屏上「设置 → 家在哪」用拼音搜、控制台「家在哪」也能设，没设时家上挂横条；
app 清单写 `location = true` 才能用 `host::location()`；天气样板改用它，`QING_HOME_CITY` 拿掉了。开发机、QEMU 在 `[device] place` 写。
**10-22 可信路径和模型路由**（按网页「操作系统十问」第 10 问）：按键单开一条通道（`bus::Keys`），守门人只从它认确认，
总线上的 `Button` 不算；大脑的账本只读（`store::ReadOnly`）。角色能绑一串后端（`chat = ["main", "home"]`），调不通换下一个，绑错名字报错。
wasm app 自己联网进账本（ADR 0006 补记）。大脑拿到的模型服务只能 `complete`（`ModelCaller`）。识别接上了：录音 → `Recorded` → 模型服务 `listen` → `Heard`，后端是 OpenAI 兼容的 `/audio/transcriptions`（假服务端测过，没用真 key 跑过；`.env` 要 `QING_AUDIO_KEY`，配置见 MODEL.md）。ADR 0011：模型服务归操作系统（dragon 10-22 定）。
板子上不可逆的确认现在只能走控制台网页的键（`[console] keys = true`）；dragon 定了接 Modulino Buttons，要他在场插线、刷 MCU；步骤在 hardware.md「接实体键」。
守门人拆成单独进程等外来 agent 要来再做，设计在 ADR 0012（提议）：拆出去的是守门人、账本、app 宿主、桥、模型服务，大脑和几张脸留在运行时。agent 能往屏上放卡了（`qing.show`，ADR 0009 补记）。语音这张脸从 `mind.rs` 挪到 `qcore::voice`（issue #2）：`Heard` 先到它，放行的变成 `Request` 给大脑；大脑只读 `VoiceState`（静音、在听）。dragon 定了不做：页上的按钮进账本、每天打扰的总次数。10-22 下午：agent 能读前台的页（只读，ADR 0009 补记）；家庭时光屏有了「全部 / 爸爸 / 妈妈」；按 A 开始听叮一声；装带版面的 app 时控制台问「家用它的版面」（ADR 0008 补记）；真模型跑出「这周」只查两天的毛病，日程现在认这周、下周。识别推荐硅基流动（MODEL.md）。出门前检查做了两步（dragon 10-22 定的顺序）：角色能限最远出到哪（`[model.reach]`）；app 在结果里标 `_private`，发去局域网、云上之前替成 `<私事>`（APP.md）。本机小模型找私事没做。Agent Harness（ADR 0012）等 dragon 再谈；模型服务按 ADR 0011 留在运行时。issue #3 定了：设备上不带编译器，换 wasmtime 的升级前在开发机重新打包后装的 app；开机起不来的 app 跳过并提示（APP.md）。
10-22 晚按调研（docs/research/agent-design-2026-10-22.md，参考 OpenClaw、Hermes、Codex、Pi、Goose、Claude Code）做了**系统 agent 的精简框架**（ADR 0013，dragon 定）：
`mind.rs` 拆成操作表（`mind/ops.rs`）、主循环（`mind/turn.rs`，一百多行）、拦截点（`mind/hooks.rs`）；提示分两块，时间、屏上的页、最近做过的事、相关记忆放进回合上下文（`Message::Context`），系统提示不变；
提示词挪到仓库根的 `agent/`（agent 包，编进运行时，`[mind] pack` 能换）；每个回合一份全文记录（账本库旁边的 `transcripts/`）；
记忆分常驻（上限 2,000 字）和带日期（`until`，对得上才带，过期不带）；账本每条记 agent 包和模型。放到后面的：长任务、agent 包单独下发、看记录的页面、向量检索、后台复盘。
10-24 开始做语音（docs/research/voice-2026-10-24.md）：结构是分段的，识别和合成在两头，中间是文字。`speak` 角色加回模型服务（ADR 0004 补记），
系统要说的话运行时切句、一句一句合成、一句一句放（音频进程的 `play`），按 A 或 C 丢掉没放的；`speak` 要绑了才用。有私事的句子不发去合成。
下一步：说话进来的回合答得短（agent 包）、QEMU 接 Mac 的麦克风（`-audiodev coreaudio`）、真 key、上板。
10-29 到 10-30 做了**主题**（ADR 0017）：控件 / 主题 / 形态三层；主题是一张名字表（颜色 15 个、三种圆角、阴影、按钮和卡的画法、三种字体、九个字号），
`[screen.theme]` 按名字换，读完查底线（对比度 4.5、最小字号）。10-30 dragon 定**默认主题照 iOS 对齐**（系统色、平的胶囊按钮、白卡分组列表、
彩色图标块、绿开关；拉丁字母和数字用 Inter，汉字思源黑体；SF Pro、苹方、SF Symbols 条款不让用）。自己的规矩和 Apple 冲突时照 Apple。
最初的纸色凹凸那套留成 `Theme::RAISED`。页多了图标（`qtypes::page::Icon`，28 个名字，系统画）、小标签、进度条、开关、横线五种控件。
玻璃（`El::glass` / `sheen`：虚化、半透明底、亮边、高光）只用在盖着照片的地方：照片优先的按钮、要人的浮层。入口栏是浮着的玻璃胶囊
（竖屏贴屏底，横屏在顶上那条中间）；顶上一条钟和状态；子页圆返回钮、标题居中；卡头是彩色小方块加 app 中文名加时间。
开机、关机黑底，标记是黑洞加一个被吸进去的人（像 Q），`kit::mark`。天气页照 iOS 天气。
板子换成默认主题（qing.toml 的 `[screen.theme]` 注释着，时光屏那组留在下面）。画屏超过 100 毫秒记 `[screen] 一帧`：
板子上版面 260–360 ms，设置 100–210 ms，要人的浮层 580–750 ms（整屏虚化约 300 ms 是大头；dragon 说先不再提速）。
远程点屏 `/api/touch` 能用，设置页待一会儿自己回家，一串操作要连着发。
还没做：装 app 时问要不要用它的版面；单 app 产品藏设置入口；图卡当「自己画」的出口；提示音（听、说的后端还没有）；字体（dragon 说先不管）。
10-31 定了 **板子、机型、产品** 三个词（ADR 0020，CONTEXT.md）：板子是 UNO Q；机型是板子加外设（桌屏 `desk`、开发机上的 `qemu`），
配置在 `image/machine/<机型>/qing.toml`；产品是机型加预装的 app 和默认设置（家庭时光屏 `family-display`），在 `image/product/<产品>/qing.toml`，
出镜像时接在机型的后面（`PRODUCT=family-display image/docker/build.sh`），两边写同一张表就报错。不给产品就用机型的配置，默认主题，验收用它。
时光屏的主题从两个机型的配置里挪进了产品；`apps/family/tour.sh`、`play.sh` 要先出时光屏的镜像。
10-31 晚定了第二个机型 **VibeDuck**（目录 `vibeduck`，产品中文名小黄鸭）：照 XGO-Duck 的硬件，设备上只跑 Rust（参考 Pollen 的 microduck）。
**策略**（小网络）在鸭子的 wasm app 里跑，前向计算自己写；系统只加两个接口：按固定频率调 app、和 MCU 收发二进制帧。方案在 ADR 0021。
10-31 夜里**仿真走起来了**（`sim/vibeduck/`，ADR 0021 补记）：`sim/vibeduck/get.sh` 拉 XGO 的模型文件和策略到 image/out/vibeduck，
`uv run sim/vibeduck/duck.py --check` 验 XGO 的八个策略（走、转头、坐下站起、踢球、翻跟头、叼东西、爬起来、轮滑），十六项都过；`--video` 录一圈看（MuJoCo 的窗口在 macOS 27 上崩溃）。
舵机照训练的 BAM 模型算力矩；控制回路是 Python 加 onnxruntime 的对照，设备上要换成鸭子 app 里的 Rust。
八个策略结构一样，只是站姿和命令那几格的意思不同（表在 sim/vibeduck/README.md）。
10-31 深夜做了**第 2 步**（ADR 0021 补记「第 2 步」）：MCU 的帧（`qbridge::frame`、`qbridge::link`，`[bridge] mcu`，串口、unix socket 或 `tcp:`）；
系统两个接口：清单 `rate_hz` 让系统用单独的线程定频调 `qing_tick`，`mcu = true` 给 `mcu_send / mcu_recv`（一台设备一个 app），「全部停下」直接转给它（docs/APP.md「动身体」）。
**鸭子 app** `apps/duck`：build.rs 从 image/out/vibeduck 的策略文件取权重编进去（没拉就说没有策略），前向计算自己写（wasm 向量指令），
控制回路照 XGO 运行时（姿态滤波、平滑、摔倒爬起来），能力走、停、坐、站、踢、翻、叼、转头、放松、状态，都是本地档。
`sim/vibeduck/mcu.py` 让仿真当 MCU，`sim/vibeduck/e2e.sh` 起仿真和运行时、按 e2e.txt 说话、七项检查，全过。
dragon 定了：没屏的鸭子用热点配网，不做蓝牙（ADR 0021 第 9 条）；鸭子镜像不带字体。
10-31 到 11-01 做完了**到货前的准备**（ADR 0021 补记「到货前」）：机型目录 `image/machine/vibeduck/`（`MACHINE=vibeduck ARCH=arm64 image/docker/build.sh`，没屏、不带字体）；
MCU 固件 `firmware/qduck`（`firmware/qduck/build.sh`，通道 0 走桥协议的字）；擎自己用三根 GPIO 模拟 SWD 刷 STM32（`qbridge::swd`，开机比固件，不一样才刷）；
`image/duck-test.sh` 在 QEMU 里对着仿真走，七项都过；**配网热点** `qnet::ap`（`[net] setup_ap`，擎自己当热点那头：管理帧、四次握手、DHCP、DNS；
配网页在控制台，热点那头来的不要口令），`image/setup-ap-test.sh` 在 QEMU 里三块模拟网卡验（手机是测试盘上的 wpa_supplicant）。产品目录先不建。
11-01：鸭子的控制台口令在配网页上自己设（存状态盘，不进仓库）；零点在舵机自己的 EEPROM 里，擎里也能校（`duck.center`，不可逆档）。
镜像带哪几个 app 由 qing.toml 的 `[image] apps` 选（不写带全部）；鸭子只带 duck，运行时走路时 23 MB。
舵机发热、电池低的保护：MCU 每秒报温度和电压，65°C 放松；鸭子 app 60°C 或电快没了先坐下再放松、推卡（`sim/vibeduck/protect.sh`）。
11-01 真模型（Haiku）对着仿真鸭子说了一轮，修了：取消确认以后追问报 400（调用没有结果）；本地查询、本地没成也要模型说一句；
一句话里有「然后」「再」不走本地意图，本地动作做完接着问模型；鸭子坐着也能直接走、踢、翻（先站起来）；动作带 `after` 排队（模型调动作是立刻返回的）。
要人确认的能力，守门人问人之前先调 app 的 `qing/check`，做不了直接说为什么（鸭子的校准用它）。
识别、合成的真后端走过一个来回（`crates/qcore/tests/voice_real.rs`，地址、型号在 `.env`），鸭子的后端到货后在控制台加（README「听和说」）。XGO-Duck 本身没有麦克风和喇叭（UNO Q、扩展板上都没有），鸭子的声卡先用 M5 Atom（`qatom,0`）。
**硬件到了**照 `image/machine/vibeduck/README.md` 做：出厂系统先走一遍、抄三根 SWD 线和声卡名，装擎（`--try --dev`、USB 主机的设备树），对方向和零点，量定频一次多久（日志每五分钟一行）。

## 待办顺序（2026-10-07 排的）

按"对四个要验证的问题的贡献"和"要不要板子"排。四个问题在 docs/research/harness-or-os-2026-10-06.md 第三节。

板子到之前：
1. longzhi/qing#1 识别和合成的云端后端。板子没有屏，没有它只剩控制台。要 `.env` 里有 `QING_AUDIO_KEY`
2. 真模型的已知毛病（10-12 修了三个：记一下、日程只读、控制台端口）：继续找
3. longzhi/qing#2 把语音这张脸的逻辑挪出 mind.rs

板子到之后：
1. image/board/unoq/first-boot.sh 跑一遍；写硬件清单（部件、总线、归 MPU 还是 MCU、支持到哪），对官方规格和实物。
   8 寸触摸屏先点亮：DRM 出图、evdev 读触摸。qui 和小屏在 QEMU 里已经跑通，真屏上看字号和触摸
2. Wi‑Fi（ath10k + iwd）。擎只跑在自己的镜像上，没有退回出厂系统这条路
3. 配件一个一个接：声卡、灯环、距离。实体键暂时没有：不可逆档只认实体键，没有键就做不了不可逆的事。
   没键期间 qing.toml 开 `[console] keys`，控制台网页的 A/B/C 算实体键（屏上点的不算）。接上真键改回 false。桥的协议要不要改通用，接第二个配件时再定
4. 电源管理：先定电池板怎么接、电量从哪读，再写设计（操作系统给什么、运行时的策略、MCU 管唤醒），再实测
5. 计时持久化（写到 app 数据目录，起来读回，过点的补发；对时之后按真实时间重算）；管理操作记账
6. 开始记四个问题的答案
7. 跑两周之后：真模型回归集。用例从账本和抓到的 bug 里来，只对结构（调了什么、问没问、记没记），不进 CI

设备离开家之前：日志持久化、key 的保护、状态盘加密。

等触发再做：外来 agent、多设备、多用户、
换系统 agent、Slint、judge 角色。


## 之后

### 2026-10-30 屏的回家和调暗

10-30 dragon 定：家占整屏时按住 3 秒进设置，按着时手指周围画进度圈（`view::hold_tick`）。
不在家时 60 秒没人碰屏就回家，打字时 3 分钟（`view::idle_home`）。系统画面、守门人在问、要人的卡不回。一串远程操作要在一分钟内连着发。
调暗也是 dragon 定的，不关屏：白天五分钟没人碰调到七成，夜里免打扰时段三成。要人的卡、说话、有人走近时全亮（`view::dim`）。
有背光就写 /sys/class/backlight（板子上是微雪控制芯片，0–255，最低写 1），没有就在画的时候压暗（`qscreen/src/backlight.rs`）。
屏暗着时第一下触摸只点亮，不执行（`View::waking`）。远程点屏 `/api/touch` 的 `hold` 按 3.2 秒。
10-30 晚上了板子（b 槽）：认到背光 `0-0045`，按住 3 秒的圈和进设置都验过。
60 秒回家之后 `/api/screen` 回「屏没画出来」，接着控制台连不上。dragon 随后关机，原因没查。

### 2026-11-02 Atom 在鸭子上的供电

查了 UNO Q 和扩展板 V1.1 的原理图：UNO Q 的 USB‑C 当主机时不给 5 V，扩展板只接 VIN。
Atom 要从扩展板的 CN2（5 V）另接，到货清单里写了接法。

### 2026-11-02 屏的回家和调暗上板

10-30 那次「屏没画出来」找到了原因：截图的 PNG 在画屏线程里编，板子上一张要 1.6 秒。
排版 0.35 秒加上编码，正好超过截图接口等的 2 秒。家上照片多时编得慢，所以有时好有时坏。
画屏线程没有卡住，只是每次截图多转 2 秒。现在画屏线程只留一份像素，PNG 由要截图的线程编。改完连着截 135 次都成功。
这次控制台一直能连上。10-30 说的「控制台连不上」没有再出现。
板子上验过：按住 3 秒进设置，60 秒没人碰回家，五分钟没人碰调暗，暗着点一下变亮。
背光的数和眼睛看到的亮度不成正比：七成（179）、四成（102）dragon 都看不出暗。
dragon 看过定了白天一成半（38），夜里改成 5%（13），不然夜里比白天亮。
Wi‑Fi 一个多小时断一次（`PREV_AUTH_NOT_VALID`），每次自己连回来了。

### 2026-11-02 鸭子上说的话都交给模型

本地意图只看字面。打字「别往前走了」对上了「往前 走」，仿真里鸭子往前走了 12 厘米。
识别本来就在云上，要 1.8 到 2.4 秒。本地意图只省模型那一段。
先加了 `[mind] spoken_local`（只管说的话），同一天换成 `[mind] local_intents`：鸭子上本地意图整个不走，说的、打的都交给模型。
默认照旧，桌屏不变。急停靠实体键。否定词表没做：那也是死规则，「甭走了」这种总会漏。
量过模型那一段：Haiku 对着仿真，打字到第一个动作 1.1 到 1.6 秒。加上识别，一句话 3 到 4 秒动起来。
关掉以后真模型把「别往前走了」调成停下，鸭子没动。假模型下仿真端到端九项照样过。

### 2026-11-02 计时器测试偶发失败

`qcaps` 的 `timer_persists_and_cancels` 六次挂一次：`real.rs` 的测试会清空 host 的全局数据，它没排队。
测试排队用的锁挪到 crate 一级，两边共用；计时器测试开头自己清干净。连跑 30 次都过。

### 2026-11-02 调试串口接上了

主机模式以后没有 USB 串口，开发者模式的 shell 一直进不去。今天用 1.8 V 的 USB 转 TTL 接上了 JCTL。
接 4、6、7 三个脚，115200。擎的终端、`/sh` 都能用。读到 `qing.slot=b`、`console=ttyMSM0,115200`。
接法和坑在 image/board/unoq/hardware.md「2026-11-02 调试串口」。

### 2026-11-03 POWER 键、免打扰时段、串口 SysRq

- 桌屏的免打扰时段原来空着，夜里调到 5% 一直不会发生。dragon 定成 22:30 到 07:00（#34）。
- POWER 键按一下，屏上问关不关（#35）。板子上验过：问话、取消、点关机都对。
  但关机断不了电，约 30 秒后看门狗把它重启。原因和下一步在 image/board/unoq/AGENTS.md。
- 升级时状态盘突然只读，重启后黑屏起不来。串口转接头只插着板子、没插 Mac，线悬空。
  一次开机三十多次 `sysrq: HELP`，杂波被当成 BREAK 加一个键。板子内核关掉串口 SysRq（#36），新内核上 0 次。
- `image/docker/build.sh` 看到 `image/out/unoq/Image` 在就不重编内核。改了 kernel.config 要先删它。
- 升级和重启要分两步：先看到升级成功再重启。这次连在一起，升级失败也重启了。

### 2026-11-03 样板挪进 apps/samples，apps/README 列出谁预装

- 七个样板（假数据或演示用）和真 app 原来平铺在 `apps/` 下，看不出哪个是真的。
  样板和 `qcaps` 挪到 `apps/samples/`。镜像里不变，都在 `/apps/<名字>/`。
- dragon 还想按机型、产品分目录。没这样做：归属已经写在 `[image] apps` 里，再按目录分就记了两处（ADR 0020 第 6 条）。
- 改成 `apps/README.md` 里一张表：每个 app 是什么、哪个机型预装。表由 `scripts/apps-table.py` 从清单和配置生成。
  `boundary-lint.py` 查表和配置对不对得上。
- 验过：255 个测试、两个 lint、`demo-day.sh` 七场景、`sim/vibeduck/e2e.sh` 九项。镜像没出：只改了 `build.sh` 选 app 那段，单独跑过三个机型的选法。

### 2026-11-03 摇杆：人直接开鸭子

- 说话、打字都交给模型，要 1 到 4 秒才动，也不能边走边改方向。XGO 有网页摇杆，Microduck 带手柄。
- dragon 定：做手机端，放在擎外面的仓库；不做网页上的摇杆，不做蓝牙。设备这头先做好接口（ADR 0021 补记「人直接控制」）。
- 清单 `stick = "开着走"` 的 app 收摇杆。控制台 `POST /api/stick` 收四个数，不进大脑，转给 app。
  全部停下以后不转。一次驾驶账本记一条。鸭子每个值只走 0.5 秒。接口写在 docs/PHONE.md。
- 前面跟 dragon 说「没 Wi‑Fi 时连鸭子的热点也能开」，说错了：热点那头只给配网页。ADR 里写了，在外面开以后再定。
- 验过：256 个测试、两个 lint、`demo-day.sh`、`sim/vibeduck/e2e.sh` 九项、新的 `sim/vibeduck/stick.sh` 六项（连跑三次）。

### 2026-11-04 摇杆随时能开；iOS 手机端

- dragon 说什么时候都该能遥控鸭子。原来全部停下以后要按「继续」才能再开。
  现在停下只打断正推着的这一次：人一直推着不转，松手再推就转（ADR 0021 第 4 条）。停下还是停住 agent 和 app 自己的事。
- `/api/apps` 也列出开发机上 `--app` 给的 app：手机端靠 `stick` 找能开的 app。
- 手机端放在平级的 `../vibeduck-ios`（SwiftUI，xcodegen）。dragon 定先做 iOS，不做 Android。
  横着拿：左拇指管走，右拇指只管转。拇指落在哪里摇杆就在哪里。右上角「停」是全部停下。
- 验过：256 个测试、两个 lint、`demo-day.sh`、`e2e.sh` 九项、`stick.sh` 八项（连跑三次）。
  模拟器里的手机端对着仿真鸭子：走了 0.4 米、边走边转、推着时停下就停住、松手再推又走、断了显示「正在找鸭子」。
- 没做：真机、真鸭子；在外面用鸭子的热点开（要每台一个热点口令，ADR 0021 第 5 条）。

### 2026-11-04 账本只记以人的名义做的事

- dragon 说账本和日志差不多，大多数行没用。账本里有七种 `system.*` 行，不是以人的名义做的。
  大脑每回合拿最近 5 行，这些行（比如摇杆）把有用的挤出去了。
- dragon 选：七种 `system.*` 行改写日志，不另开一张表（ADR 0022）。联网的日志不写地址。
- 代价：日志不持久，录音、通话、shell 进出的记录重启就没了。ADR 0018、0019 的「账本里有记录」变弱了。
- 验过：256 个测试、两个 lint、`demo-day.sh`、`e2e.sh`、`stick.sh` 九项。`image/smoke.sh` 改了查法，镜像没出，没跑。

### 2026-11-04 账本以后并进日志（方向）

- dragon 说撤销没什么场景，多用户、外来 agent 大概率不做，擎是私有专用的嵌入式系统。
- 定了方向（ADR 0023）：日志持久化做好以后拆掉账本。守门人放行写日志，「最近做过」从回合全文记录里拿，撤销去掉。
- 代码没动。之前我说一次性授权靠账本数，说错了：它在 `grant_uses` 表里。


### 2026-11-04 盘点还要补的地方

- dragon 问擎的完成度。agent 这一半比较完整，嵌入式系统这一半还差得多。
- 记在 AGENTS.md「以后做」：日志持久化、key 的保护、状态盘加密（原来就有）；新加长时间跑的验法、语音真环境验、小黄鸭到货验。
- 守门人拆成单独进程、独立安装还在「等 dragon 再定」。

### 2026-11-04 本地听命令词，云端听整句话（方向）

- dragon 看了曼波电子狗和小智。定：要有基本的本地语音，云端也要快、要好。
- 曼波离线只认固定的词。小智快是因为每一段都流式。擎现在估算要 5 秒以上，没实测。
- 写了 ADR 0024：命令词在本地认，不进大脑，和摇杆一样转给 app；整句话上云，改流式。CONTEXT.md 加「命令词」。
- 我的建议写在 ADR 里等 dragon 改：鸭子在 Atom 上用 ESP‑SR 认命令词；命令词一直听；流式识别量完再定哪家。代码没动。

### 2026-11-04 语音：边说边传、提示音、命令词（ADR 0024）

- 量了原来的网关：五个合成型号第一块都在 2.5 秒以上，慢在网关。dragon 定直连阿里云百炼。
- 加了 `realtime` 后端：识别边说边传，说完发 `commit` 就出字；合成一句一次，连接接着用。WebSocket 挪到 `qnet::ws`，和通话共用。
- 音频进程开口以后每 100 ms 交一段声音，运行时边收边送。不成就整段再认。
- 16 个字以内的句子存下来，下次在本地放；开机先存三句常说的。
- 命令词改了设计：不加清单的词表，用本地能力没有槽的句式，一字不差才做，过守门人，不问模型。
  ADR 0024 原来用了「口令」这个名字，和控制台的口令撞了，改成「命令词」，文件也改了名。
- 没做：大脑边出字边切句（省半秒左右，还会把「好的」念出来）、打断、Atom 上的 ESP‑SR。
- 验过：测试全过、两个 lint、`words.sh` 六项。没验：真的百炼（没 key）、板子（连不上）。

### 2026-11-04 边出字边切句、插话（ADR 0024 第 6、7 条）

- dragon 问上一段没做的两件能不能做。能做，都做了，都只在开发机上验过。
- OpenAI 兼容和 Anthropic 两个后端加了流式回答。大脑边收字边切句，一句等后面又出了一句才先说，最后一段走 `Say`。
  调能力前的「好的」压着不念：后面跟的是能力调用。
- 插话：音箱放的声音交给回声消除当参考，麦克风的声音消过回声再断句。设备说话时人开口 0.3 秒，就停下来听。
  配置 `[audio] barge`，默认关：真房间里没验过，喇叭和麦克风近，可能自己打断自己。
- 验过：测试全过、clippy 没有新的、两个 lint、`demo-day.sh` 七场景、仿真 e2e、stick、words。
- 没验：真的百炼（没 key）、板子、真房间里的插话。

### 2026-11-04 百炼用新加坡区

- 我们在海外。dragon 定用阿里云国际站的新加坡区，不连北京。
- 识别、合成两个实时型号新加坡区都有，接口一样，只换域名。key 和北京区的不通用。
- 代码没改逻辑：地址本来在配置里。改了 docs/MODEL.md 的例子、真走来回测试的默认地址。

### 2026-11-04 百炼真跑通了

- dragon 在国际站开了新加坡区的 key，放进 `.env`。
- 第一次跑报 401：我这边的 main 是旧的，测试还连北京。北京区不认新加坡区的 key。更新以后就通了。
- 量到的数：合成第一块 0.28 秒，接着用连接时 0.13 秒；说完以后 0.17 秒出字。原来的网关第一块要 2.5 秒以上。
- 板子上还没量。

### 2026-11-04 量一整轮

- 开发机上起整台擎，Mac 的 `say` 念的问话当麦克风，识别、合成、对话都走百炼新加坡区。数在 docs/MODEL.md。
- qwen-plus：说完到出声 0.8 到 1.8 秒。qwen3.6-flash：2.5 到 3.5 秒。识别加合成都不到 0.4 秒，剩下的是「想」。
- 发现两件事：`.env` 里的 Claude key 失效了（Anthropic 回 401）；qwen-plus 问番茄炒蛋时说「不知道」，没有回答。
- 板子上没量。

### 2026-11-04 用 Claude 再量一整轮

- dragon 换了 Claude 的 key。量了 haiku-4-5（后端默认）、haiku-5-5、sonnet-5-5，数在 docs/MODEL.md。
- 说完到出声 1.4 到 3.5 秒，比 qwen-plus（0.8 到 1.8 秒）慢。识别加合成照旧不到 0.4 秒。
- 番茄炒蛋：haiku-4-5 说「我是设备助手，没有这个功能」，和 qwen-plus 一样不答。大一些的型号都答了。
  多半和 `agent/prompts/rules.md` 的「不知道就说不知道」有关，还没查。

### 2026-11-04 常识问题直接答

- 问「番茄炒蛋怎么做」，claude-haiku-4-5 和 qwen-plus 都说做不了。
- 我先说原因在 `persona.md`，说错了：系统 agent 用的是 `system.md`，`persona.md` 只给装进来的 agent 用。
- 改了两处：`system.md` 加一句，常识、做法、故事用自己知道的直接答；`rules.md` 第 4 条改成设备和家里的事不知道就说不知道，不要编。
  agent 包的版本改成 2026.11.04。
- 验过：四个型号（haiku-4-5、haiku-5-5、sonnet-5-5、qwen-plus）都答了番茄炒蛋，几点了也照旧答对。测试、两个 lint、彩排七场景。

### 2026-11-04 对话模型：qwen-plus 主用，Claude 备用

- dragon 同意我的建议：对话用百炼新加坡区的 qwen-plus，最快；Claude 排在后面，主用调不通时换它。
- 改了 docs/MODEL.md 的推荐配置、talk.sh 的例子。Anthropic 后端的默认型号换成 claude-haiku-5-5。
- 机型配置没动：设备上还是假模型，在控制台里换。镜像跟着板子上验过的走。
- 试备用时撞到一个毛病：备用的 Claude 没写地址，沿用了主用百炼的地址和型号。改成只有同一种后端才沿用。
- 验过：开发机上主用答了番茄炒蛋；把主用地址弄坏，换到 Claude 答了。

### 2026-11-04 「不要编」的检查，和查出来的两个毛病

- 加了 `scripts/honest.sh`：真模型问四件查不到的事（明天下午的安排、喜欢吃什么、快递、灯开没开），看它说不知道还是编。
- 三个型号（haiku-5-5、sonnet-5-5、qwen-plus）都没编，都过了。
- 查出两个毛病，都修了：
  - 每轮最后那句回答没记进「最近的对话」。下一轮模型看不到自己答过，把前面的问题再答一遍。
  - 「客厅的灯现在开着吗？」被本地意图当成「灯 开」，把灯开到了 100%。现在是非问句（「吗」「没有」结尾，带「是不是」「有没有」）交给模型。
    「清单上有什么」这种问内容的照旧在本地查。
- 还有一件没改：没配日历时，日程 app 回空的，模型就说「明天没有安排」。应该说没配日历。

### 2026-11-04 日志按天存在状态盘上

- 以前状态盘上只有这次和上次开机的日志。现在 qinit 把 init 和运行时的日志按天存：`/var/qing/log/YYYY-MM-DD.log`。
- 按 UTC 分天，每行带时分秒。一分钟写一次盘，攒够 32 KB 也写。关机、重启、运行时退出前写一次。
- 留三十天，一共最多 64 MB。断电时最多丢一分钟。
- 控制台 `/api/syslog?days=1` 列出有哪几天，`?day=YYYY-MM-DD` 读那一天。`scripts/board-log.sh days` 和 `board-log.sh 2026-11-04` 走这条路。
- 改了一个以前的决定：恢复出厂时日志也删。账本并进日志以后，日志里有人说过的话、做过的事。
- QEMU 里验过：断电 8 次以后日志在状态盘上，文件系统检查干净。smoke 验了重启以后还在、恢复出厂以后清掉。
- `image/powercut-test.sh` 里 docker 镜像的名字算错了（只算了 Dockerfile），两项启动分区的检查一直报 FAIL。改成和 `image/docker/build.sh` 一样。
- smoke 查出 11-04 边出字边切句留下的毛病：后端不认 `stream`、一次给全一个 JSON 时，这一轮没有回答，也不报错。
  QEMU 里假的 Claude 就这样回。现在不是 `text/event-stream` 的回应当一次给全的回答解（OpenAI 和 Anthropic 两种都是）。

### 2026-11-04 账本并进日志（ADR 0023）

- dragon 同意现在做。日志持久化同一天先合进来了，这边不碰 qinit。
- 守门人放行一个能力，写一行 `[guard]` 日志，不写账本了。行里有能力、一句话、痕迹、谁做的、替谁、谁按的键、agent 包、模型。
- 「最近做过」从全文记录里读。本地意图和命令词的 `result` 行加了参数，全文记录的格式升到 2。
- 撤销整个去掉：大脑的撤销、回顾，守门人的两个函数，能力和 MCP 的 `undo`，各 app 的 `undo`。「撤销」现在交给模型。
  计时、日程记一条、家庭屏嘴上加的提醒，没有反着做的能力，现在改不回去。
- 控制台、屏上、串口的账本都去掉了。老设备上的 `ledger` 表留着，不删。
- 假模型学会回顾：问「做了什么」，念「最近做过」。彩排改成存储放文件里，不然没有全文记录。
- 断电验收改成看清单和记忆（记忆在 SQLite 里）。smoke 加了一项：按天的日志里有守门人放行咖啡那一行。
  镜像的脚本没跑，这次没出镜像。

### 2026-11-04 断网、连着跑的验法

- dragon 定先做这个，再补「取消」能力。
- 加了 `scripts/offline.sh`：模型前面隔一个能切换的网关，有三个样子：通、拒（连上就断）、吊（连上不回话）。
- 它查出两个毛病，都修了：
  - 吊着的网要等 40 秒才说话：流式等满 20 秒，再整段问一次又等 20 秒。现在连不上、等超时不再整段问。
  - 说出来的话带链接和英文报错。现在连不上就念「连不上模型，可能是网断了。」，原文只在日志里。
- HTTP 客户端加了 5 秒的建连接限时：Wi‑Fi 掉了，连接请求没有回应，不等满 20 秒。
- 没网时本地的灯照样调。网回来以后不重启，下一句就答了。
- 加了 `scripts/soak.sh`：假模型、假外网，一圈一圈地说话，每 30 秒记内存、打开的文件、线程、存储和全文记录的大小。
- 读代码查出一个连跑几周的毛病：全文记录只在开机时删三十天前的。现在每天开第一个记录时也删一次。
- 记下没改的：
  - 存储里 `model_calls`、`grant_uses` 两张表只增不删，一年约几 MB。
  - 一个 app 一小时推卡超过 6 张（`pushes_per_hour`），人自己定的提醒也不放。连着跑时计时就这样被压住。
- 开发机上跑了 20 分钟、80 圈、六百多回合：没崩，每圈都答了。内存 33 MB 到 36 MB，打开的文件 23 个、线程 28 个不变。
  内存还在慢慢涨，要跑几个钟头才看得出是不是漏。没在板子上跑。

### 2026-11-05 推卡超了上限只画不念

- 以前一个 app 一小时推卡超过 `pushes_per_hour`，超出的卡扔掉，日志写「先不放」，可是以后也不放。
  人自己定的提醒也从这里来，扔了就再也看不到。11-04 连着跑时，计时的提醒就这样不见了。
- 现在超出的卡照样上屏，不念。上限还是防 app 吵人，不再让卡不见。
- 计时样板：到点的卡标 `urgent`（到点的事不攒），`pushes_per_hour` 写 30，和家庭屏一样。
- 加了测试 `crates/qcore/tests/push_rate.rs`：一小时第七张画了，没念。
- 没屏的机型（小黄鸭）只画不念等于没给人。到货以后再看要不要改。

### 2026-11-05 Atom 上认命令词（ADR 0024）

- dragon 想让小黄鸭不用按键也能听话。在桌上那块 Atom 上试了乐鑫的 ESP‑SR，代码放在 `firmware/qkws`。
  试的时候 Atom 刷成试验固件，桌屏没有声卡；qatom 的整片备份在 `~/m5-backup/atoms3r-cam-qatom-2026-11-05.bin`。
- 试了四轮。认词能跑，认得准；增益要从 42 dB 降到 30 dB；单字「停」误认多。数和结论记在 ADR 0024 的补记里。
- qatom 的 `voice.c` 加了两个函数（读双声道、改增益），给 qkws 用，qatom 自己不调。qatom 重编过，大小不变，没刷。
- 没做：和 USB 声卡一起跑，接到 qaudio。舵机响着认不认得出，等鸭子到。

### 2026-11-05 小黄鸭：只转不用力

- 比了 Microduck、XGO-Duck 和小黄鸭，挑出要借鉴的，一项一项做。这是第一项。
- XGO 开机进「Inference only」：策略照算，舵机不出力。到货第一天对方向，这样最安全。
- 鸭子 app 加了 `duck.dry`（「只转不用力」「可以用力」）。这时发给 MCU 的目标都是放松，`状态` 里多出每个舵机现在几度、要它几度。
- 身体是软的，所以这时不判摔倒。第一次仿真里没关它，鸭子一直「正在爬起来」，不听走。
- 回到用力的第一个周期，目标是现在的角度。仿真里验了：放松着走、回到用力爬起来、再走 0.3 米。真鸭子上没验。

### 2026-11-05 小黄鸭：拿起来停腿

- 借鉴的第二项，照 Microduck 的 pickup。以前人拿起鸭子，策略不知道脚离了地，腿一直在空中迈步。
- Microduck 用的是一个在仿真里训练的小网络，权重照它自己的身体训，不能直接用。
  我们在仿真里加了一只手（`mcu.py --lift`），量出两条规则，写在 `apps/duck/src/control.rs` 开头：
  - 拿起来：腿的目标和实际平均差过 0.35 弧度，满 0.2 秒。走路时差 0.11–0.21，手里 0.5–1.0。
  - 放回地上：停在站姿时，两个膝盖撑着身体，比目标差过 0.02 弧度，满 0.1 秒，身体站直。手里只差 0.004。
- 拿起来以后，0.3 秒挪到站姿停着，正在走的命令和排着的动作都不做了，叫它动它说「放回地上再动」。放下以后站着。
- 摔倒的判断一直跑，并且优先。原因：误判成拿着、其实倒在地上时，不能一直停着不爬起来。
  代价：人把鸭子斜过 55° 拿着，它会在手里做爬起来的动作。
- protect.sh 先碰到一次误判：过热歇下来、放松、歪倒以后再叫它走，腿也甩。放松时清掉记录、再等 0.5 秒才判，就好了。
- `sim/vibeduck/pickup.sh` 七项都过；e2e 加了一项「走、转、坐、翻都没当成被拿起来」。真鸭子上没验：真舵机的跟随误差要到货再量。
- protect.sh「没电以后叫它走也不走」偶尔不过：放松后歪倒滑了 5 厘米，正好在线上。和这次改的无关，没动。

### 2026-11-05 小黄鸭：要摔了先放软

- 借鉴的第三项，照 Microduck 的 limp_fall。以前要歪过 55° 满 0.15 秒才算摔，那时舵机还用着力，硬扛着落地。
- 现在用角速度计算重力方向往哪转（dg/dt = -ω × g），往前看 0.3 秒。已经歪过 26°、还在往下倒、0.3 秒后会过 60°，
  连着 3 个周期，就放松舵机。数照 Microduck。只从站好的时候开始看。
- 放松以后等身体不转了 0.2 秒（最多 2 秒），再用力，从落地的样子用 1 秒挪到站姿，然后照旧爬起来。
  Microduck 是降低增益跟着关节往下落；我们的 MCU 只有用力和放松两档，所以是全放松。
- 仿真里比了五种推法（`mcu.py --push`，新加的）：
  - 落地那 2.5 秒，舵机的平均力矩少了 15% 到 50%。峰值差不多。
  - 爬起来晚 0.5 到 1.3 秒：要等身体不转，再挪 1 秒。10 秒里加起来的力矩差不多。
  - 好处不大，Microduck 默认也开着，我们也开着。真机上看舵机发热和齿轮再定。
- 查出拿起来的一个误判：推倒时腿也乱甩，先被当成拿起来，腿一停更站不住。现在躯干正在往下倒、或者歪过 20° 时不判拿起来。
- `sim/vibeduck/fall.sh` 六项都过：两次都在倒地前（44°、50°）放松，6 秒内爬起来，还能走。真鸭子上没验。


### 2026-11-05 小黄鸭：要了什么和做了什么放在一起看

- 借鉴的第四项，照 Microduck 的 robotctl monitor。以前调参时只看得到日志和 `状态` 能力，看不出命令和实际差在哪。
- 运行时加了一个给 app 的函数 `host::watch(json)`：系统只留每个 app 最新的一份现况，控制台 `GET /api/watch?app=` 给出来。
  不进日志，不认 app 的词。
- 鸭子一秒交十次：要它做的（哪一句、摇杆、没做的理由）、命令、实际在做的（哪个策略、用不用力）、为什么不一样、
  身体（歪多少、重力、角速度、拿着没有）、15 个关节要几度实际几度、回路和传感器一秒几次、电池、最热的舵机。
- `scripts/duck-watch.py` 在开发机的终端里画出来。走着时关节差 30° 也正常，所以只在站着不动时标「!」。
- `sim/vibeduck/stick.sh` 加了六项：交得出、15 个关节、回路 50 Hz 传感器 126 Hz、要的是摇杆、推着时在走、没推时没有理由。
- 「策略是文件，不编进 app」dragon 说先放着。

### 2026-11-05 小黄鸭：人开着时人说了算

- 借鉴单里的「谁说了算」。以前摇杆和模型谁后到听谁的：人推着时模型说「走 20 秒」，0.1 秒后被摇杆盖掉，模型却收到「做了」。
  人一松手，app 调 `stop()`，连头的姿势、排着的动作一起清掉。
- 查了 Microduck（robotd）：也不分先后，后到的盖掉先到的，500 毫秒没新值就停。手柄连着时一直发 0，等于盖掉别人的走。
- dragon 定：人开着时人说了算（ADR 0021 第 7 条）。推第一下到松手、或者 2 秒没新值，算人在开。
  这期间走、转头、坐、站、踢、翻、叼都回「人正在用摇杆开，松手以后再做」。「停下」「放松」照做。松手只停摇杆开的那段走。
- 只改了 `apps/duck`。单元测试一项；`sim/vibeduck/stick.sh` 加了一项：推着时说「坐下」，不坐，这一段照样走满 3 秒。

### 2026-11-05 小黄鸭：舵机工具

- 借鉴单里 XGO 的「舵机工具」，dragon 要四件都做。以前查舵机、改号、调增益、设保护，都要接电脑用飞特的程序，或者改固件重刷。
- 读了 XGO 的 `scs_bus.h`、`controller.py` 和飞特 STS 的寄存器表，照着做了四个能力：
  - `duck.servos`「查舵机」：ping 0–253 号，报型号、电压、温度，说少了谁、多了谁。本地档，要放松。
  - `duck.servo_id`「把 1 号舵机改成 12 号」：写 5 号寄存器。一分钟内要查过总线，原来的号在、新号没人用。要按确认键。
  - `duck.gain`「13 号舵机增益改成 KP 40 KD 10」：写 50、51 号，这次开机有效，用着力也能改。MCU 记着，每次用力前再写。
    `duck.gain_save`「…存成…」再写 21、22 号（EEPROM），要放松、按确认键。
  - `duck.protect`「开舵机保护」：19 号写 0x0D（关是 0x04），可以带保护电流（28–29 号）。15 个挨个写、读回来对。要按确认键。
- 和 XGO 不一样的：写 EEPROM 后把锁（55 号）写回 1（飞特的说明要写回，XGO 没写）；保护不用广播，一个一个写好知道谁没写成；
  查总线时顺便读型号和电压。50、51 号在飞特的表里是空的，是 XGO 这么用的，到货用读回来的数对。
- 固件编过（103 KB）。仿真的 MCU 加了寄存器和 `--swap 12`；`sim/vibeduck/servo.sh` 九项都过。真舵机上没验。

### 2026-11-05 小黄鸭：protect.sh 时过时不过

- 连跑六次，三次没过。是两件事：
- 「发热：凉下来以后又能走」是真毛病。坐下放松后鸭子在仿真里侧倒（歪 78°）。再叫它走，重新用力，策略 0.5 秒把身体翻起来。
  翻的时候腿离目标远，「刚交还策略不判」的 0.5 秒刚好过完，就判成了被拿起来。腿一停，鸭子又倒，放软、爬起来，就不走了。
  改成：歪过 20° 或正在往下倒时，清掉记录，重新等 0.5 秒。以前只在最后一步不判，等的 0.5 秒照样在数。加了一个单元测试，旧代码上不过。
- 「电池：没电以后叫它走也不走」是检查不对。放松以后头 2 秒鸭子软下去、歪倒，滑 5 厘米，正好在 0.05 米的线上。鸭子确实没走。
  改成从放松 2 秒以后量，线是 0.02 米。
- 坐下再放松会侧倒，这件事没改。真鸭子放松时会不会也倒，到货再看。

### 2026-11-05 小黄鸭：舵机记录

- 借鉴单里的「舵机病历」，照 Microduck 的 vet book（robotd/src/vetbook.rs）。叫「舵机记录」：病历是比喻。
- 每个关节记：用力多久、转过的角度加起来、最热几度、60°C 以上几秒、四种错（编码器、过热、过流、过载）各报过几次。
  电压的错不记：电池低时一直亮。Microduck 还记电流，我们的 MCU 不读电流。
- 存在 app 的数据里（`servos.json`），有变化一分钟存一次。读不懂的挪到 `servos.bad.json`，不盖掉，和 Microduck 一样。
- 舵机没有出厂编号，按关节记。改号改成鸭子的号时，这个关节换了新舵机：旧的收起来（最多留十份），重新记，马上存。
- 「舵机记录」（`duck.servo_record`）回每个舵机一行，加一句结论：报过错的「建议检查」，60°C 以上过了十分钟的提一句。
- `apps/duck/src/record.rs` 单元测试一项；`sim/vibeduck/servo.sh` 加了五项，重启以后读回来还是上次的数。
- 跑仿真时 pickup.sh 第一次拿起来连着四次没过：是上一条（protect.sh）改出来的。手提起来时身体晃，角速度过了线，
  「重新等 0.5 秒」一次次重来，1.5 秒才判出来。现在只有歪过 20° 才重新等；正在往下倒的照旧只是这一下不判。
  改完 pickup.sh、protect.sh 各连跑三次都过。上一条合并前 pickup.sh 只跑了一次，碰巧过了。

### 2026-11-05 小黄鸭：跑到没电

- 借鉴单的最后一项，照 Microduck 的跑到没电的测试。目的是到货后定「电量低」7.0 伏、「电快没了」6.6 伏。
- `scripts/duck-drain.py` 在开发机上跑：经控制台说话（`/api/say`），随机叫它走、转、坐、站，不翻跟头、不踢球；
  读现况（`/api/watch`），十秒记一行到 CSV。鸭子说「电快没了」就停。
- 最后算几句：跑了多久、到两条线各是第几分钟、走路时比旁边站着的低多少、最热的舵机。
  走路时低多少，每一行走着的只和前后 30 秒里最近的一行没走的比：电池一直在掉，直接比平均数会把先走的那段算高。
- `sim/vibeduck/drain.sh` 八项都过。仿真的电池只按时间掉，走路时低多少在仿真里量不出来（0.02 伏），要到真鸭子上量。
- Microduck 和 XGO 两张借鉴单到这里都过完了。dragon 说先放着的是「策略是文件，不编进 app」。

### 2026-11-05 小黄鸭：换舵机自己认

- 照 Microduck 的 adoption。dragon 定了全自动，不按确认键。
- 放松着、体况里有舵机没回话，过 3 秒鸭子自己查总线。正好少一个鸭子的号、多一个出厂的 1 号，就改成少的那个号。
  没认上 10 秒再查。少了两个以上、或者多出来的不是 1 号，只告诉人，不改：改号写 EEPROM，撤不回。
  同样的结果只说一遍。人在用舵机工具时 10 秒以内不自己查，免得撞上人的下一句。
- 鸭子开机就用力，自己认只在放松时做。所以加了一条：开机后第一帧体况就有舵机没回话，不用力。
  关机换舵机再开机是最常见的情况，这样不用人说「放松」。
- 改完舵机记录重新开始（上一条的 swap）。零点不自己校：要人把关节扳到机械中位，鸭子不知道腿摆没摆正。
  改号那句话里提醒人去校。
- MCU 固件不用改：查总线、改号都是 11-05 舵机工具里做好的。
- `sim/vibeduck/mcu.py` 加了 `--swap-at`：到点拔掉、3 秒后插上 1 号。`servo.sh` 改用它，鸭子那时用着力，手动的流程不变。
- 新的 `sim/vibeduck/adopt.sh` 八项检查，开机换好的情况；放松着拔插在单元测试里。

### 2026-11-05 小黄鸭：调参不用重编

- 照 XGO 网页上的滑块（动作幅度、平滑、姿态滤波）。dragon 确认要做：到货调参时不能每改一个数就重编 app。
- 新的 `apps/duck/src/tune.rs`：十三个数，从 control.rs 的常量挪过来，默认值不变。
  动作幅度、腿和头的平滑、三个滤波、三条电压线、两条温度线、拿起来和放回地上的两个数。
- 说「调参」列出来；「调参 leg_smooth 改成 0.5」当场改，马上存到 app 数据里的 `tune.json`，只存改过的；「改成 默认」改回去。
  每个数有范围。电压的线要 empty_v < low_v < back_v，温度要 cool_c < hot_c，不对就不改。开机读的时候三条线一起看，不按读的先后。
- 值用 text 槽：number 槽只认整数，0.35 说不出来。
- 现况多了 `tune`（改过的），`scripts/duck-watch.py` 最后一行显示。
- 舵机记录里的「60°C 以上算热」不跟着 hot_c 改：记录要前后能比。
- 踢球、翻跟头的平滑和幅度还是写死的：XGO 也是按策略定的，到货先调走路。
- `sim/vibeduck/tune.sh` 八项都过。
- 跑全部仿真时 fall.sh「爬起来以后又能走」三次两次没过，main 上也一样。是检查不对：被推倒爬起来后鸭子朝向变了（约 110°），
  往前走主要走 y，检查只量 x。改成量平面上离开起点多远，只看用力的那段。连跑三次都过，都是 0.30 米。

### 2026-11-05 看看：摄像头拍一张送去看图

- 借鉴单里的「摄像头」。dragon 问 Microduck 的摄像头干什么：主要在鸭子身上认别的鸭子，画面不出鸭子；
  上云只有人看直播和演示，要人同意、亮灯。UNO Q 没有 NPU，擎的推理在远端，所以先做上云的这条，本地找球放第二步。
- 摄像头用现成的：小黄鸭和桌屏插的 Atom 是 AtomS3R‑CAM，qatom 早就出 UVC。不另买。测距（Modulino Distance）以后再说。
- 运行时自带 `qing.look`（ADR 0025）。人要了才拍，一次一张；远端可逆，第一次授权；每次说「拍了一张，送去看了」；照片不存。
- `camera.rs` 从控制台挪到 qcore，控制台的 `/api/camera` 照旧。开发机上设 `QING_CAMERA_FILE` 当摄像头。
- 模型多了「看图」：`Model::describe`，OpenAI 兼容、Anthropic、假模型都会；`ModelService::see` 和识别一样路由、记账。
- 百炼 `qwen3-vl-plus` 开发机上真跑了一次：60 KB 的图 1.0 秒，答得对（`vision_real`，要 `--ignored`）。
- 没在板子上拍过：主机模式下板子认到过 Atom 的摄像头（10-26），没真拍。
- 鸭子里有「看 前面」（转头），在真运行时里「看看前面有什么」被转头抢走：本地闭环只在本地可逆的能力里挑。
  改成在所有能力里比字面，字面最多的不是本地可逆的就交给模型，一样多还是本地的先（`intent::route_local_first`）。
  `qing.look` 加了「看看……有什么」「看看……有没有……」两种长句式。新的 `sim/vibeduck/look.sh` 六项。
- 做的时候我跑错了一条 `git checkout origin/main -- .`，改过的已跟踪文件被盖回 main，照会话里的改动重做了一遍。
- 跑全部仿真时 protect.sh「发热：凉下来以后又能走」偶尔不过，main 上三遍也有一遍不过，和这次无关。
  鸭子坐下放松后侧倒，再叫它走要先爬起来，30 到 34 秒那段有时走不到 0.1 米。没追，记着。
