# 板子 musepipro 的内核补丁

`build.sh` 在 kernel.org 的原版（`versions.sh` 的 `LINUX_TAG`）上，照文件名的顺序一个个打（`git apply`）。
计划和顺序在 docs/research/musepipro-mainline-2026-11-21.md。

| 补丁 | 做什么 | 上游 | 板子上验了没有 |
|---|---|---|---|
| 0001 | k1.dtsi 加 I2S0 和它的引脚 | 没提 | 没有 |
| 0002 | MUSE Pi Pro 打开 ES8326 声卡 | 没提 | 没有 |
| 0003 | k1.dtsi 加 SDIO 控制器 sdhci1 和它的引脚 | 没提 | 没有 |
| 0004 | MUSE Pi Pro 给 Wi‑Fi 模组上电、打开 sdhci1 | 没提 | 没有 |
| 0005 | 别人发在上游的一组 7 个补丁（Yixun Lan、Long Wan，2026-09-02，「mmc: spacemit: improve clock and tuning logic」），原样拿来，文件取自 Armbian 的 `patch/kernel/archive/spacemit-7.3/005-…`。SDIO 这一路没有它不行：第 2 个删掉的那行对寄存器 0x3E 做 32 位读写，地址没对齐，一执行就是 load access fault，内核开机 1 秒 panic（11-23 在 Long Mini 上查到的） | 别人提的，还没合（7.4-rc4、linux-next 都没有） | 见 orakimini 的 docs/handoff.md |
| 0006 | 给 rtw89 加 SDIO 支持（RTL8852BS）：`sdio.c`、`sdio.h`、`rtw8852bs.c`，8852B 的 SDIO 上下电分支、HFC 和 DLE 表、efuse 的 MAC 地址，core 里三处小改。**还在写（wip）**：不是 `git format-patch` 的格式，是一整份 diff；发包没做聚合；没做 AP 模式的验证。在源码树里改完用 `git diff -- drivers/net/wireless/realtek/rtw89 include/linux/mmc/sdio_ids.h` 导回来。发上游以前拆成补丁系列。厂商驱动只当资料查，没有拷贝 | 没提。主线和邮件列表上没有人在做（2026-11-23 查的） | 2026-11-23 在 Long Mini 上：上电、下固件、扫描、连上 WPA2 的路由器、DHCP、控制台网页能开 |

规矩：

- 补丁照上游的格式写：标题用子系统的前缀，说明用英文，说为什么。提之前在板子上验过。
- 现在的提交人写的是 `QingOS <noreply@anthropic.com>`，也没有 `Signed-off-by`。
  往上游发之前，换成 dragon 的名字和邮箱，加他的 `Signed-off-by`（DCO 的规矩：签的人对补丁负责）。
- 提了以后在表里写版本和邮件列表的链接。合进主线、`LINUX_TAG` 升到带它的版本，就删掉这个补丁。
- 改补丁：在 `image/out/musepipro-src/linux-<版本>` 里的分支上改、提交，再用 `git format-patch --zero-commit --no-signature` 导回这里。
- 设备树改了以后跑一遍校验：`make O=build-check ARCH=riscv CHECK_DTBS=y spacemit/k1-musepi-pro.dtb`（要 `pip install dtschema`）。
