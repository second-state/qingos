# QingOS

English · [中文](README.zh-CN.md)

QingOS is an agentic operating system. It runs on the Linux kernel.
Above the kernel, all the software is our own Rust code. QingOS does not use a general Linux distribution.

A person and an agent use the same device. The model runs in the cloud.
Permissions, confirmations and logs stay on the device.

## Features

- **Small and closed.** The kernel starts our init process. The init process starts the runtime. There is no shell, no desktop and no other Linux program.
- **Apps are wasm modules.** Each app is a wasm module and a manifest, `app.toml`. An app cannot make system calls. It can use only the functions that the runtime gives it.
- **The agent works through apps.** The system agent does a task through the actions that apps give it. The agent cannot do more than the apps let it.
- **A guard checks each action.** Some actions need permission. Some actions cannot be undone. The guard asks the person first, and it writes each action to the log.
- **Voice.** Speech recognition and speech synthesis run in the cloud. Short commands match the actions of local apps.
- **Safe updates.** An update package is signed. The device writes it to the second system slot. If the new system does not start, the device goes back to the old one.
- **One system, many devices.** A machine file tells the system what hardware it has, for example a screen, a microphone or buttons. A product file sets the look. The system draws only what the device has.
- **Two languages.** The system screens have English and Chinese text. The person changes the language in Settings.

## Three kinds of devices

| Device | Hardware | What it does |
|---|---|---|
| **Tablet** | Arduino UNO Q, Media Carrier, 8-inch portrait touch screen | A desk screen for the home. The first product is a family display that shows family photos and moments. |
| **Robot** | VibeDuck, based on the XGO-Duck robot kit | A small duck robot. It walks, looks around, sings and avoids edges. A phone app controls it. The hardware is not here yet, so it runs in a MuJoCo simulation. |
| **Game handheld** | Anbernic RG 34XXSP | VibePlay, a pixel game handheld. Each game is a full-screen wasm app. The hardware is not here yet, so it runs in QEMU. |

The tablet runs QingOS every day. It gets updates over Wi-Fi.

## Try it

You need Rust. Most of the system also runs on a Mac or a Linux computer without a virtual machine.

```sh
cargo test --workspace         # all tests
./demo-day.sh                  # seven scenes with a fake model and a fake network, about two minutes
image/build.sh && image/run.sh # build the image and start it in QEMU
```

The image scripts and the acceptance tests are in [image/README.md](image/README.md).

## Repository layout

| Folder | What it holds |
|---|---|
| `crates/qcore` | The core: message bus, agent, guard, storage, memory, model service |
| `crates/qmcp` | The app runtime: wasm apps, process apps over MCP, the audio process |
| `crates/qdevice` | The `qing` program that runs on the device |
| `crates/qscreen`, `crates/qui` | The screen pages and the library that draws them |
| `crates/qconsole` | The console for a phone on the local network |
| `apps/` | The apps that come with the system |
| `agent/` | The prompts of the system agent |
| `image/` | The system image, QEMU, and the machine and product files |
| `firmware/` | The firmware for the microcontrollers |

The libraries for apps (qtypes, qapp, qfull) are in [qingos-sdk](https://github.com/second-state/qingos-sdk).
The tools for games are in [vibeplay-sdk](https://github.com/second-state/vibeplay-sdk).
The robot's app, simulation and firmware are in the private repository second-state/vibeduck.

## More to read

- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md): how the system is built.
- [docs/adr/](docs/adr/): the decisions. Each file name states the decision.
- [CONTEXT.md](CONTEXT.md): the names we use, and the names we do not use.
- [docs/HISTORY.md](docs/HISTORY.md): what we did, day by day.

These documents are in Chinese.
