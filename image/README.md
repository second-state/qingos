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
| `image/listen-test.sh` | app 等连和 mDNS（ADR 0035）：开 echo，Mac 上 nc 连 7342 收发一行，单播问 mDNS，合盖撤端口（先出 `MACHINE=game` 的镜像） |
| `image/screen-tour.sh` | 开机走一遍截图到 image/out/shots/ |
| `apps/family/tour.sh` | 家庭时光屏的巡礼（先出 `PRODUCT=family-display` 的镜像） |

QEMU 里重启就是退出（`image/run.sh` 带 `-no-reboot`）。`QING_DEV=1` 开开发者模式。
