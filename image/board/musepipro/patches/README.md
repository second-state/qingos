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
| 0006 到 0015 | 给 rtw89 加 SDIO 支持（RTL8852BS），一个 10 个补丁的系列，`git format-patch` 的格式：0006 SDIO 的设备 ID；0007 没上电时不做 `physts_parsing_init`；0008 没上电时不写收包过滤的寄存器；0009 `tx_headroom` 和 RF 校准的等待时间把 SDIO 和 USB 一样对待；0010 SDIO 的寄存器；0011 8852B 在 SDIO 下的 DLE 大小；0012 8852B 的 SDIO 上下电、HFC、efuse；0013 SDIO 总线（`sdio.c`、`sdio.h`）；0014 8852BS 的驱动；0015 发包聚合。厂商驱动只当资料查，没有拷贝。每个补丁单独编过（`image/out/series-check.sh`，W=1 没有警告）。**发以前还要做的**：AP 模式没验；上电时读 `0x3f0` 偶尔超时一次，原因要板子才查得了；版权行现在写的是 QingOS，没有 `Signed-off-by` | 没提。主线和邮件列表上没有人在做（2026-11-23 查的） | 0006、0007、0009 到 0014：2026-11-23 在 Long Mini 上上电、下固件、扫描、连上 WPA2 的路由器、DHCP、控制台网页能开。**11-24 改的没上过板子**：0008；0015（发包聚合：板子上不行就删掉这一个补丁，别的不靠它）；下电时清 `RTW89_FLAG_POWERON` 从 0012 挪到了 0013 的 `rtw89_mac_power_switch()` |
| 0016 | 给设备树加 Long Mini 机身的三个键（gpio-keys，GPIO 72、70、73）。不往上游发：普通的 MUSE Pi Pro 没有这三个键 | 不提 | 没有（键码是在出厂系统里录的） |

规矩：

- 补丁照上游的格式写：标题用子系统的前缀，说明用英文，说为什么。提之前在板子上验过。
- 现在的提交人写的是 `QingOS <noreply@anthropic.com>`，也没有 `Signed-off-by`。
  往上游发之前，换成 dragon 的名字和邮箱，加他的 `Signed-off-by`（DCO 的规矩：签的人对补丁负责）。
- 提了以后在表里写版本和邮件列表的链接。合进主线、`LINUX_TAG` 升到带它的版本，就删掉这个补丁。
- 改补丁：在 `image/out/musepipro-src/linux-<版本>` 里的分支上改、提交，再用 `git format-patch --zero-commit --no-signature` 导回这里。
  rtw89 的系列在 `image/out/rtw89-series`（同一个仓库的另一个 worktree，底下垫着 0001 到 0005）。
- 设备树改了以后跑一遍校验：`make O=build-check ARCH=riscv CHECK_DTBS=y spacemit/k1-musepi-pro.dtb`（要 `pip install dtschema`）。
