# 板子 rg34xxsp（Anbernic RG 34XXSP）

全志 H700（四个 A53）、1 GB 内存、720×480 的 RGB 屏、RTL8821CS Wi‑Fi、AXP717 电源。机型 `game` 跑在这块板子上。
上游的事实（补丁、设备树、键码、引导、固件）都在 docs/research/rg34xxsp-bringup-2026-11-10.md。这一页说怎么出镜像。

**状态（2026-11-19）：** 真机到了，QingOS 在上面起来了，屏亮。到的那台**屏是 v2，内存是 LPDDR3**（boot0 里 dram_type=7），`mk-sd.sh` 的默认就是这台。
11-19 在真机上查出几处，改在这里：声卡要的 `DMA_SUN6I` 原来是模块；Wi‑Fi 要关掉 `RESET_GPIO`；HDMI 节点开着屏就黑；LPDDR3 的 vdd-dram 要 1.2 V；内核的企鹅 logo 关掉。
12-04 加了 USB‑C 当主机、USB 声卡、Landlock（ADR 0063），编通了、QEMU 里起得来，**没上板**。上板先看键：以前钉 PI16 低时按键全坏。 12-14：VibePlay 1.0.17 上了真机，菜单键不管用。两个 dts 不再 include `qing-rg34xx-sp-usb.dtsi`，USB 主机先不要。
11-11 起这个内核在 QEMU 里也能起：`QING_KERNEL=image/out/rg34xxsp/Image image/game-test.sh`，用户态用机型 game 的镜像，33 项全过。

## 出镜像

```sh
BOARD=rg34xxsp MACHINE=../vibeplay/machine PRODUCT=../vibeplay/product ARCH=arm64 image/docker/build.sh   # VibePlay 的 product/build.sh 就是这一行
```

产物在 `image/out/rg34xxsp/`：

| 文件 | 是什么 |
|---|---|
| `Image` | 内核：kernel.org 的主线（版本在 image/kernel-version.sh）加 ROCKNIX 的 7 个 H700 补丁和 linux-patches/ 里自己的。两版面板和 Wi‑Fi 的固件编在里面 |
| `qing-rg34xx-sp.dtb`、`qing-rg34xx-sp-v2.dtb` | 两版屏的设备树（内存 LPDDR4）。`*-lpddr3.dtb` 是 LPDDR3 的，vdd-dram 1.2 V |
| `firmware.bin` | 开机固件：SPL + BL31（TF-A 2.12.0，带休眠）+ U-Boot 2026.01。SPL 先照 LPDDR4 试，不成再照 LPDDR3 试（`uboot-patches/`），一份两种内存都认。卡上各写两份，在线升级也带（`crates/qconsole/src/bootfw.rs`） |
| `initramfs.cpio.gz`、`qing-data.squashfs` | QingOS 自己（image/build.sh 出的，和 UNO Q 那份一样） |
| `qing-rg34xxsp.img` | 拼好的 SD 卡镜像（`mk-sd.sh`），默认屏 v2、LPDDR3。`PANEL=`、`DDR=` 换 |

下载的包和源码树在 `image/out/rg34xxsp-src/`。第二次只增量。

## 写卡

```sh
diskutil list                                          # 看清卡是哪块，别写错盘
diskutil unmountDisk /dev/diskN
sudo dd if=image/out/rg34xxsp/qing-rg34xxsp.img of=/dev/rdiskN bs=4m
```

卡插 TF1（出厂系统卡那个槽）。BROM 只从第一个 MMC 控制器起。

## 屏和内存不对的话

别的批次可能是屏 v1 或 LPDDR4。两样都备了：

- **屏不亮或花屏**：换屏 v1：`PANEL=v1 image/board/rg34xxsp/mk-sd.sh image/out/rg34xxsp`。
- **什么都没有（灯不亮、串口没字）**：多半是 SPL 初始化内存失败。换 LPDDR4：`DDR=lpddr4 image/board/rg34xxsp/mk-sd.sh image/out/rg34xxsp`。
- 先在 ROCKNIX 里跑 VibePlay 仓库的 `scripts/game-arrival.py`，报告里有屏是哪一版，照它选。

## 里面有什么、为什么

- **内核是主线 7.3**，版本在 `image/kernel-version.sh`，所有板子同一个（docs/adr/0059）。2026-11-28 从 7.2 换的：补丁打得上、内核和四份设备树编得过，**还没上板**。退回的做法写在 `versions.sh`。
- **补丁拿 7 个**（`versions.sh` 的 `LINUX_PATCHES`），第 8 个（面板第一行）在 7.3 上打不上，挪成了 `linux-patches/0000`：显示引擎和 LCD 通路、面板驱动、PWM 背光、mmc 别名、Wi‑Fi 的 SDIO。
  休眠、摇杆、USB OTG、GPU、HDMI 声音都不拿。调研的补丁表有每一个的理由。
- **键用主线的 gpio-keys**，不用 ROCKNIX 的摇杆驱动（补丁 0140）。键码和 qscreen 的默认表一样，`[screen.keys]` 不用写。
  所以我们的设备树（`qing-rg34xx-sp*.dts`）不照抄 ROCKNIX 的：去掉了 `&joypad` 和 `rocknix-dt-id`。
- **带着 QEMU 要的几样**（virtio 的屏、键、声音，i6300esb 看门狗，蓝牙的假控制器接口 vhci）：到货前用这个内核跑 game-test。真机上用不到，多不了多少。
- **HDMI 关掉**：插着 HDMI 开机时 qscreen 可能选到它。内核里不编驱动（`kernel.config`），设备树里也要关节点（`&{/soc/hdmi@6000000}`）：
  节点开着、没有驱动时，sun4i-drm 等不齐管线上的设备，`card0` 一直出不来，屏黑。
- **要的驱动都 =y**：QingOS 不装模块。defconfig 里是 =m 的要在 `kernel.config` 写 =y，比如 codec 的 DMA（`DMA_SUN6I`）。
- **`RESET_GPIO` 关掉**：开着（=m 也算）时 Wi‑Fi 的 mmc-pwrseq-simple 把复位脚交给 reset 框架，7.2 的 reset-gpio 只认 2 格的 GPIO，全志是 3 格，网卡起不来。关掉以后它自己拿 GPIO。
- **固件编进内核**（`CONFIG_EXTRA_FIRMWARE`）：面板驱动按 compatible 找 `panels/<compatible>.panel`，根文件系统里不用放 `/lib/firmware`。
- **BL31 带休眠**：TF-A 打 ROCKNIX 的补丁，加 h700-suspend-stub。合盖就睡（ADR 0091）。
- **U-Boot**：LPDDR4 用主线的 `anbernic_rg35xx_h700_defconfig`，LPDDR3 用 ROCKNIX 的配置加它的 TPR6 补丁。都把 `BOOTDELAY` 设成 0。
- **两个槽**（ADR 0053 第 7 条）：启动分区上 `boot.cmd` 编成的 `boot.scr` 选槽，次数存在 `uboot.env`。槽是 `a/`、`b/`，数据盘跟着槽走。
  qinit 跑满 20 秒记成功（`qbootenv`），在线升级写另一个槽。一个槽连着三次没起来，就起另一个。
- **关着机插充电线不开机**：AXP717 见到 VBUS 就上电，是出厂烧定的，没有寄存器能关。qinit 一起来读芯片的开机来源
  （寄存器 0x20：第 0 位是电源键，第 2 位是插上 VBUS），只有第 2 位就关机，芯片关着机接着充。
  关机前把 `boot.scr` 减掉的那一次还给这个槽（`Env::give_back`）：不还的话，插三次线就退回旧槽。读不到寄存器照常开机。
  真机上四种开机读到的值（12-21）：按键 `01`，关着机插线 `04`，插着线按键 `01`，插着线重启 `01`。

## 蓝牙（ADR 0081，没上板）

和 Wi‑Fi 同一颗 RTL8821CS，接在 uart1，H5 协议。主线的 `hci_h5` 加 `btrtl`，固件 `rtl_bt/rtl8821cs_fw.bin`、`rtl8821cs_config.bin` 编进内核。
QEMU 里只验到 mgmt 以上（`image/bt-test.sh`）。上板照下面验，一步一个结果，记进 HISTORY.md。

1. 串口看开机日志：`dmesg | grep -i blue` 有 `hci0`，有 `RTL: fw version`，没有 `firmware load failed`。
2. 开发盘的 shell 里看 `ls /sys/class/bluetooth`：有 `hci0`。
3. 设置 → 系统里开蓝牙，进集市的「网站」一栏。日志有 `[bt] controller hci0: address …`。记下地址。
   地址是 `00:00:00:00:00:00` 或两台一样时，要从 Wi‑Fi 的 MAC 推一个（ADR 0081「后果」）。
4. 日志有 `[bt] the bluetooth process is listening`。没有的话看 `[bt]` 开头的错：普通用户能不能听 ATT 的固定信道。
5. 电脑上的 Chrome 打开 `chrome://bluetooth-internals`，扫描。看得到 `QingOS`，地址每次开那一页都不一样。
6. 安卓手机的 Chrome 也扫一次。nRF Connect 一类的 app 能连上，能看到 `docs/BLUETOOTH.md` 写的服务和两个特征。
7. 离开那一页：日志有 `[bt] the Web tab is closed`，手机扫不到 `QingOS`。
8. 用网站的蓝牙页（另一个会话在写）装一个 300 KB 左右的包。记下用了多久、MTU 是多少（`h` 里的数加 3）。
9. 装的同时放一首在线的歌或者测一次网速：Wi‑Fi 和蓝牙同一颗芯片，看两边掉不掉线、慢多少。
10. 停在那一页，五分钟不碰：息屏了，日志有 `[bt] the Web tab is closed`。按一下点亮，六位数换了一个。网页在传时不息屏。
11. 蓝牙开着、那一页没开时，看耗电和芯片是不是断电（`[bt]` 日志里控制器关了，`hciconfig` 不在镜像里，看 `/sys/class/bluetooth/hci0`）。

## 还没做的

- 两个槽还没在真机上测过：坏槽三次后退回、写 `uboot.env` 时断电。
- Wi‑Fi 起不来时重新绑驱动、关省电（ROCKNIX 开机后 10、20、30 秒各查一次）。qnet 要做，到板子上看要不要。
- 摇杆、振动、第二张卡、USB OTG、休眠。
- 串口在测试点上（PH0 TX、PH1 RX，115200），到货找位置、焊线。
