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
| 0006 到 0015 | 给 rtw89 加 SDIO 支持（RTL8852BS），一个 10 个补丁的系列，`git format-patch` 的格式：0006 SDIO 的设备 ID；0007 没上电时不做 `physts_parsing_init`；0008 没上电时不写收包过滤的寄存器；0009 `tx_headroom` 和 RF 校准的等待时间把 SDIO 和 USB 一样对待；0010 SDIO 的寄存器；0011 8852B 在 SDIO 下的 DLE 大小；0012 8852B 的 SDIO 上下电、HFC、efuse；0013 SDIO 总线（`sdio.c`、`sdio.h`）；0014 8852BS 的驱动；0015 发包聚合。厂商驱动只当资料查，没有拷贝。每个补丁单独编过（`image/out/series-check.sh`，W=1 没有警告）。**发以前还要做的**：AP 模式没验；上电时读 `0x3f0` 偶尔超时一次，原因要板子才查得了；作者和版权行是 Long Zhi（dragon 11-24 定的），带 `Assisted-by: LLM`，**还没有 `Signed-off-by`**：内核的规矩是 AI 不能加，dragon 看过代码以后自己加（`git rebase --signoff`） | 没提。主线和邮件列表上没有人在做（2026-11-23 查的） | 0006、0007、0009 到 0014：2026-11-23 在 Long Mini 上上电、下固件、扫描、连上 WPA2 的路由器、DHCP、控制台网页能开。**11-24 改的没上过板子**：0008；0015（发包聚合：板子上不行就删掉这一个补丁，别的不靠它）；下电时清 `RTW89_FLAG_POWERON` 从 0012 挪到了 0013 的 `rtw89_mac_power_switch()` |
| 0016 | 别人发在上游的一组补丁的前 5 个（Junzhong Pan，「Add SpacemiT K1 USB2.0 controllers support」v4，2026-10-09，基于 7.3-rc1）：ChipIdea 的通用驱动认 `spacemit,k1-usb2`，`k1.dtsi` 加两个 USB 2.0 控制器和它们的 PHY。USB‑C 口当 USB 设备用（调试线，ADR 0055）靠它。原样拿来，取自 patchwork.kernel.org 的 series 1182166，五封信拼成一个文件 | 别人提的，还没合（v6 2026-11-19，7.4-rc4 和 linux-next 都没有） | 没有。补丁打得上、内核编得过 |
| 0017 | K1 的看门狗驱动（`drivers/watchdog/spacemit_k1_wdt.c`，新写的，约 200 行）和 `k1.dtsi` 的节点。寄存器的位置照厂商内核的 `k1x_wdt.c` 查的。主线没有驱动，上游也没人发过（2026-11-24 查的 patchwork）。有了它 qinit 才有看门狗喂，`qdb.boot_once`（ADR 0055）才做得成 | 没提。发以前要补 binding 文档，驱动和设备树拆成两个补丁 | 没有。内核编得过 |
| 0018 | `k1-pinctrl.dtsi` 加 I2C1 的管脚组（GPIO 56、57，功能 1，照出厂的设备树）。Long Mini 的触摸在这条总线上 | 没提 | 没有 |
| 0019 | ST77926 的 DSI 面板驱动和 binding（Long Mini 的屏，320×480，1 条 lane）。时序和 58 条初始化命令照出厂的设备树生成。计划见 `docs/research/longmini-display-2026-11-24.md` 的 S5 | 没提 | 没有。内核编得过 |
| 0020 | K1 的 DPU 最小驱动和 DSI 主机驱动（`drivers/gpu/drm/spacemit/`，新写的，约 1300 行）和两份 binding。DSI 主机是 Marvell MMP 那一脉的；DPU 照厂商 U-Boot 的写法，一层、直写寄存器，不用命令表和它自己的 MMU。计划的 S6、S7 | 没提。DPU 往上提要等上游 K3 的显示系列合了，改写成它的变体 | 没有。内核编得过。机型 longmini 的设备树里先关着 |
| 0021 | ST77926 的触摸驱动和 binding（`st77926_ts.c`，约 240 行）。协议照 Espressif 给同款芯片写的驱动，寄存器地址按 8 位写（猜的）。计划的 S2 | 没提 | 没有。内核编得过 |
| 0022 | `k1.dtsi` 加 DPU 和 DSI 主机的节点，默认关着 | 没提 | 没有 |
| 0023 | 别人发在上游的电源域驱动（Yixun Lan，「pmdomain: spacemit: Add power domain driver」v5，2026-11-18），两个补丁并成一个。`drivers/pmdomain/Kconfig`、`Makefile` 的两处是手改的：那个系列垫的树里有 `drivers/pmdomain/riscv`，v7.3 没有。K1 有七个域：VPU、GPU、LCD、ISP、音频、GNSS、HDMI | 别人提的，还没合 | 没有。内核编得过 |
| 0024 | 让 K1 的 APMU 时钟驱动注册电源域驱动要绑的那个辅助设备（`spacemit_ccu.k1-apmu-pmdomain`）。0023 不带这一段，单独打上不生效 | 不提：系列的作者会有自己的写法 | 没有 |
| 0025 | `k1.dtsi`：DPU 和 DSI 主机写上 LCD 电源域。驱动绑上以前内核先把域打开 | 没提 | 没有 |

规矩：

- 补丁照上游的格式写：标题用子系统的前缀，说明用英文，说为什么。提之前在板子上验过。
- rtw89 系列的作者是 dragon（`Long Zhi <longzhi@gmail.com>`），每个补丁带 `Assisted-by: LLM`。`Signed-off-by` 只能他自己加（DCO：签的人对补丁负责，AI 不能代签）。
  0001 到 0004 的提交人还是 `QingOS <noreply@anthropic.com>`，往上游发以前同样要换。
- 机型自己的硬件不写成补丁：写在机型目录的 `musepipro.dts` 里（`image/machine/longmini/musepipro.dts`，Long Mini 的三个键），`build.sh` 照机型编。
- 提了以后在表里写版本和邮件列表的链接。合进主线、`LINUX_TAG` 升到带它的版本，就删掉这个补丁。
- 改补丁：在 `image/out/musepipro-src/linux-<版本>` 里的分支上改、提交，再用 `git format-patch --zero-commit --no-signature` 导回这里。
  rtw89 的系列在 `image/out/rtw89-series`（同一个仓库的另一个 worktree，底下垫着 0001 到 0005）。
- 设备树改了以后跑一遍校验：`make O=build-check ARCH=riscv CHECK_DTBS=y spacemit/k1-musepi-pro.dtb`（要 `pip install dtschema`）。
