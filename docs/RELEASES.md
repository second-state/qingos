# QingOS 的版本

一个版本一段，新的在前。做法在 ADR 0089。

## v0.2.1（2026-12-24）

- **修了**：`v0.2.0` 的 `Cargo.lock` 里，`apps/` 的三个包还写着 0.1.0。编的时候锁文件会变，构建记录带 `-dirty`。
- **产品要改什么**：不用改。运行时代码和依赖跟 `v0.2.0` 一样。
- **验过的、没验的**：同 `v0.2.0`。另外验了锁文件编完不变，用它重出的 VibePlay 镜像在 QEMU 里过了 `git-app-test.sh`。

## v0.2.0（2026-12-24）

**不要用，用 v0.2.1。**

第一个固定的版本。

- **产品要改什么**：不用改。想在开机画面上写产品名，加 `[screen.boot]`（ADR 0088）。
- **和 VibePlay 1.0.32 用的那份比**：多了产品的开机、关机画面；`Cargo.lock` 又钉住了 qingos-sdk 的提交。
- **Gloria**：`e15cacbe`。
- **验过的**：测试 681 项（Mac 上 650，Linux 容器里 `qinit`、`qmotion` 31）、clippy、边界和日志的 lint、七场景彩排。
  QEMU（arm64）里：`game`、`market`、`nearby`、`front`、`call`、`listen`、`frame`、`console-switch`、`dev-unlock` 九个 `image/*-test.sh`；
  VibePlay 的开机、关机画面和 `git-app-test.sh`。
- **没验的**：真机一块都没上。登录页（`weblogin-test.sh`）、没有密码的 Wi‑Fi、工作区、桌屏和别的机型，这一版没有重跑。
  用 Gloria 的产品先跑 `weblogin-test.sh` 再用这一版。
