# 参与 QingOS

[English](CONTRIBUTING.md) · 中文

谢谢你关注 QingOS。这一页说怎么报告问题、怎么提交改动。

## 开始以前

- 读 [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)。它说系统怎么搭的。
- 决策在 [docs/adr/](docs/adr/)。文件名就是结论。改一个设计以前，先读它的那份。
- 词的定义在 [CONTEXT.md](CONTEXT.md)。一个概念只有一个名字。

issue 和 pull request 用中文或英文写都行。

## 报告问题

在 GitHub 上开 issue。写清楚：

- 版本或提交号；
- 机型（比如 `qemu`、`desk`、`handheld`）和 CPU 架构；
- 你做了什么，以为会怎样，实际看到什么。

模型 key、Wi-Fi 口令、私密链接不要写进 issue，也不要贴在日志里。
安全问题不要开 issue，见 [SECURITY.md](SECURITY.md)。

## 提交改动

1. 大的改动先开 issue。先把设计说定，再写代码。
2. 在分支上改。一个 pull request 只做一件事。
3. 跑检查：

   ```sh
   cargo test --workspace && cargo clippy --workspace
   python3 scripts/boundary-lint.py && python3 scripts/log-lint.py && python3 scripts/language-lint.py
   ./demo-day.sh
   ```

   GitHub 对每个 pull request 还跑两个工作流：`boot` 和 `unoq`。它们出镜像，在 QEMU 里开机。
   它们不跑 `clippy`、三个 lint 脚本和 `demo-day.sh`。这几项要在你电脑上跑。
4. 动了镜像、内核、init 进程、网络或升级，再跑那一部分的验收。清单在 [image/README.md](image/README.md)。
5. 开 pull request。写为什么要改、验了什么。没上真机的照实写。

## 代码的规矩

- **运行时不认任何 app 的词。**「灯」「航班」这类词只能出现在 `apps/` 里。`scripts/boundary-lint.py` 查这一条。
- **日志写英文。** 人说的话照原样。`scripts/log-lint.py` 查这一条。
- **key 和私密链接不进仓库、不进日志。** 提交前看一眼 `git diff`。
- **新功能先在 QEMU 里验。** 镜像只跟着验过的功能走。
- **设计上的决定要记下来。** 在 `docs/adr/` 加一份，文件名写结论。
- 提交信息说「为什么」。我们用中文写，英文也收。

## 你提交的内容用什么许可证

QingOS 的许可证是 Apache License 2.0。
你提交了内容，就是同意它用同一份许可证（许可证第 5 条）。我们不另外要你签协议。

Linux 内核和 U-Boot 的补丁跟着那两个项目的许可证走。见 [NOTICE](NOTICE)。
