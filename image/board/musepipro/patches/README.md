# 板子 musepipro 的内核补丁

`build.sh` 在 kernel.org 的原版（`versions.sh` 的 `LINUX_TAG`）上，照文件名的顺序一个个打（`git apply`）。
计划和顺序在 docs/research/musepipro-mainline-2026-11-21.md。

| 补丁 | 做什么 | 上游 | 板子上验了没有 |
|---|---|---|---|
| 0001 | k1.dtsi 加 I2S0 和它的引脚 | 没提 | 没有 |
| 0002 | MUSE Pi Pro 打开 ES8326 声卡 | 没提 | 没有 |
| 0003 | k1.dtsi 加 SDIO 控制器 sdhci1 和它的引脚 | 没提 | 没有 |
| 0004 | MUSE Pi Pro 给 Wi‑Fi 模组上电、打开 sdhci1 | 没提 | 没有 |

规矩：

- 补丁照上游的格式写：标题用子系统的前缀，说明用英文，说为什么。提之前在板子上验过。
- 现在的提交人写的是 `QingOS <noreply@anthropic.com>`，也没有 `Signed-off-by`。
  往上游发之前，换成 dragon 的名字和邮箱，加他的 `Signed-off-by`（DCO 的规矩：签的人对补丁负责）。
- 提了以后在表里写版本和邮件列表的链接。合进主线、`LINUX_TAG` 升到带它的版本，就删掉这个补丁。
- 改补丁：在 `image/out/musepipro-src/linux-<版本>` 里的分支上改、提交，再用 `git format-patch --zero-commit --no-signature` 导回这里。
- 设备树改了以后跑一遍校验：`make O=build-check ARCH=riscv CHECK_DTBS=y spacemit/k1-musepi-pro.dtb`（要 `pip install dtschema`）。
