# 小黄鸭的 app、仿真、固件、手机端放在私有仓库 vibeduck，机型配置留在这里

状态：2026-11-14 定，同一天做了。dragon 定：仓库放在 second-state 下，私有，手机端并进去。
同一天 ADR 0047 改了第 3、5、6、7 条：qingos 不钉 vibeduck，不替它编 app。机型 `vibeduck` 留在 qingos，只写硬件；到货步骤和 QEMU 验收跟着产品去了 vibeduck。

## 背景

- 小黄鸭（VibeDuck）是一个产品。ADR 0020 说产品是「机型，加上预装的 app、默认的设置，加上 QingOS 外面的部分」。
- 到 11-14 为止，小黄鸭的东西都在 qingos 里：`apps/duck`、`sim/vibeduck`、`firmware/qduck`、五个 `scripts/`。
  手机端在另一个仓库 `vibeduck-ios`。
- 游戏机已经这样分了：机型 `game` 在 qingos，VibeBuddy 的 app 在别的仓库，镜像用 `[[image.git]]` 钉一个提交（ADR 0035）。
- 鸭子 app 只依赖 `qapp`。`qapp` 在公开的 qingos-sdk 里（ADR 0034）。挪出去不用改代码。

## 决定

1. **新仓库 second-state/vibeduck，私有。** 放这几样：
   - `app/`：鸭子 app（原来的 `apps/duck`）。
   - `sim/`：仿真（原来的 `sim/vibeduck`）。
   - `firmware/`：MCU 固件（原来的 `firmware/qduck`）。
   - `scripts/`：到货、舵机、传策略、看现况、跑到没电的工具。
   - `ios/`：手机端，从 `vibeduck-ios` 并进来。
   历史跟着来：用 `git filter-repo` 拆出来。
2. **留在 qingos 的：** 机型配置和到货说明（`image/machine/vibeduck/`）、`image/duck-test.sh`、
   帧的格式（`crates/qbridge`）、手机端的接口（`docs/PHONE.md`）。它们是系统的事，别的机型也用。
3. **镜像按钉的提交编鸭子 app。** 机型配置写 `[[image.git]]`，和 VibeBuddy 一样。
   `[[image.git]]` 加一个可选的 `prepare`：编之前在取来的仓库里跑的一条命令。鸭子用它跑 `sim/get.sh` 拉策略文件。
4. **策略文件还是不进仓库。** XGO 的仓库没有写策略文件的使用协议，私有仓库也不放。ADR 0028 第 1 条不变。
5. **私有仓库在开发机上取。** `image/git-fetch.sh` 用开发机的 git 账号取钉住的提交。
   `image/docker/build.sh` 进容器之前先调它。容器里只检出 vibeduck，不用 GitHub 的账号。
6. **两个仓库放在同一层。** vibeduck 的仿真用 `../qingos` 编运行时（`QINGOS=` 能换）。
   qingos 的 `image/duck-test.sh` 用 `../vibeduck` 的仿真（`VIBEDUCK=` 能换）。
7. **`scripts/build-apps.sh` 能编别的仓库里的 app。** 给一个带 `app.toml` 和 `Cargo.toml` 的目录就行，用它自己的 `Cargo.lock`。
   `.cwasm` 还是用 qingos 的 `qwasm-compile` 编：它跟着 qingos 的 wasmtime 走。

## 代价

- 改帧的格式或手机端的接口，要改两个仓库：先改 qingos，再改 vibeduck，再改钉的 `rev`。
- 镜像里的鸭子 app 换版本，要在 vibeduck 推上去，再改 qingos 的一行。
- 跑仿真要两个仓库都在。

## 先不做的

- 手机端并进来：这个会话看不到 `vibeduck-ios`。dragon 给了访问再做。
- 鸭子的现状从 qingos 的 AGENTS.md 挪到 vibeduck 的 AGENTS.md：到货以后改得多时再挪。
