# 板子 musepipro：往主线补 Wi‑Fi、HDMI、板载声卡（2026-11-21）

## 定了的

- dragon 定（11-21）：内核只用主线。主线没有的 Wi‑Fi、HDMI、板载声卡，我们自己写，往主线提。
- dragon 定（11-21）：引导链（FSBL、OpenSBI、U-Boot）先用厂商的，不动。

## 板子上的硬件

从厂商 6.6 的设备树 `k1-x_MUSE-Pi-Pro.dts`（spacemit-com/linux-6.6，分支 k1-bl-v2.2.y）读出来的。

| 功能 | 硬件 | 接在哪 |
|---|---|---|
| 板载声卡 | Everest ES8326 编解码芯片 | I2C2 地址 0x19，中断 GPIO126；音频走 I2S0（SSPA0） |
| HDMI | SpacemiT 的 Saturn DPU（显示控制器）加 SpacemiT 的 HDMI 发送器 | DPU 的 online2 通道接 HDMI |
| HDMI 声音 | HDMI 发送器里的音频 | 跟着 HDMI |
| Wi‑Fi | SDIO 模组，芯片型号还不知道 | sdhci1（0xd4280800），4 线；上电 GPIO67、REG_ON GPIO116、唤醒 GPIO66 |
| 蓝牙 | 和 Wi‑Fi 同一个模组 | UART2，复位 GPIO63 |

Wi‑Fi 的芯片型号要到板子上查。厂商的内核配置里同时开着 RTL8852BS 和 AIC8800 两种驱动。设备树注释里还提到 bcmdhd（博通的驱动）。

## 主线现在有什么（2026-11-21）

| 部分 | 主线 | 说明 |
|---|---|---|
| I2S 控制器 | 有（`sound/soc/spacemit/k1_i2s.c`） | SpacemiT 的人写的，2025 年合的。k1.dtsi 里还没有 I2S 的节点 |
| ES8326 驱动 | 有（`sound/soc/codecs/es8326.c`） | |
| DMA（PDMA） | 有 | |
| SD 控制器 | 有，带 UHS 模式（2026-05 合的） | k1.dtsi 里没有 sdhci1（SDIO 那个）的节点 |
| Wi‑Fi 芯片驱动 | 看芯片 | 7.3 的 rtw89 不支持 SDIO；AIC8800 主线没有驱动 |
| 显示 | K1 没有 | 2026-07 有人提了 K3 的 Saturn DPU 驱动（`drm/spacemit`，v1，还在审）。K1 的 DPU 也是 Saturn |
| HDMI 发送器 | 没有 | 厂商 6.6 里是 `spacemit_hdmi.c`，没人往主线提过 |

## 顺序和工作量

照花的力气从小到大排。每一步都要上板验：QEMU 里没有这些硬件。

1. **板载声卡**：只改设备树。k1.dtsi 加 I2S0 的节点，板子的设备树加 I2C2、ES8326 和声卡的连接（`simple-audio-card`）。
   估计几天，大部分时间在板子上调音量和通路。做完机型 musepi 的 `[audio] alsa` 改成板载这块。
2. **Wi‑Fi**：先查芯片。再加 sdhci1 的节点和上电顺序（`mmc-pwrseq-simple`）。最后看芯片驱动：
   - RTL8852BS：要 rtw89 支持 SDIO。先查无线的开发树里有没有人在做，有就跟着测，没有就自己加。
   - AIC8800：主线没有驱动，要从头写一个新的无线驱动。工作量按月算，审核也慢。
   - 博通或英飞凌的芯片：主线的 brcmfmac 大概能用，主要是设备树。
3. **HDMI**：工作量最大。
   - 在 K3 的 Saturn DPU 驱动上加 K1。要比对两颗芯片的 DPU 差在哪。
   - 新写 HDMI 发送器的驱动（DRM bridge）和它的 PHY。
   - 补 K1 时钟驱动里缺的显示时钟和复位，加电源域。
   - 估计几周到几个月。先在邮件列表上问 SpacemiT 的人有没有在做 K1，免得两边重复。
4. **HDMI 声音**：HDMI 通了以后做。

## 怎么在板子上验

- 前提：第一次上板先起来（image/board/musepipro/README.md「第一次上板」）。
- 每改一次：云端出镜像，在线升级写到槽 b，重启。新内核起不来时，三次以后自动退回槽 a。
  起不来又退不回时，重新写卡。
- 串口日志：dragon 在 Mac 上用 `screen -L` 记到一个文件里，放在连给我的文件夹，我直接读。
  不用每次都贴。

## 补丁放哪、怎么往上提

- 放在 `image/board/musepipro/patches/`，编号排序。`build.sh` 在 kernel.org 的原版上一个个打。
- 每个补丁开头写它在上游到哪了：没提、提了第几版（带链接）、合进了哪个版本。
  内核版本升到已经带它的那一版，就删掉这个补丁。
- 往上游提：补丁要有提交人的 `Signed-off-by`（真名和邮箱，DCO 的规矩）。我准备补丁和说明，dragon 用自己的邮箱发（`b4 send`）。
  每个系列来回改几版是常事，一版隔一到几周。合进主线要等下一个合并窗口。

## 要 dragon 做的

1. 第一次上板，告诉我走到哪一步。
2. 查 Wi‑Fi 芯片：Bianbu 下跑下面的命令，把输出给我。
3. 定往上游提补丁用的名字和邮箱。

```sh
adb shell 'for d in /sys/bus/sdio/devices/*; do echo $d; cat $d/vendor $d/device; done; lsmod | grep -i -E "aic|8852|rtw|bcm|brcm|wlan"; dmesg | grep -i -E "sdio|wlan|aic|rtl|8852|brcm" | head -30'
```
