# 上板：Arduino UNO Q

板子是两颗脑袋：**MPU** 高通 QRB2210（4 核 A53，2 GB，跑 Linux）和 **MCU** STM32U585（跑 Arduino 固件）。
QingOS 跑在 MPU 上，灯环按键归 MCU，中间一条串口（见 [`firmware/qmcu`](../../../firmware/qmcu/)）。

## 出厂的样子（动手前先弄清楚）

- 启动链：PBL → XBL → ABL → **U-Boot（装成 UEFI）** → **systemd-boot** → Linux。
  内核、initrd、设备树都在 **ESP（分区 67，挂在 `/boot/efi`）** 上，启动项是 `loader/entries/*.conf`。
- 根文件系统在分区 68（Debian），`/home/arduino` 在分区 69。
- 调试串口 **ttyMSM0**，115200，在 JCTL 排针的 4/6 脚（SOC_SE4_TX/RX），**1.8 V 电平**，别接 3.3 V 的串口线。
- USB‑C 上有 **adb**，不接串口也能进 shell：`adb shell`。
- 内核命令行必须带 `clk_ignore_unused pd_ignore_unused`，不然固件占着的时钟和电源域会被关掉。
- 救砖：JCTL 1/2 脚短接（GND 和 USB_BOOT）再插 USB‑C 进 EDL（9008），用 `qdl` 刷出厂镜像。

拿到板子先在出厂系统里看一眼，把结果记下来：

```sh
adb shell
cat /proc/cmdline
ls /boot/efi/loader/entries/ && cat /boot/efi/loader/entries/*.conf
ls /boot/efi/dtb/qcom/ | grep imola
ls -l /dev/ttyMSM* /dev/ttyHS* 2>/dev/null       # MCU 那条线在出厂内核里叫什么
lsblk
```

## 板子到了第一天

开发机上跑 `image/board/unoq/first-boot.sh`：它通过 adb 把出厂的样子记到 `image/out/unoq-board-notes.txt`、装启动项、
（问过你之后）建状态分区、重启。每一步先打印再做，会改板子的要你敲回车。下面是它做的事的手工版。

## QingOS 怎么上去

**不刷机。** 出厂的 U-Boot 和 systemd-boot 都留着，往 ESP 里放三个文件、加一条启动项，开机菜单里多一个“擎 qing”。
选错了、挂了，重启选回出厂那条就行。

1. 做镜像（在 x86 开发机上交叉编译，或者让 CI 做，见下）：

   ```sh
   rustup target add aarch64-unknown-linux-musl
   sudo apt install gcc-aarch64-linux-gnu    # 当链接器
   sudo image/docker/musl-cc.sh              # musl 的 C 编译器（zig 的），编 ring 这类带 C 代码的库
   ARCH=arm64 image/build.sh          # 产物在 image/out/unoq/
   ```

   Mac 上不用装交叉工具链：`ARCH=arm64 image/docker/build.sh`，容器是 arm64 的，本机编（`colima start --cpu 8 --memory 8` 之后内核约二十分钟）。

   内核是主线（版本在 `image/kernel-version.sh`，现在是 7.3）加 [`patches/`](patches) 里的补丁（ADR 0059）。
   配置 = `defconfig` + [`qcom.config`](qcom.config) + [`prune.config`](prune.config) + [`kernel.config`](kernel.config)：
   板子要的全编进去，不装模块。两核机器编一个多小时。源码树在 `image/out/linux-unoq`。
   2026-11-28 以前用高通的分支 `qcom-7.2`。退回的做法在 [`versions.sh`](versions.sh)，见下面「换到主线以后上板验」。

2. 先在 QEMU 里跑一遍同一个 `Image` + initramfs（virt 机型，验的是用户态，不是板子的驱动）：

   ```sh
   ARCH=arm64 image/run.sh
   ARCH=arm64 image/smoke.sh      # Mac 上要 brew install coreutils e2fsprogs；Apple 芯片上走 HVF，一轮两分钟
   ```

3. 拷上板子、装启动项：

   ```sh
   adb push image/out/unoq/Image image/out/unoq/initramfs.cpio.gz \
            image/out/unoq/qrb2210-arduino-imola.dtb image/out/unoq/qrb2210-arduino-imola-host.dtb \
            image/board/unoq/install.sh /tmp/qing/
   adb shell sudo bash /tmp/qing/install.sh          # 加启动项，不改默认
   adb shell sudo reboot
   ```

   串口上看启动菜单，选“擎 qing”。看到 `[init] qinit · PID 1` 就是我们的系统起来了。
   稳了之后 `sudo bash install.sh --default` 让它成为默认；`--remove` 拆干净。

没接串口也能看开机日志：控制台页面最下面「日志」，init、运行时和内核（dmesg）的都在。

## 第一次开机要看的

按这个顺序，一样一样来，每一样都是 x86 镜像里早就通了的：

| 看什么 | 怎么看 | 没通的话 |
|---|---|---|
| 内核起来、串口有输出 | `[init] qinit · PID 1 · … · uptime x s` | 配置或设备树的事：换回出厂的 dtb（启动项里 `devicetree /dtb/qcom/qrb2210-arduino-imola.dtb`）试试 |
| USB 网卡拿到地址 | `online: eth0 ...` | 扩展坞整个不认（dmesg 里没有 usb 1-1）：Type‑C 没谈拢，启动项换退路设备树 `-host.dtb`；没有 DHCP（网线直接插电脑）会自己用 169.254.x.y，`qing.local` 照样能开；网卡芯片不在 kernel.config 的列表里就加上 |
| 控制台 | 手机开 `http://qing.local/`（mDNS）或 `http://<地址>/`，口令出厂配置里固定是 1234 | 手机不认 `.local` 就去路由器上找地址 |
| MCU 那条线 | 烧好固件，`[bridge] /dev/ttyHS1`，`MCU online` | 串口名不对就改 `qing.toml` 的 `[bridge] serial`，或者启动项加 `qing.bridge=/dev/ttyXXX` |
| USB 声卡 | `[audio] audio process: pid …`，按 A 说话 | 声卡打不开会在串口上说原因；没有就退回打字 |
| 字体 | 设备用 `qing-data-device.squashfs`（只有字体；`qing-data.squashfs` 还带 QEMU 验收用的测试文件）。install.sh 把它放到启动分区；也能放状态分区根目录，改名 `qing-data.squashfs`（init 用 loop 挂） | 升级包里带上它也行（SHA256SUMS 列进去） |

## 状态分区：授权、设置、key、模型

在出厂系统里给 QingOS 一个 ext4 分区，卷标 `qing-state`（init 靠卷标找，挂到 `/var/qing`）。最省事是拿 `/home/arduino`
那个分区（69）改用，或者用 `parted` 从它上面切一块出来：

```sh
sudo umount /home/arduino                      # 先看 lsblk 确认是哪个
sudo mkfs.ext4 -L qing-state /dev/mmcblk0p69   # 这一步会清掉它上面的东西
sudo mount /dev/mmcblk0p69 /mnt && sudo cp qing-data-device.squashfs /mnt/qing-data.squashfs && sudo umount /mnt
```

没有状态分区也能起，只是存储在内存里、没有语音模型。

## 以后怎么更新：QingOS 自己升级

装好之后就不用再进出厂系统了。做好新的包（CI 的 `qing-unoq` 那个 zip 解开，或者 `ARCH=arm64 image/build.sh` 的
`image/out/unoq/`），签好名，在电脑上开个 HTTP 服务，控制台「系统」里填地址点「升级」：

```sh
scripts/ota-pack.sh                  # 拷到 image/out/unoq-ota，写 VERSION 和 SHA256SUMS，用 ~/.config/qing/ota-signing.key 签
cd image/out/unoq-ota && python3 -m http.server 8000   # 然后控制台里填 http://<电脑的地址>:8000/
```

**包要带版本**（2026-12-13，ADR 0080 第 5 条）：包目录里有 `VERSION`（一行版本号），`SHA256SUMS` 里列着它。
`scripts/ota-pack.sh` 自己写；手写的包这样：

```sh
echo 1.2.0 > VERSION
sha256sum Image initramfs.cpio.gz *.dtb VERSION > SHA256SUMS   # Mac 上是 shasum -a 256
qing ota sign . ~/.config/qing/ota-signing.key                  # 清单里没有 VERSION 就不签
```

不在开发者模式下，设备只装比镜像的 `[update] version` 新的包；镜像没写版本（`desk` 就没写）的一律不装。
所以 `desk` 上这样升级要先开开发者模式。

**先打开控制台**：机型写了 `[console] default_on = false` 的，开机时控制台关着，端口不通。
先在设置 → 系统里打开「控制台」，口令在那一行上。

**升级包要签名**（2026-10-20）：设备只装镜像里带着的公钥（`image/ota-keys/*.pub`，装在 /etc/qing-ota）认的包。
SHA256SUMS.sig 没有、对不上，就不装。私钥只在出包的电脑上：`cargo run -p qdevice -- ota keygen <私钥> image/ota-keys/<名字>.pub`
生成，`qing ota sign <目录> <私钥>` 签。私钥丢了，带旧公钥的设备只能回出厂系统重装。

清单里列上 `qing-data.squashfs` 的话，模型和字体也一起更新（它写到状态分区，不占启动分区）。

QingOS 把文件拿下来、校验、写进启动分区**另一个槽**（a ↔ b），启动项带三次机会（`qing-b+3.conf`），默认改成它；
点「重启」试新的。新系统起来 20 秒没崩，init 把计数去掉；崩三次，systemd-boot 自己退回老槽。
退回靠排序：QingOS 的启动项都带 `sort-key qing` 和往上数的 `version`，loader.conf 写 `default qing-*`。
systemd-boot 把三次用完的排到最后，再按 version 从新到旧排，取最前的。只写 `default qing-b*` 退不回去：
三次用完的 b 还叫 `qing-b…`，照样被选中（10-21 对着 systemd-boot 257.8 的源码核实的）。
授权和设置在状态盘上，和槽没关系。`curl` 也行：

```sh
curl -X POST http://<QingOS 的地址>/api/ota -H 'X-Qing-Code: <口令>' -d '{"url":"http://<电脑>:8000"}'
curl -X POST http://<QingOS 的地址>/api/reboot -H 'X-Qing-Code: <口令>'
```

这一套在 QEMU 里用一块 FAT 替身验过（`image/smoke.sh`）；板子上的 systemd-boot 真的按计数退回，要上板看一次。

## app 和触摸

- 出厂的 app 在 initramfs 的 `/apps/<name>/`；后装的放状态分区 `/var/qing/apps/<name>/`（`qing app install <目录>`，或者 adb push 进去），开机扫目录各起一个进程。怎么写一个 app 看 `docs/APP.md`。
- 触摸：扩展坞上接 USB 触摸屏（HID 多点触摸）就有，运行时直接读 `/dev/input/event*`，开机会打印 `touch /dev/input/eventN`。板子自带的屏和它的触摸芯片等上板再开。

## 接线

- **Qwiic**：Modulino Pixels（灯环）、Buttons（A/B/C）、Distance 串起来。
- **USB‑C 集线器**：有线网卡（AX88179 / RTL8152 / CDC‑ECM 都认）、USB 声卡（带麦克风和喇叭口）、U 盘（模型）。
- **D2 → GND**：静音开关（可选）。
- **JCTL**：调试串口（1.8 V）。

## 驱动对过账了

`dt-audit.py` 把这块板设备树里的每个 compatible 和我们内核配置里的驱动对了一遍（`cd image/out/linux-unoq && python3 ../../board/unoq/dt-audit.py`）。
开机要的全是 =y：串口（GENI）、引脚、时钟、RPM 和电源、互连、SMMU、eMMC、USB（dwc3 + 两个 PHY）、PMIC（按键、复位、RTC）、
温度、看门狗、cpufreq。差点漏掉的一组是 **USB‑C**：这块板的 dwc3 是 otg + usb-role-switch，谁当主机由 Type‑C 那套决定——
连接器挂在 ANX7625（DP 桥，也是端口控制器）下面；没有 TCPM / ANX7625 / QMP combo PHY，dwc3 默认当“设备”，扩展坞上的
网卡声卡一个都看不见。现在都编进去了。万一板子上 Type‑C 没谈拢，还有一份**退路设备树** `qrb2210-arduino-imola-host.dtb`：
USB 硬写成主机，启动项里把 `devicetree` 换成它就行（代价是 USB‑C 不能当设备用）。

故意没编的（以后要用再开）：Wi‑Fi / 蓝牙（要固件）、板子自己的屏和 GPU、摄像头、视频编解码、LPASS 音频（我们用 USB 声卡）、
ADSP / modem 远程处理器、给 Arduino 工具用的 SPI 口。

## 已经验过的

- 内核（`Image` 42 MB，不压缩；`qrb2210-arduino-imola.dtb` 52 KB）在 `qemu-system-aarch64 -M virt` 里起来了：
  PL011 串口、virtio 网卡和硬盘、声卡都在。板子上的驱动（GENI 串口、eMMC、USB、PMIC）只能上板验。

## 还没做的

- 板子上的语音：音频进程能起来。合成归 app（卡带声音，2026-10-12 定）；识别先不做。
- 板子自带的屏（微雪 8 寸 DSI）：驱动编进去了（主线 7.2 的 jadard + gpio-waveshare-dsi + goodix + CCI），设备树是
  [qrb2210-arduino-imola-screen.dts](qrb2210-arduino-imola-screen.dts)，只编过没上板验。启动项里 `devicetree` 换成
  `/qing/a/qrb2210-arduino-imola-screen.dtb` 就用屏。竖的面板横着用：qing.toml `[screen] rotate = 90`（或 270）。部件在 [hardware.md](hardware.md)。
- 存储持久化：存储现在在内存盘里，重启没了；下一步用分区 69（或者 eMMC 上单开一个）加密挂上。
- Wi‑Fi（WCN3988，ath10k）：内核这边编进去了（ath10k SNOC、modem 远程处理器），固件从出厂系统拷到状态盘 /var/qing/firmware（first-boot.sh 第 4 步），启动项 `firmware_class.path` 指过去。连热点是 qnet::wifi（纯 Rust：nl80211 + WPA2 四次握手），qing.toml `[net] wifi_ssid`，口令在 /var/qing/wifi.key。QEMU 里用模拟网卡和测试盘上的 hostapd 验过（`image/wifi-test.sh`），真卡上板验。
- 功耗、OTA。

## 换到主线以后上板验（2026-11-28 换的，还没上板）

主线 7.3 加两个补丁，编得过，没上板。补丁都取自 `qualcomm-linux/kernel` 的 `qcom-7.2`，补丁头写了提交：

| 补丁 | 为什么要 |
|---|---|
| `0001-arm64-dts-qcom-agatti-add-LPASS-devices` | 主线的 agatti.dtsi 没有 LPASS 的 rx/tx/va 宏和两路 soundwire |
| `0002-arm64-dts-arduino-imola-add-support-for-sound` | 主线的 imola 没有声卡、PM4125 的 codec |

外设对主线 7.3 查过的结果：

- 主线直接有（驱动和设备树节点都在）：屏（DSI、JD9365 面板、`gpio-waveshare-dsi`）、触摸（Goodix）、CCI、摄像头（camss 认 `qcom,qcm2290-camss`，电源名和 `qing-camera0.dtsi` 一样）、
  Wi‑Fi（ath10k SNOC）、modem 和 adsp（Q6V5 PAS 认 `sm6115` 的两个）、rmtfs、USB‑C（ANX7625、TCPM、QMP combo）、MCU 的串口和 spidev、看门狗、POWER 键。
- 靠补丁：板载声音（Line out）。驱动在主线里，高通的驱动改动是别的芯片（shikra）的。
- 没取的高通改动：
  - `e7d4f4b2fff3`（pm4125 的 vbus 改成限电流）。它要配高通改过的驱动。主线的设备树和驱动是配好的一对。
  - `2ca1b63b35a7`（adsp 的 FastRPC 给音频 PD 一块内存）。我们的声音走 APR，不走 FastRPC。
  - `dd57f186597a`（dispcc 加 DSI1 和 sleep 时钟）。它要配高通改过的 dispcc 驱动。主线的是配好的一对。
- 拿不准，要上板看：
  - MPM：主线 7.3 的 MPM 自己注册电源域（qcom-7.2 改成了不注册，才有 10-20 的卡死）。`qing-board.dtsi` 绕开它的改动还留着：留着能开机，代价只是省电。
    上板开得了机以后，可以试删掉它，看 CPU 进不进最深的省电。
  - GPU 还是关着（`qing-board.dtsi` 第 3 条）。主线上 adreno 会不会再挡住显示，没核对。
  - 声音的设备树绑定（`dtbs_check`）没跑。
  - 关机断不了电的毛病在主线上是不是一样，没核对。

上板的顺序（每一步不对就停下，看 `scripts/board-log.sh state`）：

1. 开机进 QingOS，`/proc/cmdline` 和 `uname -r` 是 7.3。串口上没有 psci 或 genpd 反复重试。
2. 屏亮、画出页。
3. 触摸点得准（四个角）。
4. Wi‑Fi 连上，日志和控制台能走 Wi‑Fi。modem 起来（ath10k 要它），40 秒后没有 `stalled initialization`。
5. 声音：Line out 放测试音。
6. 摄像头：有 IMX219 模块时换 `-screen-host-cam0.dtb` 试。
7. 升级和退回：在线升级到另一个槽，再退回原来的槽。只插电源、不接电脑开一次机。

退回 `qcom-7.2`：`versions.sh` 里改成 `UNOQ_KERNEL=qcom-7.2`，重新出镜像。别的不用动。
已经装在板子上的话，用旧槽开机就是退回（A/B 槽，`install.sh --back` 那一套）。
