# QingOS

English · [中文](README.zh-CN.md)

[![boot](https://github.com/second-state/qingos/actions/workflows/boot.yml/badge.svg?branch=main)](https://github.com/second-state/qingos/actions/workflows/boot.yml)
[![License: Apache-2.0](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](LICENSE)

QingOS is an agentic operating system for small devices. It runs on the Linux kernel.
Above the kernel, all the software is our own Rust code. QingOS does not use a general Linux distribution, and it does not run other Linux programs.

A person and an agent use the same device. The model runs in the cloud.
Permissions, confirmations and logs stay on the device.

Website and documents: <https://qingos.korekore.ai>

<table>
  <tr>
    <td width="50%"><img src="docs/images/home.png" alt="The home page"></td>
    <td width="50%"><img src="docs/images/stream.png" alt="The card stream"></td>
  </tr>
  <tr>
    <td>The home page. Each app puts a card on it.</td>
    <td>The card stream. The agent asks before it books a flight.</td>
  </tr>
  <tr>
    <td><img src="docs/images/designed-app.png" alt="A full-screen app with its own layout"></td>
    <td align="center"><img src="docs/images/epaper.png" alt="A page on an e-paper screen" width="62%"></td>
  </tr>
  <tr>
    <td>An app can draw the full screen with its own layout.</td>
    <td>The same system draws on an e-paper screen.</td>
  </tr>
</table>

The tests of `crates/qscreen` draw these pictures. To draw all of them: `QING_SHOTS=/tmp/shots cargo test -p qscreen`.

## Features

- **Small and closed.** The kernel starts our init process. The init process starts the runtime. A shipped device has no shell, no desktop and no package manager.
- **The model and the agent are part of the system.** The person gives the device one model key. Then the system agent can use each app on the device. An app does not bring its own model or agent.
- **Apps are Wasm modules.** Each app is a Wasm module and a manifest, `app.toml`. An app cannot make system calls. It can use only the functions that the runtime gives it.
- **The agent works through apps.** An app offers its actions as MCP tools. The system agent does a task through these actions. The agent cannot do more than the apps let it.
- **A guard checks each action.** Each action has a risk tier. Some actions need permission. Some actions cannot be undone, and a person must confirm them each time. The guard calls no model. It writes each action to the log.
- **Voice.** Speech recognition and speech synthesis run in the cloud. The wake word is recognized on the device.
- **Safe updates.** An update package is signed. The device writes it to the second system slot. If the new system does not start, the device goes back to the old one.
- **One system, many devices.** A machine file tells the system what hardware it has, for example a screen, a microphone, buttons or motors. A product file sets the look. The system draws and runs only what the device has.
- **Three CPU architectures.** arm64, 32-bit ARM and riscv64. For development, QingOS also runs in QEMU on x86_64.
- **Two languages.** The system screens have English and Chinese text. The person changes the language in Settings.

## Status

QingOS is in development. The version is 0.2. Interfaces can change between versions.
The list of versions is in [docs/RELEASES.md](docs/RELEASES.md). It also says what we tested for each version.

| Device | Board | Status |
|---|---|---|
| Desk screen | Arduino UNO Q, Media Carrier, 8-inch portrait touch screen (arm64) | Runs on the hardware each day. It gets updates over Wi-Fi. |
| E-reader | Kindle Paperwhite, first generation (i.MX50, 32-bit ARM, 256 MB) | Starts on the hardware. The e-paper screen, the touch screen and updates work. |
| Personal agent | Long Mini (SpacemiT K1, riscv64), 3.5-inch screen | The system and the agent run on the hardware. The drivers for the screen and the keys are not complete. |
| Game handheld | Anbernic RG 34XXSP (Allwinner H700, arm64) | Runs on the real device, as the product [VibePlay](https://vibeplay.korekore.ai). It gets updates over Wi-Fi. |
| Small robot | VibeDuck, based on the XGO-Duck kit (Arduino UNO Q) | Runs in QEMU and in a MuJoCo simulation. |
| Desk companion robot | Radxa Cubie A7Z (Allwinner A733, arm64) | The SD card image builds. We did not test it on the board. |
| Legged robot | No board yet | Runs in QEMU with a MuJoCo simulation of a four-legged robot. |

The boards and the machines are in [docs/MACHINES.md](docs/MACHINES.md).

## Try it

You need Rust. Most of the system also runs on a Mac or a Linux computer without a virtual machine.

```sh
git clone https://github.com/second-state/qingos && cd qingos
cargo test --workspace         # all tests
./demo-day.sh                  # seven scenes with a fake model and a fake network, about two minutes
```

To build an image and start it in QEMU, you also need Docker and QEMU:

```sh
ARCH=arm64 image/docker/build.sh   # build the image
ARCH=arm64 image/smoke.sh          # start it in QEMU and check that it boots
```

The image scripts and the acceptance tests are in [image/README.md](image/README.md).
To talk to a real model, give your own model key: `QING_MODEL_KEY=... ./talk.sh anthropic`. See [docs/MODEL.md](docs/MODEL.md).

## Write an app

An app is a Rust crate that compiles to Wasm, and a manifest.
The libraries for apps (qtypes, qapp, qfull) are in [qingos-sdk](https://github.com/second-state/qingos-sdk). Their license is MIT.

- [Your first app](https://qingos.korekore.ai/docs/first-app/)
- [The manifest, `app.toml`](https://qingos.korekore.ai/docs/manifest/)
- [The guard and the risk tiers](https://qingos.korekore.ai/docs/guard/)

The tools for full-screen games are in [vibeplay-sdk](https://github.com/second-state/vibeplay-sdk).

## Repository layout

| Folder | What it holds |
|---|---|
| `crates/qcore` | The core: message bus, agent, guard, storage, memory, model service |
| `crates/qmcp` | The app runtime: Wasm apps, process apps over MCP, the audio process |
| `crates/qdevice` | The `qing` program that runs on the device |
| `crates/qinit` | The init process |
| `crates/qnet` | The network: DHCP, DNS, SNTP, Wi-Fi |
| `crates/qscreen`, `crates/qui` | The screen pages and the library that draws them |
| `crates/qconsole` | The console for a phone on the local network |
| `crates/qsense`, `crates/qmotion`, `crates/qbody` | The sensing process, the motion process and the body interface |
| `crates/qbrowser` | The browser process for Wi-Fi login pages. See the note below. |
| `apps/` | The apps that come with the system, and sample apps |
| `agent/` | The prompts of the system agent |
| `image/` | The system image, QEMU, the boards and the reference machines |
| `firmware/` | The firmware for the microcontrollers |
| `eval/` | The evaluation of the system agent |

Each product has its own repository. It holds the product's machine file, product file and apps.
A product repository calls the tools in this repository to build its image. Some product repositories are not public.

The browser process links [Gloria](https://github.com/second-state/gloria), our own browser engine. Gloria is also open source.
`crates/qbrowser` has its own Cargo workspace. You can build and test the system without it.

## More to read

- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md): how the system is built.
- [docs/adr/](docs/adr/): the decisions. Each file name states the decision.
- [CONTEXT.md](CONTEXT.md): the names we use, and the names we do not use.
- [docs/HISTORY.md](docs/HISTORY.md): what we did, day by day.

These documents are in Chinese. The documents on the website are in English and Chinese.

## Contributing

Issues and pull requests are welcome. Read [CONTRIBUTING.md](CONTRIBUTING.md) first.
To report a security problem, see [SECURITY.md](SECURITY.md).
All who take part follow the [Code of Conduct](CODE_OF_CONDUCT.md).

## License

QingOS is licensed under the [Apache License, Version 2.0](LICENSE).

Some files come from other projects and keep the license of their project.
For example, the patches for the Linux kernel are GPL-2.0. The list is in [NOTICE](NOTICE).

The license does not give you the right to use the name QingOS or its mark as a trademark.
