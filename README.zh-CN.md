# QingOS

[English](README.md) · 中文

QingOS 是一个 agentic 操作系统，跑在 Linux 内核上。
内核之上全是我们自己的 Rust 代码。QingOS 不用通用的 Linux 发行版。

人和 agent 用同一台设备。模型在云上跑。
权限、确认和日志留在设备上。

## 特点

- **小，而且封闭。** 内核起我们的 init 进程，init 进程起运行时。没有 shell，没有桌面，也不跑别的 Linux 程序。
- **app 是 wasm 模块。** 一个 app 是一个 wasm 模块加一份清单 `app.toml`。app 不能做系统调用，只能用运行时给的函数。
- **agent 通过 app 做事。** 系统 agent 只用 app 提供的能力做事。app 不让做的，agent 也做不了。
- **守门人查每一个动作。** 有的动作要权限，有的动作不能撤回。守门人先问人，再把每个动作写进日志。
- **语音。** 识别和合成在云上做。短的命令对上本地 app 的能力。
- **升级稳妥。** 升级包有签名。设备把它写进另一个系统槽。新系统起不来，设备退回旧的。
- **一个系统，多种设备。** 机型文件告诉系统有什么硬件，比如屏幕、麦克风、按键。产品文件定样子。系统只画设备有的东西。
- **两种语言。** 系统界面有英文和中文。人在设置里换。

## 三类设备

| 设备 | 硬件 | 做什么 |
|---|---|---|
| **平板电脑** | Arduino UNO Q、Media Carrier、8 寸竖屏触摸屏 | 放在家里桌上的屏。第一个产品是家庭时光屏，放家人的照片和动态。 |
| **机器人** | 小黄鸭 VibeDuck，照 XGO-Duck 套件 | 一只小鸭子机器人。会走、东张西望、唱歌，到边上会停。手机 app 控制它。硬件还没到，现在在 MuJoCo 仿真里跑。 |
| **游戏掌机** | Anbernic RG 34XXSP | VibePlay 像素游戏掌机。一款游戏是一个整屏的 wasm app。硬件还没到，现在在 QEMU 里跑。 |

平板电脑每天跑着 QingOS，走 Wi-Fi 升级。

## 试一试

要 Rust。系统的大部分在 Mac 或 Linux 电脑上就能跑，不用开虚拟机。

```sh
cargo test --workspace         # 全部测试
./demo-day.sh                  # 七个场景，假模型、假外网，约两分钟
image/build.sh && image/run.sh # 出镜像，在 QEMU 里开机
```

镜像的脚本和验收测试在 [image/README.md](image/README.md)。

## 目录

| 目录 | 放什么 |
|---|---|
| `crates/qcore` | 核心：总线、agent、守门人、存储、记忆、模型服务 |
| `crates/qmcp` | 跑 app：wasm app、走 MCP 的进程 app、音频进程 |
| `crates/qdevice` | 设备上跑的 `qing` 程序 |
| `crates/qscreen`、`crates/qui` | 屏幕界面和画界面的库 |
| `crates/qconsole` | 局域网里手机用的控制台 |
| `apps/` | 系统带的 app |
| `agent/` | 系统 agent 的提示词 |
| `image/` | 系统镜像、QEMU、机型和产品文件 |
| `firmware/` | 单片机的固件 |

写 app 的库（qtypes、qapp、qfull）在 [qingos-sdk](https://github.com/second-state/qingos-sdk)。
做游戏的工具在 [vibeplay-sdk](https://github.com/second-state/vibeplay-sdk)。
小黄鸭的 app、仿真和固件在私有仓库 second-state/vibeduck 里。

## 再往下读

- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)：系统怎么搭的。
- [docs/adr/](docs/adr/)：决策。文件名就是结论。
- [CONTEXT.md](CONTEXT.md)：用哪些名字，不用哪些名字。
- [docs/HISTORY.md](docs/HISTORY.md)：每天做了什么。
