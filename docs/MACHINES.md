# QingOS 支持的板子和机型

这一页只是清单，出镜像不读它。词的定义在 CONTEXT.md，分法在 ADR 0020、0047。

- 板子和参考机型在 qingos 里。
- 产品的机型在产品自己的仓库里，和产品配置放在一起。qingos 不认那些仓库：产品仓库调 qingos 的工具出镜像。
- 加了机型、挪了仓库，改这一页。

## 板子

| 板子 | 目录 | 用它的机型 |
|---|---|---|
| Arduino UNO Q | `image/board/unoq/` | `desk`、`headless`、`vibeduck`；QEMU 里 `handheld` 也借它的内核 |
| Anbernic RG 34XXSP 的主板（全志 H700） | `image/board/rg34xxsp/` | `game` |
| SpacemiT MUSE Pi Pro（M1，riscv64） | `image/board/musepipro/` | `musepi`、`longmini`（还没上过真板子） |
| Radxa Cubie A7Z（全志 A733） | `image/board/cubiea7z/` | `vibemochi`；起机时借 `headless`（还没上过真板子） |

## 参考机型（在 qingos 里）

给开发和系统功能的验收用，不属于哪个产品。

| 机型 | 目录 | 是什么 | 谁用 |
|---|---|---|---|
| `qemu` | `image/machine/qemu/` | 开发机上的虚拟机，x86_64 | 开发、`image/smoke.sh` |
| `desk` | `image/machine/desk/` | 桌屏：UNO Q 加 8 寸触摸屏和喇叭 | 七场景彩排、产品家庭时光屏 |
| `headless` | `image/machine/headless/` | UNO Q 上没屏的设备，只在 QEMU 里跑 | 配网热点的验收（`image/setup-ap-test.sh`） |
| `musepi` | `image/machine/musepi/` | MUSE Pi Pro 加网线，没屏 | 主线内核补驱动时上板验（`image/board/musepipro`） |
| `longmini` | `image/machine/longmini/` | 码客龙 Long Mini：K1 加 3.5 寸触摸屏、三个键、双麦（屏和键还没驱动） | 产品 orakimini、vibestudy（orakimini 在私有仓库 longzhi/orakimini；vibestudy 在 dragon 的 Mac 上，还没有远端） |
| `handheld` | `image/machine/handheld/` | 掌机，照 `game` 的硬件，只在 QEMU 里跑 | 整屏、十字键、集市、附近、卡上的游戏（`image/game-test.sh` 这几个） |
| `robot` | `image/machine/robot/` | 四足机器人，只在 QEMU 里跑，电机是开发机上的 MuJoCo 仿真 | 运动进程和身体接口（`image/robot-test.sh`，ADR 0050） |

## 产品的机型（在产品仓库里）

| 机型 | 板子 | 产品 | 仓库和目录 |
|---|---|---|---|
| `vibeduck` | `unoq` | VibeDuck（小黄鸭） | second-state/vibeduck 的 `machine/`（私有） |
| `game` | `rg34xxsp` | VibePlay | second-state/vibeplay 的 `machine/`（私有） |
| `vibemochi` | `cubiea7z` | VibeMochi（糯糯） | longzhi/vibemochi 的 `machine/`（私有） |
| `drrobotics-dev` | 还没有板子，在 QEMU（x86）里跑 | DrRobotics（机器人） | longzhi/drrobotics 的 `machine/`（私有） |

家庭时光屏没有自己的机型：它用参考机型 `desk`。产品配置在 longzhi/family-moments 的 `display/product/`。

## 出一个产品的镜像

```sh
MACHINE=../vibeduck/machine PRODUCT=../vibeduck/product ARCH=arm64 image/docker/build.sh   # 小黄鸭
PRODUCT=../family-moments/display/product ARCH=arm64 image/docker/build.sh                 # 家庭时光屏（机型 desk）
MACHINE=../vibeplay/machine PRODUCT=../vibeplay/product ARCH=arm64 image/docker/build.sh   # VibePlay（真机再加 BOARD=rg34xxsp）
MACHINE=../drrobotics/machine PRODUCT=../drrobotics/product image/docker/build.sh            # DrRobotics（QEMU 的开发机型）
```

产品发布时用固定的 QingOS 版本，写在产品仓库的 `product/qingos.toml`（ADR 0089，现在只有 VibePlay）。版本的清单在 docs/RELEASES.md。

产品仓库里有包好这一行的脚本：vibeduck、vibeplay、drrobotics 的 `product/build.sh`，family-moments 的 `display/build.sh`。
它们还给 `QING_OUT`，镜像放在产品仓库自己的 `out/` 下。不给 `QING_OUT` 时，镜像在 qingos 的 `image/out/`。
