# QingOS 用 Apache-2.0 开源：内核的补丁跟内核走 GPL-2.0，写 app 的库还是 MIT

状态：2026-12-25，dragon 定要开源，许可证让接手的会话选（「你去看一下用哪个合适」）。仓库 12-25 公开了。

## 背景

- dragon 要把 second-state/qingos 公开。仓库里以前没有许可证文件。
- 已经公开的几个仓库用了两种许可证：
  - qingos-sdk、vibeplay-sdk：MIT。它们是写 app 用的库。
  - VibeBuddy：GPL-3.0-or-later，素材另用 CC BY-SA 4.0。它是给人直接用的桌面程序和固件。
- QingOS 是给别人做产品用的系统。产品仓库调它的工具出镜像，有的产品仓库是私有的。
- 出货的设备上，升级包要签名才装（ADR 0060）。

## 决定

1. **QingOS 自己写的代码和文档用 Apache License 2.0。** 全文在根目录的 `LICENSE`。每个包的 `Cargo.toml` 写 `license = "Apache-2.0"`。
2. **来自别的项目的文件跟那个项目的许可证走**，清单在根目录的 `NOTICE`：
   - Linux 内核的补丁、内核配置、设备树：GPL-2.0-only。我们自己写的设备树在第一行写 SPDX，多数是 GPL-2.0 和 MIT 两选一。
   - U-Boot 的补丁：GPL-2.0-or-later。
   - 从缝合像素字体烘出来的字形：SIL OFL 1.1。
3. **写 app 的库不改，还是 MIT**（qingos-sdk、vibeplay-sdk）。app 的作者自己定 app 的许可证。
4. **不要贡献者另签协议。** 提交的内容按 Apache-2.0 第 5 条用同一份许可证。写在 `CONTRIBUTING.md` 里。
5. **许可证不给商标。** QingOS 这个名字和标记不随许可证给出去。写在 README 里。
6. **版权人写 Second State**（dragon 12-25 定）。两个 SDK 的 `LICENSE` 写的是 longzhi，没有改。

## 为什么不用另外两种

- **不用 GPL-3.0**（VibeBuddy 的那种）：
  - 它要求出货的设备给出「装上改过的系统所需的信息」。QingOS 的设备只装签过名的升级包。照 GPL-3.0，每个产品都要交出签名的办法，或者让人关掉签名检查。
  - 产品仓库里有私有的 agent 包、机型和固件。GPL-3.0 下，它们和系统合成一个镜像时，哪些算衍生作品说不清。
  - 做硬件的伙伴多数不收 GPL-3.0 的系统。
- **不用 MIT**（两个 SDK 的那种）：
  - MIT 没有专利条款。Apache-2.0 写明贡献者把专利也授权出来，告专利侵权的人失去这份授权。系统的代码量大、贡献者会变多，这一条有用。
  - MIT 没有商标条款，也没有「改过的文件要写明」这一条。
  - 库用 MIT 是为了让 app 的作者少一件事。系统不用为这个理由选它。

Apache-2.0 的代码能用 MIT 的库，所以系统和 SDK 两种许可证不冲突。Rust 写的系统软件多数用 Apache-2.0，或者 Apache-2.0 和 MIT 两选一。

## 代价

- 别人能拿 QingOS 做封闭的产品，改动不用交回来。我们认这一条：要的是更多设备用它。
- 内核的补丁是 GPL-2.0。出货的设备要按 GPL 给出内核的源码和补丁。补丁都在这个仓库里，给仓库地址就行。
- 镜像里的 Toybox、mksh 有自己的许可证，出货时要带的东西照 ADR 0072。

## 公开时的几件事

- dragon 12-25 把仓库设成了公开。
- `crates/qscreen/tests/designed-app/assets/` 里有三张人的照片（`sample-*.jpg`）。dragon 12-25 看过：不是私人照片，能公开，不换。
- 公开时带着历史：仓库已经迁到 second-state/qingos，直接把它设成公开（dragon 12-25 定，不另建新仓库）。
  全部提交查过：没有 key、私钥、私密链接、真的 Wi‑Fi 口令和电话号码。历史里的交接记录和私有仓库的名字会一起公开。
- `crates/qbrowser` 链接的 Gloria 同一天迁到 second-state/gloria，也公开了。它的许可证是 MIT 和 Apache-2.0 两选一。
