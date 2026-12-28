# QingOS

[English](README.md) · 中文

[![boot](https://github.com/second-state/qingos/actions/workflows/boot.yml/badge.svg?branch=main)](https://github.com/second-state/qingos/actions/workflows/boot.yml)
[![许可证：Apache-2.0](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](LICENSE)

QingOS 是给小设备用的 agentic 操作系统，跑在 Linux 内核上。
内核之上全是我们自己的 Rust 代码。QingOS 不用通用的 Linux 发行版，也不跑别的 Linux 程序。

人和 agent 用同一台设备。模型在云上跑。
权限、确认和日志留在设备上。

网站和文档：<https://qingos.korekore.ai/zh/>

<table>
  <tr>
    <td width="50%"><img src="docs/images/home.png" alt="家"></td>
    <td width="50%"><img src="docs/images/stream.png" alt="卡流"></td>
  </tr>
  <tr>
    <td>家。每个 app 在上面放一张卡。</td>
    <td>卡流。订航班以前，agent 先问人。</td>
  </tr>
  <tr>
    <td><img src="docs/images/designed-app.png" alt="自己设计整屏的 app"></td>
    <td align="center"><img src="docs/images/epaper.png" alt="电子纸屏上的一页" width="62%"></td>
  </tr>
  <tr>
    <td>app 可以照自己的设计画整屏。</td>
    <td>同一个系统也画在电子纸屏上。</td>
  </tr>
</table>

这些图是 `crates/qscreen` 的测试画的。要全部画一遍：`QING_SHOTS=/tmp/shots cargo test -p qscreen`。

## 特点

- **小，而且封闭。** 内核起我们的 init 进程，init 进程起运行时。出货的设备上没有 shell，没有桌面，没有包管理器。
- **模型和 agent 归系统。** 人给设备一个模型 key，系统 agent 就能用设备上的每个 app。app 不用自己带模型和 agent。
- **app 是 Wasm 模块。** 一个 app 是一个 Wasm 模块加一份清单 `app.toml`。app 不能做系统调用，只能用运行时给的函数。
- **agent 通过 app 做事。** app 把能力写成 MCP 的工具。系统 agent 只用这些能力做事。app 不让做的，agent 也做不了。
- **守门人查每一个动作。** 每个动作有风险档。有的动作要权限。有的动作不能撤回，每次都要人确认。守门人不调模型，每个动作都写进日志。
- **语音。** 识别和合成在云上做。唤醒词在设备上认。
- **升级稳妥。** 升级包有签名。设备把它写进另一个系统槽。新系统起不来，设备退回旧的。
- **一个系统，多种设备。** 机型文件告诉系统有什么硬件，比如屏幕、麦克风、按键、电机。产品文件定样子。系统只画、只跑设备有的东西。
- **三种 CPU 架构。** arm64、32 位 ARM、riscv64。开发时也能在 x86_64 的 QEMU 里跑。
- **两种语言。** 系统界面有英文和中文。人在设置里换。

## 现状

QingOS 还在开发，版本是 0.2。接口在版本之间会变。
版本的清单在 [docs/RELEASES.md](docs/RELEASES.md)，每个版本验过什么也写在那里。

| 设备 | 板子 | 现状 |
|---|---|---|
| 桌屏 | Arduino UNO Q、Media Carrier、8 寸竖屏触摸屏（arm64） | 每天在真机上跑，走 Wi-Fi 升级。 |
| 电子书 | Kindle Paperwhite 第一代（i.MX50，32 位 ARM，256 MB） | 在真机上起来了。电子纸、触摸和在线升级能用。 |
| 个人 agent | 码客龙 Long Mini（SpacemiT K1，riscv64），3.5 寸屏 | 系统和 agent 在真机上跑。屏和键的驱动还没补完。 |
| 游戏掌机 | Anbernic RG 34XXSP（全志 H700，arm64） | 在真机上跑，产品是 [VibePlay](https://vibeplay.korekore.ai)。走 Wi-Fi 升级。 |
| 小机器人 | 小黄鸭 VibeDuck，照 XGO-Duck 套件（Arduino UNO Q） | 在 QEMU 和 MuJoCo 仿真里跑。 |
| 桌面陪伴机器人 | Radxa Cubie A7Z（全志 A733，arm64） | SD 卡镜像出得来，没上板。 |
| 足式机器人 | 还没有板子 | 在 QEMU 里跑，接 MuJoCo 里的四足仿真。 |

板子和机型的清单在 [docs/MACHINES.md](docs/MACHINES.md)。

## 试一试

要 Rust。系统的大部分在 Mac 或 Linux 电脑上就能跑，不用开虚拟机。

```sh
git clone https://github.com/second-state/qingos && cd qingos
cargo test --workspace         # 全部测试
./demo-day.sh                  # 七个场景，假模型、假外网，约两分钟
```

出镜像、在 QEMU 里开机，还要 Docker 和 QEMU：

```sh
ARCH=arm64 image/docker/build.sh   # 出镜像
ARCH=arm64 image/smoke.sh          # 在 QEMU 里开机，验它起得来
```

镜像的脚本和验收测试在 [image/README.md](image/README.md)。
要和真模型说话，给你自己的模型 key：`QING_MODEL_KEY=... ./talk.sh anthropic`。见 [docs/MODEL.md](docs/MODEL.md)。

## 写一个 app

一个 app 是一个编成 Wasm 的 Rust 包，加一份清单。
写 app 的库（qtypes、qapp、qfull）在 [qingos-sdk](https://github.com/second-state/qingos-sdk)，许可证是 MIT。

- [第一个 app](https://qingos.korekore.ai/zh/docs/first-app/)
- [清单 `app.toml`](https://qingos.korekore.ai/zh/docs/manifest/)
- [守门人和风险档](https://qingos.korekore.ai/zh/docs/guard/)

做整屏游戏的工具在 [vibeplay-sdk](https://github.com/second-state/vibeplay-sdk)。

## 目录

| 目录 | 放什么 |
|---|---|
| `crates/qcore` | 核心：总线、agent、守门人、存储、记忆、模型服务 |
| `crates/qmcp` | 跑 app：Wasm app、走 MCP 的进程 app、音频进程 |
| `crates/qdevice` | 设备上跑的 `qing` 程序 |
| `crates/qinit` | init 进程 |
| `crates/qnet` | 网络：DHCP、DNS、SNTP、Wi-Fi |
| `crates/qscreen`、`crates/qui` | 屏幕界面和画界面的库 |
| `crates/qconsole` | 局域网里手机用的控制台 |
| `crates/qsense`、`crates/qmotion`、`crates/qbody` | 感知进程、运动进程、身体接口 |
| `crates/qbrowser` | 浏览器进程，给登录页 Wi-Fi 用。见下面的说明。 |
| `apps/` | 系统带的 app 和样板 app |
| `agent/` | 系统 agent 的提示词 |
| `image/` | 系统镜像、QEMU、板子和参考机型 |
| `firmware/` | 单片机的固件 |
| `eval/` | 系统 agent 的评测 |

每个产品有自己的仓库，放产品的机型文件、产品文件和 app。
产品仓库调这个仓库的工具出镜像。有的产品仓库没有公开。

浏览器进程链接 [Gloria](https://github.com/second-state/gloria)。Gloria 是我们自己写的浏览器引擎，也是开源的。
`crates/qbrowser` 自己一个 Cargo 工作区。没有它，系统照样能编、能测。

## 再往下读

- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)：系统怎么搭的。
- [docs/adr/](docs/adr/)：决策。文件名就是结论。
- [CONTEXT.md](CONTEXT.md)：用哪些名字，不用哪些名字。
- [docs/HISTORY.md](docs/HISTORY.md)：每天做了什么。

## 参与

欢迎提 issue 和 pull request。先读 [CONTRIBUTING.zh-CN.md](CONTRIBUTING.zh-CN.md)。
报告安全问题，见 [SECURITY.md](SECURITY.md)。
参与的人都守[行为准则](CODE_OF_CONDUCT.md)（英文）。

## 许可证

QingOS 的许可证是 [Apache License 2.0](LICENSE)。

有的文件来自别的项目，跟着那个项目的许可证走。比如 Linux 内核的补丁是 GPL-2.0。清单在 [NOTICE](NOTICE)。

许可证不给你把 QingOS 这个名字和它的标记当商标用的权利。
