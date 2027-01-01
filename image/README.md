# 镜像和验收

CI 从 2026-10-05 起停着，验收都在开发机上做。动镜像、内核、qinit、联网、升级时，跑对应的那几个。

| 脚本 | 验什么 |
|---|---|
| `ARCH=arm64 image/docker/build.sh` | 出板子镜像（`MACHINE=`、`PRODUCT=` 选机型和产品，ADR 0020） |
| `ARCH=arm64 image/smoke.sh` | 开机验收，Mac 上走 HVF，两分钟 |
| `ARCH=armv7 image/smoke.sh` | 32 位 ARM 的镜像（`ARCH=armv7 image/docker/build.sh`）在 QEMU 的 virt 里开机验收。没有板子，app 解释着跑 |
| `ARCH=riscv64 image/smoke.sh` | 板子 musepipro 的镜像在 QEMU 的 riscv64 virt 里开机验收。纯模拟，十分钟左右 |
| `image/wifi-test.sh` | 两块模拟网卡上走完 WPA2 握手 |
| `image/open-wifi-test.sh` | 在屏上点一个没有密码的 Wi‑Fi（ADR 0086）：连上、拿到地址、说要网页登录；掉线自己重连；口令文件没写 |
| `image/wifi-reconnect-test.sh` | 掉线重连、续租 |
| `image/setup-ap-test.sh` | 配网热点 |
| `image/portal-test.sh` | 登录页 Wi‑Fi 的检测：假网关重定向时串口说要登录、屏上挂横条；真外网时说外网通 |
| `image/weblogin-test.sh` | 在设备上登录登录页 Wi‑Fi（ADR 0079）：假网关要表单填对才放行；点横条开登录页，屏上的键盘填表，放行后页自己关、横条摘掉。写 `gbk`：登录页用 GBK 发。写 `heap`、`dom`：登录页换成一张只要内存的页，验浏览器进程被停下、系统照常。写 `img`：换成一张要很多大图片的页，验页还在。写 `drag`：用手指拖滑块、滚页 |
| `image/watchdog-test.sh` | 停喂看门狗，硬件重启 |
| `image/hang-test.sh` | 运行时卡死，qinit 杀掉重起 |
| `image/powercut-test.sh` | 随机断电八次再开机（x86） |
| `image/boot-fallback-test.sh` | 升级退回，真的 systemd-boot |
| `image/board/cubiea7z/boot-test/run-tests.sh` | 板子 cubiea7z 的 `boot.cmd`（ADR 0060 第 7 条）：和厂商同版本的 U-Boot 2018.07 里换槽、次数用完、一份写坏、两份都坏；有卡镜像就再起一次到内核。要 docker（第一次编 U-Boot） |
| `image/game-test.sh` | 参考机型 handheld：十字键从家里开游戏，看画面、听 880 Hz、菜单层（先出 `MACHINE=handheld` 的镜像） |
| `image/bt-test.sh` | 参考机型 handheld 的蓝牙（ADR 0081）：用 rg34xxsp 的内核和假芯片 `bt-fake`，验从网站装的整条流程（先出 `MACHINE=handheld` 的镜像，再出 rg34xxsp 的内核） |
| `image/market-test.sh` | 集市（ADR 0037 到 0039）：Mac 上起假集市，掌机拉列表、装、要权限的按 A、自动更新、停用、开、卸（先出 `QING_MARKET_URL=http://10.0.2.2:8790 MACHINE=handheld ARCH=arm64` 的镜像） |
| `image/console-switch-test.sh` | 控制台和自动升级的开关（ADR 0080）：不开开发者模式，串口上有 6 位口令、日志里没有；系统页用十字键关控制台和自动升级，端口马上不通；再开机还关着、不自己查更新；点「检查」查一次；打开控制台端口通了（先出 `MACHINE=handheld PRODUCT=update ARCH=arm64` 的镜像） |
| `image/dev-unlock-test.sh` | 开发者口令和更新通道（ADR 0084）：产品拿掉屏上的开关；不是开发者模式时不能换通道，错的口令不认；对的口令屏上问，十字键按「开启」，重启后是开发者模式，能换到 beta；在控制台关掉，重启后存着的 beta 不管用，取 stable（先出 `MACHINE=handheld PRODUCT=update ARCH=arm64` 的镜像） |
| `image/build-test.sh` | 云上编译（ADR 0063）：假的 Claude 调 `qing.build`，没登录出码、拿到令牌、只发五样源码、设备编本机码装上、编不过交回输出、不开开发者模式没有它（先出 `MACHINE=handheld PRODUCT=build ARCH=arm64` 的镜像） |
| `image/make-real.sh` | 真模型下说话做游戏（ADR 0063 第 9 条）：不是验收，看毛病。项目页上新建，说几句话，每句记用时、工具和编译的次数；宿主机上用 `vibeplay pack` 真编。要网、要 key 文件（镜像要带 `[projects]`，agent 包用产品的） |
| `image/project-test.sh` | 项目页和玩着改（ADR 0063 第 6、7 条）：家上进项目页从模板新建、改坏留上一版、退回上一版再编装上、玩着改盖上那一层编好换新版（镜像和上一行一样） |
| `image/listen-test.sh` | app 等连和 mDNS（ADR 0035）：开 echo，Mac 上 nc 连 7343 收发一行，看日志里回 mDNS，合盖撤端口（先出 `MACHINE=handheld` 的镜像） |
| `image/call-test.sh` | 后台收连接、叫人（ADR 0042）：echo 写了 background，开着 block 时从 Mac 叫人，看停下、接着玩、去看看、合盖撤端口，存截图（先出 `MACHINE=handheld` 的镜像） |
| `image/front-test.sh` | 整屏 app 在不在前台（ADR 0082）：echo 起来时问到 0，打开、叠菜单层、合盖、开盖、换到 block，问到的和收到的事件都对（先出 `MACHINE=handheld` 的镜像） |
| `image/nearby-test.sh` | 附近的掌机互相装（ADR 0043）：Mac 上起假集市和假掌机，掌机收下更新的列表、从假掌机装、换过的包不装；Mac 上 curl 从掌机拿包，回家后端口关了；人自己做的（ADR 0087）：问话页按 A 才装、要联网的和同名的不装，推送装的和从附近装的能拿、包里没有记号和本机码（先出 `QING_MARKET_URL=http://10.0.2.2:8790 MACHINE=handheld ARCH=arm64` 的镜像） |
| `image/frame-test.sh` | 640×480 的真彩画面（ADR 0036）：开 color，截屏看不放大、居中、左右各 40 个黑点，右键挪白块；屏 480×320 时 color 起不来、日志说原因（先出 `MACHINE=handheld` 的镜像） |
| `image/robot-test.sh` | 参考机型 robot（ADR 0050）：qinit 起运动进程，对着开发机上的 MuJoCo 仿真站起来、推一下不倒、全部停下、关机前先趴下（先出 `QING_OUT=image/out/robot MACHINE=robot` 的镜像） |
| `image/fetch-test.sh` | 系统 agent 读网页（ADR 0092）：第一次问人，网页里的链接不再问；内网的不取；要跑脚本的交给浏览器进程，脚本也连不到内网；网页里写着要把使用者的名字发出去，假的 Claude 照做，守门人问人，不答应就没出去；没绑搜索的后端时没有 `qing.search`，绑了能搜、能打开搜到的（先出 `PRODUCT=web` 的镜像） |
| `image/workspace-test.sh` | 工作区（ADR 0054）：设备上以 root 跑工作区的那组测试；假的 Claude 调 `qing.run`，用镜像自己的工具盘；关掉 Landlock 时命令不跑。`ARCH=riscv64` 验 riscv64（先出 `PRODUCT=workspace ARCH=arm64` 或 `ARCH=riscv64` 的镜像） |
| `image/always-test.sh` | 常开 app（ADR 0065）：开机进 block 的画面，菜单键不叠菜单层，按键照常给 block（先出 `MACHINE=handheld PRODUCT=always ARCH=arm64` 的镜像） |
| `image/sense-test.sh` | 感知进程（ADR 0066）：编的脸，测试 app 收到感知信号，脸来过、走过，一秒不超过 10 条，信号不进日志（先出 `PRODUCT=sense ARCH=arm64` 的镜像） |
| `image/wake-test.sh` | 唤醒词（ADR 0071）：不按键，录音里说了唤醒词，音频进程认到、运行时收到 `Wake("唤醒词")`、录下后面的话；按 C 静音后不认（先出 `PRODUCT=wake ARCH=arm64` 的镜像） |
| `image/screen-tour.sh` | 开机走一遍截图到 image/out/shots/ |

QEMU 里重启就是退出（`image/run.sh` 带 `-no-reboot`）。`QING_DEV=1` 开开发者模式。

## 别的仓库里的 app

机型配置的 `[[image.git]]` 写一个 app 从哪来：`name`（清单里的名字）、`repo`、`rev`（40 位的提交号）、`dir`（app 在仓库里的目录）。
`image/build.sh` 取到 `image/out/src/<name>`，用那个仓库自己的 Cargo.lock 编成 wasm32，再编成 `.cwasm`，装成和 app 包一样的目录。
换版本只改 `rev`。要预装别的仓库里的 app，用这个，不用 app 包：等连的 app（清单写了 `listen`）只能预装（ADR 0035）。
