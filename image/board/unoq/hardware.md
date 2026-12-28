# 第一台设备的硬件清单（2026-10-12，板子到货前写）

设备 = Arduino UNO Q + UNO Media Carrier + 微雪 8-DSI-TOUCH-A 触摸屏 + Modulino 三件套（Pixels、Buttons、Knob）+ USB‑C 扩展坞。
每一行：部件、总线、归 MPU 还是 MCU、QingOS 现在支持到哪。「待对」= 到货后对实物。来源在最后。

## 主板 UNO Q（ABX00162）

| 部件 | 型号 | 总线 / 接在哪 | 归谁 | QingOS 支持到哪 |
|---|---|---|---|---|
| MPU | 高通 QRB2210，4×Cortex‑A53 2.0 GHz，Adreno GPU | — | MPU | QingOS 跑在这。内核 qualcomm-linux `qcom-7.2`，`kernel.config` 开机要的全是 =y，只在 QEMU virt 里验过 |
| 内存 / eMMC | **4 GB**（`free -m` 3669）；eMMC 29 GB | — | MPU | 10-20 对过。ESP 67、根 68、`/home/arduino` 69（18 GB）。状态分区用 69 |
| MCU | STM32U585，Cortex‑M33 160 MHz，2 MB Flash | 和 MPU 之间一条串口：`/dev/ttyHS1`（GENI uart2 是 geni-uart，驱动起名 ttyHS；主线 7.2 的设备树也是这样）；MCU 那头 Serial2 | MCU | 固件 firmware/qmcu，**10-23 上板跑通**：QingOS 的桥收到 `MCU online`。编法和坑在 firmware/qmcu/README.md |
| Wi‑Fi / 蓝牙 | WCBN3536A 模块（Wi‑Fi 5 双频，BT 5.1；芯片 WCN3988，ath10k） | Wi‑Fi 的固件跑在 modem DSP 上 | MPU | **10-20 通了**：qnet::modem 起 rmtfs、TFTP，modem 送固件，qnet::wifi 握手、DHCP。屏上「设置 → Wi‑Fi」能扫能连 |
| USB‑C | dwc3 otg + usb-role-switch；连接器挂在 ANX7625 下 | 一个口。出厂 adb 在上面 | MPU | 主机侧（TCPM、ANX7625、QMP PHY）编进去了，没上板验。谈不拢有退路设备树 `-host.dtb`。当主机时**不往外给 5 V**（二极管只进不出，排针的 5V 也不通到这里），插的设备要别处供电 |
| Qwiic | I2C | 口在板边 | MCU | Modulino 由固件管 |
| UNO 排针 | — | D2 → GND 当静音开关 | MCU | 固件认 |
| 底部高速连接器 | JMEDIA、JMISC | 接 Media Carrier | MPU | 直通，主板信号都在 |
| 调试串口 | ttyMSM0，115200，**1.8 V** | JCTL 排针 4/6 脚，GND 在 1/7 脚 | MPU | 内核 console。串口线要 1.8 V 的。**11-02 接上验过** |
| RTC | PMIC 里的（rtc-pm8xxx，compatible qcom,pm8941-rtc） | Media Carrier 的 VCOIN 可接纽扣电池 | MPU | **只能读不能写**：设备树没有 allow-set-time，出厂系统也写不进去，断电后从 1970 重走。开机靠 SNTP。要没网也对：纽扣电池 + 记「真实时间 − RTC」的差（dragon 10-20 说先不做） |
| 供电 | USB‑C 5 V / 3 A；或 VIN 7–24 V | 扩展坞或 Media Carrier 的 J13 | — | — |

## Media Carrier（ASX00083）

数据表 2026-10-07 第 2 版（加了 DSI 屏支持）。板子本身没有芯片级的功能：信号都从 UNO Q 的 JMEDIA / JMISC 引出来，
中间只有电平转换（TCA9406）和一颗 I2C 扩展（TCA9555，管摄像头电源使能和四颗 RGB 灯）。

| 部件 | 型号 / 参数 | 总线 / 接在哪 | 归谁 | QingOS 支持到哪 |
|---|---|---|---|---|
| 板子本身 | 叠在 UNO Q 上，JMEDIA + JMISC 各 60 针，直通 | — | — | 主板信号都在 |
| DSI0 | 22 针，**4 lane**，1.8 V | JMEDIA 的 SOC_MIPI_DSI0，直接到 QRB2210 的 DSI | MPU | 驱动编了（DRM_MSM、面板、控制芯片、CCI、goodix），设备树 `-screen.dts` 写了，**只编过没上板验** |
| 屏的 I2C（触摸、背光控制） | CCI_I2C0（SoC GPIO 22/23），1.8 V，经 TCA9406 转电平 | JMEDIA | MPU | 引脚图对过：走 CCI 第 0 路。内核 `i2c-qcom-cci` 编了，设备树开了 `&cci` |
| 屏的供电 | DSI 口只给 3.3 V（第 22 针），够屏上的控制芯片，不够背光 | — | — | 10-20 对过：屏背面白色 2 针座（红 5V、黑 GND），用屏附带的 2 针转 3 针线加两根公对公杜邦线，接 UNO Q 排母的 5V、GND。USB‑C 接 Mac 供电够用 |
| CSI0 / CSI1 | 各 22 针 4 lane，IMX219（树莓派 v2 模块只用两路） | JMEDIA | MPU | CSI0 的内核和设备树 11-08 编过（`-screen-host-cam0.dts`），**模块没到，没上板验**。见下面「2026-11-08 CSI 摄像头」 |
| 音频 | 3 个 3.5 mm：麦克风 + 耳机合一（TRRS，带 HS_DET）、Line out、Ear out。**只是走线**：信号经 JMISC 到**主板上的编解码** | JMISC | MPU | **10-20 通了（只放）**：Line out 是载板**下面右边**那个口（有源喇叭插这里，响了）。走 adsp 的 APR/Q6，声卡 `Arduino-Imola-HPH-LOUT`，播放是卡 0 第 1 个端（MultiMedia2），通路是板子 qing.toml 的 `[audio] mixer` 九条。麦克风（耳麦口）**10-21 录不到**，见下面「2026-10-21 麦克风」 |
| 数字麦 / I2S | SOC_GPIO_98–101：DMIC 或 MI2S0，1.8 V | JMISC；载板的 JMISC 公排针 46、48、50、52 脚引出来了（数据表 5.3.2） | MPU | 不用 |
| I2C | CCI（MPU，1.8 V）和 MCU 的 I2C4（3.3 V） | — | 两边 | — |
| GPIO | SoC 1.8 V、MCU 3.3 V；MCU 的 PSSI 并口 | JMISC | 两边 | 不用 |
| 电源 | 主要从 UNO Q 来；J13 可接 7–24 V DC 给大负载；VCOIN 3 V 纽扣电池给主板 RTC | — | — | 屏加上之后看 USB‑C 5 V / 3 A 够不够。不够接 J13 |
| 四颗 RGB 灯 | 经 TCA9555 扩展，I2C | — | MPU | 不用 |

## 屏：微雪 8-DSI-TOUCH-A

| 项目 | 值 | 对 QingOS 的意思 |
|---|---|---|
| 分辨率 | 800×1280，IPS，**竖屏** | 设计稿是 1280×800 横的。要定旋转在哪做：内核 panel orientation，还是 qscreen 自己转 |
| 面板驱动 IC | JD9365 | 面板驱动待调研 |
| 控制芯片 | I2C 地址 0x45，寄存器 0x86 调背光 | 和树莓派官方屏一个路数。内核要有对应的面板驱动 |
| 触摸 IC | GT9271，十点电容 | 内核 goodix 驱动（`CONFIG_TOUCHSCREEN_GOODIX`）。10-20 对过：CCI 上 0x5d，没接中断，轮询 |
| DSI | 2 lane，22 针 FPC | Media Carrier 的 22 针 4 lane 口，用两条 |
| 供电 | 5 V，≥0.8 A | 载板 DSI 口不带 5 V，从 UNO Q 排母取（见上面「屏的供电」） |
| 树莓派上的 overlay | `vc4-kms-dsi-waveshare-panel-v2,8_0_inch_a` | 参考它的设备树节点写我们的 |

## 配件（Qwiic 串起来，归 MCU）

| 部件 | 作用 | QingOS 支持到哪 |
|---|---|---|
| Modulino Pixels | 8 颗灯 = 灯环。闲着是氛围灯（三种风格），有事是状态灯 | 10-23 上板认到 |
| Modulino Buttons | 短按：A 确认 / B 常设 / C 取消·静音。长按一秒：换氛围灯风格 | 10-23 上板认到。真键接上之后 qing.toml 的 `keys` 改回 false |
| Modulino Knob | 转：喇叭音量。点一下：开始听，在听时是说完了（这两样 10-27 起，要重刷 MCU）。按住三秒：全部停下 | 10-23 上板认到 |
| Modulino Distance | ToF，报「有人走近」 | 没买。固件认，接上就报 |
| TOF400C（VL53L1X） | 小黄鸭前面的测距：看前面的地和东西 | 2026-11-05 定了买。接 Qwiic 口。只在小黄鸭的固件（`../vibeduck/firmware`）里认 |
| TOF050C（VL6180X） | 小黄鸭后面的测距：看退的那边有没有地 | 2026-11-05 买了，11-08 到。接 IMU 那条线。只在小黄鸭的固件里认 |

## 扩展坞上的（归 MPU，USB）

| 部件 | QingOS 支持到哪 |
|---|---|
| 有线网卡 AX88179 / RTL8152 / CDC‑ECM | 驱动编了，没上板验 |
| USB 声卡（麦克风 + 喇叭口） | 音频进程 qaudio 认 ALSA 第一块声卡。Media Carrier 的 3.5 mm 能用的话就不要它 |
| M5 Atom（AtomS3R‑CAM + Atomic Voice Base），固件 qatom | 一个 USB 设备里有标准摄像头（UVC，MJPEG 640×480）和标准声卡（UAC2，麦克风、喇叭各 1 路，48 kHz）。Mac 上验过；10-26 主机模式下板子认到了摄像头和声卡，还没真的录、放、拍。见下面「2026-10-23」「2026-10-26」 |
| U 盘 `/dev/sda` | 放 qing-data.squashfs（字体）也行 |

## 2026-10-20 上板记录

- 出厂系统是 Debian 13 + 6.16.7，**不认这块屏**。sudo 第一次用时密码是「过期」状态，直接设新的。
- 出厂系统点屏：连 Wi‑Fi（`nmcli --ask device wifi connect`），`apt-get install linux-image-7.0.0-g122c2c22d838 arduino-linux-config`
  （装总包 `arduino-unoq` 会因为 alsa-ucm-conf 的版本冲突失败；`arduino-app-cli system update` 也失败），
  `arduino-linux-config carrier enable media-carrier display=8-dsi-touch-a`，重启。
  结果：`card0-DSI-1` 800×1280 connected，背光 0x45，Goodix 触摸，屏有画面。硬件这一层全通。
- 叠法：载板在下，UNO Q 在上，UNO Q 背面的高速连接器插进载板的 JMEDIA、JMISC。排线用两头 22 针的白排线，蓝色加强板朝上。
- 板子别直接放在屏的金属背板上：载板底面有针脚露着。
- 屏背面的螺母座是树莓派的孔距，装不了 UNO。
- 出厂 efivarfs 是只读的（U-Boot 不支持运行时写变量），`bootctl set-oneshot` 用不了。没有串口线时进 QingOS 靠 `install.sh --try`。

## 2026-10-20 QingOS 第一次在板子上开机

- 没有 1.8 V 串口线、efivarfs 只读，进 QingOS 靠 `install.sh --try`（只试一次）。systemd-boot 的试次数计数在这块板子上能用（先用出厂系统自己验过）。
- 看得见：设备树让第一颗灯的绿色心跳跟内核；init 点第二颗灯（蓝 = init 起来，加绿 = 日志写进启动分区）；
  `-gadget.dtb` + `console=ttyGS0` 把 USB-C 变成 USB 串口，Mac 上读 `/dev/cu.usbmodem*`；试装时日志写到 ESP 的 `qing/trial.log`。
- 卡住的原因：agatti.dtsi 让 CPU 簇的电源域挂在 MPM 下面，qcom-7.2 的 MPM 驱动不注册电源域，psci 死循环。`qing-board.dtsi` 删掉这一行。
- 显示被 GPU 拖垮（adreno 找不到 core_clk）：关掉 GPU。QRTR 编进内核（Wi‑Fi、modem 的 QMI 要它）。
- 没有字体时排版库 panic：现在不开屏；数据盘放在启动分区上。状态盘借出厂系统 home 分区的 `qing-state` 目录（`qing.state=home:qing-state`）。
- 结果：开机 4.3 秒挂好盘，10.7 秒运行时亮灯，小屏 800×1280 出画面，触摸 /dev/input/event1，到 MCU 的串口 /dev/ttyHS1 打开。
- 还没有：网（Wi‑Fi 固件没拷、USB-C 这次当串口）、对时（时间是 1970）、声卡。

## 2026-10-20 联网

- 出厂系统里停掉 rmtfs：modem 起来约 40 秒后看门狗报 `DOG detects stalled initialization`。只停 tqftpserv：45 秒等不到 Wi‑Fi（两个都在时 5 秒）。
  所以 QingOS 自己做这两个（`crates/qnet/src/modem.rs`，Rust）。内核加 `QCOM_RMTFS_MEM`（共用内存在 0x89b01000，2 MB）。
- modem 开机要的：rmtfs 读 modemst1、modemst2、fsg 三个分区（只读，写的留内存，和出厂的 `rmtfs -r` 一样）；
  TFTP 要 `/readonly/vendor/firmware_mnt/image/wlanmdsp.mbn`，存一个 `/readwrite/server_check.txt`。
- 固件：出厂系统的 `/lib/firmware/qcom/qcm2290` 和 `ath10k/WCN3990/hw1.0` 拷到状态盘的 firmware 目录（`cp -rL`：wlanmdsp.mbn 原来是链接）。
  拷和写口令用板子上的 `/home/arduino/qing/wifi-setup.sh`（要 sudo，口令 dragon 自己输）。
- 结果：4.4 秒 modem 起来，9.7 秒 ath10k 好，约 15 秒握手、DHCP、对时完。第一次就通。
- 屏上连：开机没网时点「没有网络」进设置 → Wi‑Fi，选网络、屏上键盘输口令。连上了才存（名字进设置 `net.wifi_ssid`，口令进 `/var/qing/wifi.key`），下次开机自己连。
- 坑：开机没网时 mDNS 在链路本地地址上起，联上以后地址换了发不出去。改成两秒看一次地址，变了重新进组（60cd41c）。
  Mac 上 `qing.local` 要等 5 秒：Mac 先问 IPv6，QingOS 只答 IPv4。
- 日志里少 `regulatory.db`：不影响，5 GHz 照样连。

## 2026-10-20 板载声音

- 出厂系统：有一次开机声卡没出来，另一次出来了（时序）。Arduino 带了 UCM（`/usr/share/alsa/ucm2/Qualcomm/qcm2290/HiFi.conf`），
  照它的 LineOut 设控件、`speaker-test -D plughw:0,1` 放音，下面右边的口响了。
- QingOS：内核加 APR/Q6、LPASS 宏、PM4125、soundwire、LPASS 引脚和时钟（kernel.config「板载声音」一节）。
  `SND_SOC_QDSP6_USB` 默认 m 会把声卡驱动拖成 m，关掉。
- 坑：内核开机 0.47 秒就要 adsp 的固件，那时状态盘没挂，要不到就不再要，声卡一直等 DSP。qinit 挂好状态盘以后补起没起的远程处理器（modem 除外）。
- qaudio 在播放线程里等声卡（两秒一次，最多 90 秒），先设混音器再开播放端（没接通路时开会失败）。qinit 每三秒把 /dev/snd 交给音频进程。
- 串口控制台 `/beep` 放一秒 440 Hz 试音。

## 调试不用回出厂系统（2026-10-20）

- `QING_CODE=1234 scripts/board-log.sh`：这次开机的运行时和内核日志；`all` 全部，`prev` 上次开机，`state` 系统快照；后面跟一个词只看带它的行。
- 走控制台的 `/api/syslog`、`/api/debug`，要口令，只读白名单里的文件。qinit 把日志存到状态盘 `/var/qing/log/boot.log`（上次的叫 boot.prev.log），
  头十分钟十五秒一次，之后十分钟一次，运行时退出、关机、重启前各一次。
  按天的日志在 `/var/qing/log/YYYY-MM-DD.log`（UTC），一分钟写一次盘，留三十天、最多 64 MB，恢复出厂时删。`board-log.sh days` 看有哪几天。debugfs 挂在 /sys/kernel/debug（看 devices_deferred）。
- 开发者模式（docs/adr/0010）：`install.sh --try --dev`，或者设置 → 系统「开发者模式」（点两次，重启）。开着时口令是 1234，
  串口上 `/sh` 进 shell（开发盘里的 Toybox、mksh 和 strace，挂在 /tools，ADR 0072），`exit` 回到 QingOS；Ctrl-C 只打断 shell 里的程序。关着时口令开机随机，屏上看。
- 掉线重连（qnet::keep）：热点没了、开机没联上，自己隔一会儿重连；租约过半续租。上板验法：开着 QingOS，路由器断电一分钟再通电，
  串口或 `board-log.sh now net` 里该有 `[net] offline`、`[net] online again`，屏上「没有网络」出现再消失。
- 恢复出厂：设置 → 系统「恢复出厂」（点两次），或串口 `/reset yes`。下次开机 qinit 清状态盘，固件留着（Wi‑Fi 照样起）。
- 断电：启动分区平时只读挂（`mount | grep efi` 看是 ro），要写的那一下才换成可写。上板验法：开机后各个时刻拔电十来次，
  每次都要能起来、Wi‑Fi 自己连上、清单和记住的事还在。
- 运行时卡死：qinit 看运行时的心跳，60 秒没变杀掉重起，十分钟三次停喂看门狗。上板验法：开发者模式 `/sh` 里 `kill -STOP $(pidof qing)`。
- 硬件看门狗（qcom_wdt）：qinit 开机就喂，30 秒没喂板子重启。验法：启动项加 `qing.watchdog_stop=20`，开机 20 秒后停喂，再过 30 秒内应该重启。
- 回出厂系统：串口 `/factory`，或者设置 → 系统「回出厂系统」（点两次）。改的是启动分区 loader.conf 的 default；回 QingOS 在出厂系统里 `install.sh --default`。

## 2026-10-21 转正

- 出厂系统里 `sudo EXTRA=console=ttyGS0,115200 bash /home/arduino/qing/install.sh --default --dev`：开机默认进 QingOS，出厂系统的启动项留着。
- 控制台放在 USB 串口（Gadget Serial）上，带屏的设备树下也有。Mac 上是 `/dev/cu.usbmodem1101`，115200，回车用 `\r`。
- 上板验过：`/sh`；看门狗 active、30 秒；启动分区 `ro`；qing.local 0.7 秒打开；`kill -STOP` 运行时 60 秒后被杀掉重起；
  `qing.watchdog_stop=40` 停喂后硬件重启；`/factory` 把 loader.conf 的 default 改成出厂 7.0 的启动项；控制台 `/api/reboot` 重启后还进 QingOS。
- 当天修的：屏上、控制台要重启时，运行时卡在读串口的线程上退不出来（QEMU 只验过串口的 /reboot）。
- 拔电（10-21 下午）：空闲时、插上 5 秒、插上 20 秒、写账本时各拔一次，每次都回到 QingOS。状态盘 ext4 开机时
  `recovery complete`，账本编号连着，启动分区还是只读、没有没卸干净的提示。
  抓到一个毛病：断电前一秒写下的账本开机后没了。SQLite 默认删回滚日志算提交，删完不刷目录，
  断电后日志回来，最后一次提交被退掉。改成 `synchronous = EXTRA` 以后再拔：断电前不到半秒写下的那条也在。
- 在线升级（10-21 傍晚）：先修了退回（只写 `default qing-b*` 会一直选坏的 b，见 README「以后怎么更新」），回出厂系统装上新版，再走控制台升级。
  - 正常包：`scripts/ota-pack.sh`，Mac 上 `python3 -m http.server` 递出去，`/api/ota` 17 秒下载、校验、写进 b 槽（`qing-b+3.conf`，version 2），
    启动分区写完换回只读。`/api/reboot` 后进 b，20 秒后记成功（`qing-b.conf`）。
  - 坏包：initramfs 换成乱码、照样签名，写进 a 槽（version 3）。重启后 a 试了三次（解不开 initramfs，内核 panic，10 秒后重启），
    第四次 systemd-boot 自己选了 b，84 秒回到 QingOS。a 的启动项成了 `qing-a+0-3.conf`。
  - 再推一次正常包，从 b 升回 a，成功。
- 掉线重连自然验过一次：开机约 2.5 小时路由器把板子踢下线（PREV_AUTH_NOT_VALID），18 秒后自己连回来。

## 2026-10-21 麦克风

- 三个 3.5 mm 口看图标认：**上面**（JMISC 旁边）是耳朵加声波，Ear out，只出声；**下面左边**是带麦克风的耳机，耳麦口；
  **下面右边**是向下箭头加声波，Line out，有源喇叭插这里。第一次把耳机插到了上面，录到的全是 0.0002 的底噪。
- 录音通路照出厂系统的 UCM（`/usr/share/alsa/ucm2/Qualcomm/qcm2290/Arduino-Imola.conf` 的 Headset）：
  卡 0 第 2 个端（MultiMedia3）← TX_CODEC_DMA_TX_3 ← TX DEC0 ← SoundWire `SWR_MIC1` ← PM4125 ADC2 ← AMIC2（MIC BIAS2）。
  7.2 的 tx 宏是 v9.2，`TX SMIC MUX0` 的选项叫 `SWR_MIC0..11`，alsa-ucm-conf 里写的 `ADC1` 不认。
- 试过：录音时 debugfs 里整条通路都上电；四个 SoundWire 通道轮流试，只有 `SWR_MIC1` 有数据；ADC2 增益开大，底噪跟着大十倍。
  可是对着苹果耳机（四段）说话，电平一点不动。插拔耳机，PM4125 的耳机检测中断（mbhc sw、Elect Insert/Remove）一直是 0。
- 出厂系统（7.0 内核、Arduino 的 UCM、arecord）录一样的东西，也只有底噪。所以不是 QingOS 的问题。
- 原理图对过（载板第 10 页、第 2 页；主板第 1 页、第 20 页）：线都接了。
  - 耳麦口 J6 是 CTIA 线序。插座第 1 脚是麦克风，经 R34（2.2k）接 BIAS，同时接 INP；INN、HPH_REF 接地。
  - JMISC 针号两边一致：MIC2_INP 29、INN 31、BIAS 33、HPH_L 36、HPH_R 38、HPH_REF 40、HS_DET 42。主板上串的都是 0 Ω，没有不焊的。
  - 主板上 HS_DET 直通 PM4125 编解码的 HS_DET 脚（C23），MIC_BIAS2（G23）直通 MIC2_BIAS。
  - HS_DET 来自插座第 10 脚的机械开关，经 R14（10k）下拉。看符号，开关平时和 HPH_L 碰着，插头插进去才断开（常闭）。
- 录音时 PM4125 的寄存器（debugfs regmap `sdw:3:0:0217:010c:00:3-pm4125_csr`）：
  MICB_1_2_EN（0x3040）= 0x04，MICB2 开着；MBIAS_EN（0x30b4）= 0x30，全局偏置开着；TX_ANA_MODE（0x344b）= 0x30，ADC2 开着。
  LDO_1_SETTING（0x3042）= 0x11：上游驱动照 wcd 的算法算 1.8 V，没移位，实际是 1.7 V。
  下游驱动（rouleur.c）是 `(mv - 1600) / 50` 再左移 3 位，1.8 V 应该写 0x20。差 0.1 V，不像是录不到的原因。
- 设备树（PM4125 那一节）缺的：没写 `qcom,hphl-jack-type-normally-closed`，驱动按常开处理，和原理图相反；
  没写 `qcom,mbhc-buttons-vthreshold-microvolt`（开机有警告）。插拔时连编解码的总中断 `pm4125_codec` 也是 0 次。
- 没解开的：按原理图，麦克风有没有声音只看偏置和 ADC2，不靠插入检测。这两样都开着，还是录不到。
- 往下的顺序（10-21 dragon 说先放一放）：换一副安卓的四段耳机；录音时用万用表量麦克风那一环对地的电压（应该在 1.5 V 左右）；
  设备树加常闭那一条，重出镜像看插拔有没有中断；到 Arduino 论坛问（出厂系统也录不到）。录音要先用就插 USB 声卡。
- qaudio 现在能分开配录音端（`[audio] capture`），录音端也等声卡出来再开。板子 qing.toml 里录音没开。

## 2026-10-23 M5 Atom 当摄像头和声卡

- dragon 手上有一块 AtomS3R‑CAM（ESP32‑S3，GC0308 摄像头），下面叠 Atomic Voice Base（ES8311、NS4150B、一个模拟麦克风、一个喇叭）。
  它不是裸模组：摄像头和声音都接在 ESP32‑S3 上，不能直接接 Media Carrier 的 CSI 或 DMIC。
- 定了走 USB：ESP32‑S3 刷 `firmware/qatom`，变成一个标准 USB 设备，里面是一个摄像头加一块声卡。板子内核的 `USB_VIDEO_CLASS`、`SND_USB_AUDIO` 都编了，不用加驱动。
  录音可以不走耳麦口（见上面「2026-10-21 麦克风」）。
- Mac 上验过：Photo Booth 有画面，声音设置里麦克风有音量，喇叭响。
- 10-26 插到板子上了，见下面「2026-10-26 扩展坞和主机模式」。
- Atom 刷了 qatom 以后，再刷要先按住复位键 2 秒进下载模式，刷完拔插。出厂固件的备份在 dragon 的 Mac 上：`~/m5-backup/`。

## 2026-10-26 扩展坞和主机模式

- **板子不接电脑开不了机**（修了）：扩展坞、只插充电器，屏都黑，不上网；接 Mac 就好。蓝灯（qinit 起来了）亮着。
  控制台在 USB 串口上（`console=ttyGS0`），没电脑连着时内核的 `gs_write_room` 回 0，qinit 的 `say()` 阻塞着写，第一句就卡死。
  改成不阻塞以后，只插充电器能开机（a 槽，10-26 验过）。LESSONS.md 记了一条。
- **`-screen.dtb` 切不成主机**：USB 靠 Type‑C 芯片 ANX7625 定角色，它在 7.2 上起不来（`fail to parse DT : -19`），口一直是设备。
  新加 `-screen-host.dtb`：屏加上 USB 硬写成主机。
- **主机模式上板验过**（只试一次的启动项 `qing-h+1.conf`，带 `qing.trial`，下次开机回 `qing-a`）：
  扩展坞（PD 充电器插在扩展坞上）供电正常；xhci 起来，扩展坞的集线器认到；扩展坞的网口认成 eth0（`cdc_ncm`）；
  Atom 认成摄像头（`Found UVC 1.50 device qatom`）和声卡 1（`USB-Audio - qatom`，`pcmC1D0p`、`pcmC1D0c`，qinit 交给了音频进程）。
  Atom 上电先以 ESP32‑S3 自带的 USB 串口出现，固件起来后换成摄像头加声卡，所以开机后断一次再连，是正常的。
- **主机模式转正**（dragon 10-26 定）：a、b 两个槽的启动项都用 `-screen-host.dtb`，去掉了 `console=ttyGS0`。在线升级照着现在的槽写，
  新槽也是主机模式，装新版、看日志、重启全走 Wi‑Fi。代价：没有 USB 串口，开发者模式的 shell 进不去。
  Wi‑Fi 也不通时，屏上「设置 → 系统 → 回出厂系统」，在出厂系统里用 adb 改启动项。
- **真的录、放、拍都验过了**（10-26）：
  - 摄像头：控制台 `GET /api/camera`（开发者模式）取到 640×480 的 JPEG。
  - 喇叭：控制台 `POST /api/beep` 放一秒 440 Hz，听得到。Linux 这头 `PCM Playback Volume = 50`（最大）、没静音。
    按 A 的「叮」（0.12 秒）听不到，多半是太短，开头被 Atom 吞掉了。没修。
  - 麦克风：qatom 原来的增益 30 dB 太小，一臂远说话最响的一帧只有 0.02 到 0.03，刚碰到断句的门限，断句不开口。
    固件改成 ES8311 的最大 42 dB 以后，最响的一帧 0.13 到 0.29，录得到整句（「录了 4.0 秒」）。有一次最大的样本到了 1.0（削顶）；
    接上识别后端以后听效果，常削顶就退到 36 dB。取过照片以后照样能录。
- **声卡要按名字指定**：Atom 和板载声卡谁先出来不一定，两次开机卡号就换了。音频进程的设备写 `qatom,0`（控制台 `POST /api/audio`），
  板子的 qing.toml 写 `ArduinoImolaHPH,1`。现在板子上存的是 `qatom,0`：放音、录音都走 Atom。
- 有一次取过照片以后麦克风报了 `I/O error`，后来没再出现。音频进程现在读出错会两秒后重开。
- **Atom 后插上、拔了再插**（10-29 修了）：以前开机时 Atom 不在，音频进程等 90 秒就不等了，要重启。现在麦克风、喇叭都一直等，
  两秒试一次；读写报错（拔了是 `No such device`）就关掉重开。没有设备只报一次「打不开……插上就开」，开上报一次「开了」。
  10-29 板子上拔了 18 秒再插：两边各报一次写不了、打不开、开了，插回去几秒就开了。
- 「开机就响 08:00 的提醒」（修了）：开机还没对时，时钟从 1970-01-01 08:00 走起，家庭时光屏第一次走表就是 08:00。
  现在年份早于 2025 就不发走表（`qcore::clock_ok`），对时以后接着发。10-26 板子上拔电验过：对时差了约 57 年，第一个走表是 15:50，没响。
- 屏上的升级页装完不换（修了）：升级成功只念不发，屏一直停在「正在升级 · 别断电」。以前装完都马上重启，没看见。

## 接实体键（2026-10-22 准备好，10-23 做到第 5 步）

为什么：板子上没有实体键，不可逆的事现在只能从控制台网页确认（`[console] keys = true`），
局域网里知道口令的都能按。接上 Modulino Buttons 之后关掉它。

已经核对过的：
- 固件 `firmware/qmcu` 10-22 在 Mac 上又编过（106 KB）。没接 Modulino 也能跑：`HELLO` 里 `buttons=0`。
- 刷 MCU 走 `remoteocd`：Mac 上的 `arduino-cli upload` 通过 adb 让板子上的 openocd 走 SWD 刷 STM32。
  所以要在**出厂系统**里刷（QingOS 里没有 adb、openocd）。刷完 MCU 的固件留着，回 QingOS 照样跑。
- MCU 那头的线：Zephyr 核的设备树里 `serials = usart1, lpuart1, usart3`，`arduino,router-serial = lpuart1`。
  固件用 `Serial2` = lpuart1，Linux 这头是 `/dev/ttyHS1`。
  10-23 验过：loader 不占 lpuart1，`HELLO` 回来了。
- 10-23 卡了一阵的两件事（细节在 firmware/qmcu/README.md「坑」）：编的时候不带 `wait_linux_boot=no`，
  loader 等 Linux 拉高 PG13 才跑程序，QingOS 不拉；固件里的 `delay(50)` 让它停在初始化，去掉所有 `delay` 才好。

步骤（要 dragon 在场的标了）：
1. 串口 `/factory`，板子回出厂系统（改启动项，先问 dragon）。
2. Mac 上：`arduino-cli board list` 找板子的口，
   `arduino-cli upload -b arduino:zephyr:unoq --board-options wait_linux_boot=no -p <口> firmware/qmcu`。
3. **dragon**：关电，Qwiic 口串上 Buttons（还有 Pixels、Distance 的话一起），再开电。
4. 回 QingOS：出厂系统里 `sudo -n /usr/bin/bash /home/arduino/qing/install.sh --back`，重启。只改默认启动项，不装文件。
   **不要用 `--default`**：它把 `/home/arduino/qing` 里的旧文件装进 a 槽、版本号设成最高，在线升级装的新版就被顶掉了（10-23 踩过，靠把 b 槽的 version 调高救回来）。
   板子上那份 install.sh 要是还没有 `--back`，先 `adb push image/board/unoq/install.sh /home/arduino/qing/`。
5. 看日志：`QING_CODE=1234 scripts/board-log.sh all bridge`，要有 `MCU online v1, 8 LEDs, 3 buttons`。10-23 有了。
6. **dragon**：让它做一件不可逆的事（家庭时光屏「告诉孩子……」），在 Modulino 上按 A。
   日志里守门人那一行要有 `pressed the key`（ADR 0023 以前看的是账本的 `confirmed_by`）。
7. 板子 qing.toml 改 `[console] keys = false`，出包在线升级。之后控制台按 A 回 403。

## 2026-11-02 调试串口

- 转接头：USB 转 TTL，电平拨到 1.8 V，芯片是 WCH 的「USB Single Serial」。Mac 免驱，是 `/dev/cu.usbmodem*`。
- JCTL 引脚（官方数据表 9.5 节）：1 GND、2 USB_BOOT、3 VOL_DOWN、4 SOC_SE4_TX、5 VOL_UP、6 SOC_SE4_RX、7 GND、8 PMIC_RESET、9 +1V8、10 VBUS_DISABLE。
  奇数脚一排，偶数脚一排。1 脚离 USB‑C 远，旁边板子上印白框。9、10 脚挨着电源键。
- 只接三根：4 脚接转接头 RX，6 脚接转接头 TX，7 脚接转接头 GND。VCC 不接，板子照常从扩展坞取电。
  GND 用 7 脚，不用 1 脚：1 脚挨着 USB_BOOT。9 脚是 1.8 V 电源，GND 接错到 9 脚会短路。
- 转接头是螺丝接线柱，杜邦公针要先拧松螺丝、从侧面方孔插到夹片上面，再拧紧。
- 结果：QingOS 的终端在上面，`/sh` 进开发盘的 shell。启动项没改，本来就是 `console=ttyMSM0,115200`。
- 坑：Mac 上的 VibeBuddy（`vibebuddyd`）会自己打开新插上的 `usbmodem` 口，别的程序就打不开（`Resource busy`）。先退出它。
- 在终端里打 `/help` 不是命令，会当成一句话交给模型。
- 11-15 又接了一次，卡了很久，记下三个坑：
  - 转接头拨在 3.3 伏时一个字都收不到：板子的高电平只有 1.8 伏，3.3 伏挡认不出。而且 3.3 伏的 TX 会往 1.8 伏的脚上加压。先看拨码。
  - 双数脚（2、4、6）在离数字排针远、靠 JCTL 字的那排；单数脚（1、3、5、7、9）挨着数字排针。插成同一排就接到了 3、5 脚（音量键）。
  - 转接头插 dragon 的扩展坞收不到（Mac 上不出现这个设备），直接插 Mac 才行。
  - 验法：接好后 `/dev/cu.usbmodem*` 出现，发一个回车，QingOS 回一屏启动信息，出厂系统回 `uno-q login:`。

## 2026-11-08 CSI 摄像头（模块没到，只编过）

小黄鸭要摄像头。dragon 想以后自己做扩展板：原生 CSI 走得通，就做插 JMEDIA / JMISC 的底板；走不通，就把 ESP32‑S3 画在板上走 USB。
这一步先在桌屏的板子上把 CSI 走通。

**11-10 dragon 定：停在这里。** 小黄鸭的眼睛用陆吾的音视频扩展板（自带 UVC 摄像头，擎已经认 UVC）。CSI 只对以后自己做的扩展板有用。
模块到了只做验收的 1 到 5 步，看内核认不认。第 6 步取帧和下面「接到控制台」那段先不做。

**接法**（照 Arduino 出厂内核的设备树，armbian 的 qrb2210-7.3 补丁 0006 里有全文）：

| 项目 | CAMERA0（CSI0，载板 B3） | CAMERA1（CSI1，载板 B2） |
|---|---|---|
| 数据 | CSIPHY0，camss 的 `port@0` | CSIPHY1，`port@1` |
| 传感器的 I2C | CCI 第 0 路（和屏的触摸、控制芯片同一条），IMX219 在 0x10 | CCI 第 1 路，0x10 |
| 开电 | TCA9555 第 1 脚，高电平开 | 第 3 脚 |
| 复位（XCLR） | TCA9555 第 0 脚，高电平放开 | 第 2 脚 |

- TCA9555 在 CCI 第 0 路 0x26，驱动是 `nxp,pca9555`（`GPIO_PCA953X`，本来就开着）。4–15 脚是四颗 RGB 灯。
- 树莓派 v2 模块是两路数据，链路 456 MHz。Arduino 论坛上跑通的人用的也是两路（App Lab 里 `type1-2lanes`，7.0 内核）。
- 和 Arduino 的不一样：qcom-7.2 的 camss 认 `vdd-csiphy-1p2`、`vdd-csiphy-1p8` 两路电，Arduino 7.0 里叫 `vdda-csiphy-1p2`、`vdda-pll-1p8`。电还是 PM4125 的 L5、L13。
- 没有 ISP：camss 走 RDI，出的是原始 Bayer（RGGB）。去马赛克、白平衡、压 JPEG 都要在 CPU 上做。论坛那位是用 Python 做的。

**QingOS 里改了什么：**

- `kernel.config` 开 `VIDEO_QCOM_CAMSS=y`、`VIDEO_IMX219=y`。camss 原来是 m，我们不编模块。
- `qing-camera0.dtsi`：开 camss、CCI，加 TCA9555、摄像头的电、24 MHz 时钟和 IMX219。
- `qrb2210-arduino-imola-screen-host-cam0.dts` = 现在用的 `-screen-host` 加上 `qing-camera0.dtsi`。桌屏原来那几份设备树一个字没改。
  只开了这一份。不插摄像头时它也该能开机：IMX219 读不到芯片号，驱动不挂，别的照常。验过再并进 `-screen-host`。

**到货验收**（要动桌屏的板子，先问 dragon）：

1. 断电插模块：排线插 CSI0（B3），抬起锁扣，金属触点朝下，压下锁扣。
2. 先在出厂系统里验模块和排线是好的：串口 `/factory`，或设置里「回出厂系统」。App Lab 设置 → Carriers 里 Camera0 选 `type1-2lanes`，重启。
   `v4l2-ctl --list-devices` 有 `qcom-camss`，`media-ctl -p` 里有 `imx219 x-0010`。验完 `install.sh --default` 回 QingOS。
3. 出一版带这个分支的镜像，在线升级进去（升级包里带所有 .dtb）。
4. 换设备树：串口上 `/sh`，启动分区换成可写，只改**现在这个槽**的启动项（`loader/entries/qing-<槽>*.conf`）里的 `devicetree` 一行，
   改成 `-screen-host-cam0.dtb`。另一个槽不动：起不来时退回老槽，还是原来的设备树。
5. 重启，看日志：`scripts/board-log.sh now imx219`、`now camss`。
   好的样子：没有 `failed to read chip id`，`/dev/media0`、`/dev/video0..`、`/dev/v4l-subdev*` 都有。屏、触摸、声卡、Wi‑Fi 照常。
   看拓扑：`/sys/bus/media/devices/media0/` 下面列实体，`cat /sys/class/video4linux/*/name`。
6. 取一帧要 `media-ctl` 和 `v4l2-ctl`，开发盘里现在没有。先在 `get-devtools.sh` 里静态编 v4l-utils 这两个，或者第 2 步在出厂系统里取。照论坛那位的做法：

```sh
media-ctl -d /dev/media0 -l '"msm_csiphy0":1->"msm_csid0":0[1],"msm_csid0":1->"msm_vfe0_rdi0":0[1]'
for e in '"msm_csiphy0":0' '"msm_csiphy0":1' '"msm_csid0":0' '"msm_csid0":1' '"msm_vfe0_rdi0":0' '"msm_vfe0_rdi0":1'; do
  media-ctl -d /dev/media0 -V "$e [fmt:SRGGB8_1X8/3280x2464]"
done
v4l2-ctl -d /dev/video0 --set-fmt-video=width=3280,height=2464,pixelformat=RGGB
v4l2-ctl -d /dev/video0 --stream-mmap=4 --stream-count=1 --stream-to=/tmp/frame.raw   # 3280×2464 = 8081920 字节
```

   论坛那位没写 `-l`，可能出厂系统默认连上了。我们的内核上先 `media-ctl -p` 看链路有没有开。传感器的控制（曝光、模拟增益）在 IMX219 那个 subdev 上。

**接到控制台 `GET /api/camera`**（`crates/qcore/src/camera.rs`，现在只认出 MJPEG 的 UVC 摄像头）：

- 找不到 MJPEG 的设备时，走 camss：用 `MEDIA_IOC_SETUP_LINK` 连链路，`VIDIOC_SUBDEV_S_FMT` 设格式，再从 rdi 的 video 节点取一帧 RGGB。
- 在 CPU 上做：2×2 合成一个像素（3280×2464 变 1640×1232，顺带去马赛克），灰度世界白平衡，压成 JPEG。「看看」要的 640×480 再缩。
- 先在第 6 步拿到一帧 raw，存进仓库当测试数据，再写这段代码。

**还要查的：**

- 树莓派 v2 模块的排线是 15 针，载板是 22 针。要买 22 针对 15 针的线，或者买 22 针的模块。
- CCI 第 0 路一直是 100 kHz（屏那份就是）。摄像头的寄存器表要写几百个，开机可能慢一点，到货看。

## 到货第一天对的顺序

1. `image/board/unoq/first-boot.sh`：记出厂的样子（cmdline、启动项、串口名、分区、`/dev/dri`、输入设备）。
2. 出厂系统里看屏：`ls /dev/dri`、`cat /proc/bus/input/devices`、`dmesg | grep -iE "dsi|panel|goodix|jd9365"`，记下 compatible 和 overlay 名。
3. 装 QingOS 的启动项，不设默认。串口上看开机。
4. 网、控制台、MCU 串口、声卡，按 README 那张表。
5. 屏：按调研文档加内核配置和设备树，重出镜像，升级进去。

## 来源

- UNO Q 产品页：https://docs.arduino.cc/hardware/uno-q/ （引脚图 https://arduino.cc/resources/pinouts/ABX00162-full-pinout.pdf，原理图 https://arduino.cc/resources/schematics/ABX00162-schematics.pdf）
- Media Carrier 产品页：https://docs.arduino.cc/hardware/uno-media-carrier/ ；数据表（27 页，2026-10-07 第 2 版）https://docs.arduino.cc/resources/datasheets/ASX00083-datasheet.pdf ；原理图 https://docs.arduino.cc/resources/schematics/ASX00083-schematics.pdf
- 微雪屏 wiki：https://www.waveshare.com/wiki/8-DSI-TOUCH-A
- 板上已经对过账的驱动：本目录 README.md「驱动对过账了」一节，`dt-audit.py`
