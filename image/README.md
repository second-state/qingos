# 镜像和验收

CI 从 2026-10-05 起停着，验收都在开发机上做。动镜像、内核、qinit、联网、升级时，跑对应的那几个。

| 脚本 | 验什么 |
|---|---|
| `ARCH=arm64 image/docker/build.sh` | 出板子镜像（`MACHINE=`、`PRODUCT=` 选机型和产品，ADR 0020） |
| `ARCH=arm64 image/smoke.sh` | 开机验收，Mac 上走 HVF，两分钟 |
| `image/wifi-test.sh` | 两块模拟网卡上走完 WPA2 握手 |
| `image/wifi-reconnect-test.sh` | 掉线重连、续租 |
| `image/setup-ap-test.sh` | 配网热点 |
| `image/watchdog-test.sh` | 停喂看门狗，硬件重启 |
| `image/hang-test.sh` | 运行时卡死，qinit 杀掉重起 |
| `image/powercut-test.sh` | 随机断电八次再开机（x86） |
| `image/boot-fallback-test.sh` | 升级退回，真的 systemd-boot |
| `image/duck-test.sh` | 小黄鸭的镜像对着仿真走 |
| `image/game-test.sh` | 机型 game：十字键从家里开游戏，看画面、听 880 Hz、菜单层（先出 `MACHINE=game` 的镜像） |
| `image/market-api-test.sh` | 集市从头到尾：Mac 上起真的服务端（vibeplay-api 的 `wrangler dev`），`vibeplay publish` 发一个新游戏，掌机拉列表、装上、打开（同一个镜像；要 `~/workspace/vibeplay-api` 和 `~/workspace/vibeplay-sdk`） |
| `image/market-test.sh` | 集市（ADR 0037 到 0039）：Mac 上起假集市，掌机拉列表、装、要权限的按 A、自动更新、停用、开、卸（先出 `QING_MARKET_URL=http://10.0.2.2:8790 MACHINE=game ARCH=arm64` 的镜像） |
| `image/market-api-test.sh` | 集市从头到尾：Mac 上起真的服务端（vibeplay-api 的 `wrangler dev`），`vibeplay publish` 发一个新游戏，掌机拉列表、装上、打开（同一个镜像；要 `~/workspace/vibeplay-api` 和 `~/workspace/vibeplay-sdk`） |
| `image/listen-test.sh` | app 等连和 mDNS（ADR 0035）：开 echo，Mac 上 nc 连 7343 收发一行，看日志里回 mDNS，合盖撤端口（先出 `MACHINE=game` 的镜像） |
| `image/call-test.sh` | 后台收连接、叫人（ADR 0042）：echo 写了 background，开着 skyfire 时从 Mac 叫人，看停下、接着玩、去看看、合盖撤端口，存截图（先出 `PRODUCT=vibeplay MACHINE=game` 的镜像） |
| `image/nearby-test.sh` | 附近的掌机互相装（ADR 0043）：Mac 上起假集市和假掌机，掌机收下更新的列表、从假掌机装、换过的包不装；Mac 上 curl 从掌机拿包，回家后端口关了（先出 `QING_MARKET_URL=http://10.0.2.2:8790 PRODUCT=vibeplay MACHINE=game ARCH=arm64` 的镜像） |
| `image/market-api-test.sh` | 集市从头到尾：Mac 上起真的服务端（vibeplay-api 的 `wrangler dev`），`vibeplay publish` 发一个新游戏，掌机拉列表、装上、打开（同一个镜像；要 `~/workspace/vibeplay-api` 和 `~/workspace/vibeplay-sdk`） |
| `image/frame-test.sh` | 640×480 的真彩画面（ADR 0036）：开 color，截屏看不放大、居中、左右各 40 个黑点，右键挪白块；屏 480×320 时 color 起不来、日志说原因（先出 `MACHINE=game` 的镜像） |
| `image/market-api-test.sh` | 集市从头到尾：Mac 上起真的服务端（vibeplay-api 的 `wrangler dev`），`vibeplay publish` 发一个新游戏，掌机拉列表、装上、打开（同一个镜像；要 `~/workspace/vibeplay-api` 和 `~/workspace/vibeplay-sdk`） |
| `image/git-app-test.sh` | 从别的仓库钉进镜像的 app（`[[image.git]]`）：装上了，开到前台，连 7342 收到 `link.noise`（先出 `PRODUCT=vibeplay MACHINE=game` 的镜像） |
| `image/market-api-test.sh` | 集市从头到尾：Mac 上起真的服务端（vibeplay-api 的 `wrangler dev`），`vibeplay publish` 发一个新游戏，掌机拉列表、装上、打开（同一个镜像；要 `~/workspace/vibeplay-api` 和 `~/workspace/vibeplay-sdk`） |
| `image/screen-tour.sh` | 开机走一遍截图到 image/out/shots/ |
| `apps/family/tour.sh` | 家庭时光屏的巡礼（先出 `PRODUCT=family-display` 的镜像） |
| `image/market-api-test.sh` | 集市从头到尾：Mac 上起真的服务端（vibeplay-api 的 `wrangler dev`），`vibeplay publish` 发一个新游戏，掌机拉列表、装上、打开（同一个镜像；要 `~/workspace/vibeplay-api` 和 `~/workspace/vibeplay-sdk`） |

QEMU 里重启就是退出（`image/run.sh` 带 `-no-reboot`）。`QING_DEV=1` 开开发者模式。

## 别的仓库里的 app

机型配置的 `[[image.git]]` 写一个 app 从哪来：`name`（清单里的名字）、`repo`、`rev`（40 位的提交号）、`dir`（app 在仓库里的目录）。
`image/build.sh` 取到 `image/out/src/<name>`，用那个仓库自己的 Cargo.lock 编成 wasm32，再编成 `.cwasm`，装成和 `.vp` 包一样的目录。
换版本只改 `rev`。要预装别的仓库里的 app，用这个，不用 `.vp`：等连的 app（清单写了 `listen`）只能预装（ADR 0035）。
