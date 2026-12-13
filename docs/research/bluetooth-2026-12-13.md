# 掌机 RG34XXSP 上的蓝牙：芯片、驱动、三种用途

2026-12-13。起因：VibePlay 的网站写着掌机有「Bluetooth 4.2」，可是现在的镜像里蓝牙用不了。dragon 12-13 定要 QingOS 支持蓝牙。
这一页查清楚硬件和内核到哪一步，列出用途和每种的代价。建议写在 ADR 0081（草稿，待 dragon 定）。

标记：**[源码]** 看过代码或文件；**[推断]** 从源码推的，没在板子上看过；**[待验]** 要上板子才知道。
`L:` 是主线 7.3 的源码树（`image/out/rg34xxsp-src/linux-7.3`）。

## 结论

- 蓝牙和 Wi‑Fi 是同一颗芯片 RTL8821CS。Wi‑Fi 走 SDIO，蓝牙走 uart1（H5 三线协议，带 RTS/CTS）。
- 主线 7.3 的驱动和设备树都有了，**不用写驱动、不用打补丁**。我们的设备树从主线继承了蓝牙节点，也不用改。
- 现在用不了只因为三件事：`CONFIG_BT=m`；`CONFIG_BT_HCIUART_RTL` 没开；固件没编进内核。还有一件容易漏：arm64 的 defconfig 关了 `CONFIG_BT_LE`。
- 内核只给到 HCI、L2CAP、mgmt 这一层。配对的钥匙存哪、连谁、每种用途的协议，都要我们在用户态自己写。这是工作量的大头。
- 建议：先做所有用途都要的底座，第一个用途做 ADR 0040 的「从网站装」（只用低功耗蓝牙，不配对）。手柄第二，耳机最后。

## 1. 芯片和接法

- **[源码]** 主线设备树 `L:arch/arm64/boot/dts/allwinner/sun50i-h700-anbernic-rg35xx-plus.dts` 第 36–48 行：

  ```dts
  &uart1 {
  	pinctrl-0 = <&uart1_pins>, <&uart1_rts_cts_pins>;
  	uart-has-rtscts;
  	status = "okay";
  	bluetooth {
  		compatible = "realtek,rtl8821cs-bt", "realtek,rtl8723bs-bt";
  		device-wake-gpios = <&pio 6 17 GPIO_ACTIVE_HIGH>; /* PG17 */
  		enable-gpios = <&pio 6 19 GPIO_ACTIVE_HIGH>; /* PG19 */
  		host-wake-gpios = <&pio 6 16 GPIO_ACTIVE_HIGH>; /* PG16 */
  	};
  };
  ```

- **[源码]** 包含链 `qing-rg34xx-sp.dts` → `rg35xx-sp.dts` → `rg35xx-plus.dts`。我们的 dts 和三个 dtsi 都没碰 uart1，所以节点是开着的。
- **[源码]** Wi‑Fi 在 mmc1（SDIO），驱动 rtw88，已经在用。蓝牙和 Wi‑Fi 共用 2.4 GHz 和天线，两边的固件自己协调（rtw88 的 coex）。
- **[推断]** 8821C 的蓝牙是 4.2，和网站写的一致。支持 BR/EDR（经典蓝牙）和 LE（低功耗蓝牙）。

## 2. 主线 7.3 的驱动

- **[源码]** `L:drivers/bluetooth/hci_h5.c` 第 1142–1153 行：`realtek,rtl8723bs-bt` 在匹配表里，节点的第二个 compatible 对得上。
  第 894、898 行取 `enable`、`device-wake` 两根脚。这张表只在 `CONFIG_BT_HCIUART_RTL` 开着时编进去。
- **[源码]** `L:drivers/bluetooth/btrtl.c` 第 200–207 行有 8821CS 走串口的那一项：
  `fw_name = "rtl_bt/rtl8821cs_fw"`，`cfg_name = "rtl_bt/rtl8821cs_config"`，`config_needed = true`。没有 config 文件起不来。
- **[源码]** `BT_HCIUART_RTL` 要 `BT_HCIUART_SERDEV`、`GPIOLIB`、`SERIAL_DEV_CTRL_TTYPORT`，自己选上 `BT_HCIUART_3WIRE` 和 `BT_RTL`（`L:drivers/bluetooth/Kconfig` 第 227 行）。
- **[源码]** 11-28 编出来的内核（`linux-7.3/build/.config`）里：`BT=m`、`BT_HIDP=m`、`# BT_HCIUART_RTL is not set`、`# BT_LE is not set`、`# UHID is not set`、
  `# HID_PLAYSTATION`、`# HID_NINTENDO`、`# HID_MICROSOFT` 都没开。`SERIAL_DEV_BUS=y`、`SERIAL_DEV_CTRL_TTYPORT=y` 已经有。
- **[源码]** arm64 的 defconfig 第 184 行写着 `# CONFIG_BT_LE is not set`。不在 `kernel.config` 里写 `CONFIG_BT_LE=y`，低功耗蓝牙整个没有。

## 3. 固件

- **[源码]** ROCKNIX 的 H700 清单（`devices/H700/config/kernel-firmware.dat`，提交 901d3152）里有 `rtl_bt/rtl8821cs_fw.bin`、`rtl_bt/rtl8821cs_config.bin`，编进内核。
- **[源码]** linux-firmware 的 `20260309`（我们 Wi‑Fi 固件用的同一版）：
  - `rtl_bt/rtl8821cs_fw.bin`：56648 字节，是文件。
  - `rtl_bt/rtl8821cs_config.bin`：WHENCE 里是链接，指向 `rtl8761b_config.bin`（25 字节）。git.kernel.org 的 plain 地址不跟链接，直接取是 404。
  - 所以 `build.sh` 要取 `rtl8761b_config.bin`，存成 `rtl_bt/rtl8821cs_config.bin`，再写进 `CONFIG_EXTRA_FIRMWARE`。
- **[待验]** 这份通用的 config 里有串口速率。ROCKNIX 用同一份，**[推断]** 这台机器上能用。

## 4. 底座：所有用途都要的

### 内核（`image/board/rg34xxsp/kernel.config`）

```
CONFIG_BT=y
CONFIG_BT_LE=y
CONFIG_BT_HCIUART=y
CONFIG_BT_HCIUART_RTL=y
```

`BT_BREDR` 默认是 y，留着：手柄、耳机要它。只做低功耗的时候在运行时关（mgmt 的 `Set BR/EDR`），不在内核里关，后面就不用重编。
不开 `BT_HIDP`、`BT_RFCOMM`、`BT_BNEP`：它们是内核里对着空口的协议，用不到就不编（见第 6 节）。

### 板子上要看的

1. 开机日志里有 `hci0`，固件版本打出来。
2. **[待验]** 蓝牙地址对不对。有的 Realtek 串口芯片 efuse 里没写地址，出来是一个固定的默认值。那样每台掌机地址一样。
   真这样的话，运行时用 mgmt 的 `Set Public Address` 设一个，从 Wi‑Fi 的 MAC 或 H700 的 SID 推出来。
3. 低功耗扫描看得到旁边的手机。
4. 蓝牙开着时 Wi‑Fi 的速度掉多少（共用天线）。

### 用户态：蓝牙进程

内核之上 QingOS 没有任何蓝牙的程序。BlueZ 的 `bluetoothd` 我们不跑（ADR 0010）。
内核给用户态两样接口，够用：

- **mgmt**（`HCI_CHANNEL_CONTROL` 的 socket）：开关控制器、扫描、广播、配对、导入导出钥匙、允许谁连。
  `bluetoothd` 自己也只用它。要 `CAP_NET_ADMIN`。
- **L2CAP 的 socket**：每种用途的协议跑在上面。低功耗的 ATT 是固定信道 4。

建议做成一个单独的进程，暂叫「蓝牙进程」，像感知进程、运动进程那样：

- 它解析的是空口上任何人发来的字节。单独一个进程，崩了不拖倒运行时，也能少给它东西（只给 `CAP_NET_ADMIN`，不碰状态盘别的地方）。
- 机型配置写 `[bluetooth]` 才起它。现在只有 `handheld` 和产品的 `game` 写。
- 设置 → 系统里加一个「蓝牙」开关，**默认关**。关着时控制台断电（mgmt `Set Powered` 关）。

底座的工作量：内核和固件半天到一天。蓝牙进程的骨架（开关、扫描、日志）两到三天。上板验一到两天。

### 开发机上怎么验

QEMU 里没有这颗芯片。两个办法：

- 内核的 `hci_vhci`（`CONFIG_BT_HCIVHCI`）给用户态一个假的控制器。测试程序扮控制器，回 HCI 事件。mgmt 以上的代码都能在 QEMU 里跑。
- 插一个 USB 蓝牙棒，直通进 QEMU（btusb）。空口是真的，可以和真手机、真手柄连。Mac 上的 QEMU 直通 USB 不稳，**[待验]**。

## 5. 三种用途

### A. 从网站装（ADR 0040，低功耗蓝牙）

做什么：人在掌机上打开集市的「从网站装」，掌机广播一个 GATT 服务，屏上出六位数。电脑或安卓上的 Chrome 用 Web Bluetooth 连上来，写包。

- **内核**：底座就够。ATT 跑在 L2CAP 的固定信道上，广播用 mgmt 的 `Add Advertising`。
- **用户态要写**：
  - 广播：开这一页才广播，退出就停。
  - ATT 和 GATT 的服务端，只有一个服务、几个特征。
  - ADR 0040 的消息（开始、列表、分块的包、完了），在开发机上先用假的传输层做。
  - 接上集市已有的装 app 流程：验签名列表、验 sha256。
- **工作量**：ADR 0040 估的一到两周。协议和集市那头有一半可以在开发机上做完。
- **安全**：
  - 不配对，不存钥匙。连上来的人能做的只有往这个服务里写。
  - 六位数挡住隔墙的人：不知道屏上的数，包不收。
  - 包的真假靠集市的签名（ADR 0038），不靠蓝牙。包本来就公开，被人听到也不要紧。
  - 只在这一页开着时能连。别的时候不广播、不能连。
  - 广播里不放人的名字。地址用会变的私有地址（mgmt 的 `Set Privacy`），路过的人没法认出是同一台。
- **限制**：iPhone 和 Safari、Firefox 没有 Web Bluetooth。只做低功耗、不配对，内核里经典蓝牙那一半不用开。
- **另一面**：只为「从网站装」的话，ADR 0040 的 USB 线（Web Serial）便宜得多（三到四天），电脑上的 Chrome 都能用。
  蓝牙多出来的只是安卓手机上的 Chrome。要不要两条都做，ADR 0040 已经定了两条都要；顺序可以再排。

### B. 蓝牙手柄（HID）

做什么：配对一个手柄（PS4/PS5、Switch Pro、8BitDo、Xbox），它的键和掌机的键一样进游戏。

- **哪些手柄走什么**：
  - PS4、PS5、Switch Pro、大部分 8BitDo：经典蓝牙的 HID（L2CAP 的 PSM 0x11、0x13）。**[推断]**
  - 新固件的 Xbox 手柄：低功耗蓝牙的 HID（HOGP），HID 报告走 GATT 通知。**[推断]**
- **内核要加**：`UHID=y`（用户态把收到的 HID 报告交给内核），`HID_PLAYSTATION=y`、`HID_NINTENDO=y`、`HID_MICROSOFT=y`（各家手柄的键位）。
  不用 `BT_HIDP`：它要用户态先读 SDP、开好 L2CAP 再交给内核，省不了多少事，还多一块对着空口的内核代码。
- **用户态要写**：
  - 找设备、配对（mgmt 的 `Start Discovery`、`Pair Device`），手柄是 Just Works。
  - 钥匙存进状态盘，开机用 `Load Link Keys`、`Load Long Term Keys` 交回内核。内核自己不存。
  - SDP 的客户端：读手柄的 HID 描述符。
  - 经典 HID：开两条 L2CAP，报告转给 `/dev/uhid`。
  - HOGP：GATT 的客户端，读 Report Map，订阅通知，转给 `/dev/uhid`。
  - 回连：手柄开机自己来连。用 mgmt 的 `Add Device` 把配过的手柄放进允许名单。
  - 小屏：`crates/qscreen/src/input.rs` 只在启动时找一次输入设备（`start_buttons`），手柄后来才出现。要加热插拔。
    很多手柄的十字键是 `ABS_HAT0X/Y` 不是 `BTN_DPAD_*`，也要认。
  - 设置页：「添加手柄」、已配对的列表、删除。
- **工作量**：经典 HID 两到三周。HOGP 再加一周（GATT 客户端和 A 共用一半）。
- **安全**：
  - 掌机自己从来不用被发现：配对是掌机去连手柄。不开 `Discoverable`。
  - 内核只在 mgmt 打开 `Connectable`，或者允许名单里有设备时，才开 page scan、才接受经典蓝牙的连接
    （**[源码]** `L:net/bluetooth/hci_sync.c` 第 3632 行，`L:net/bluetooth/hci_event.c` 的 `hci_conn_request_evt`）。
    所以只把配过的手柄放进名单，生人连不进来。
  - Just Works 的配对没有身份验证：配对那几十秒里，旁边的人能冒充手柄。配对只在「添加手柄」这一页开着时做，找到的手柄要人在掌机上按 A。
  - 加密钥匙长度：内核默认最低 7 字节（`HCI_MIN_ENC_KEY_SIZE`），KNOB 那类攻击就是压它。**[待查]** 怎么设到 16。
  - **要定**：蓝牙手柄的键算不算确认（ADR 0068）？ADR 0068 说哪种键都算，只要从按键通道来。
    可蓝牙手柄隔着墙也能按。控制台网页的键默认不算，理由就是它从远处来。建议手柄的键默认不算确认，和控制台一样。
  - 只认 HID 描述符里是手柄的设备，不认键盘、鼠标：蓝牙键盘能打字，冒充起来危害大。
- **另一面**：掌机自己有键，HDMI 又关着（板子 README），外接手柄只对两个人在一台掌机上玩有用。值不值得先做，看 VibePlay 有没有双人游戏。

### C. 蓝牙耳机（A2DP 放音）

做什么：游戏和系统的声音从蓝牙耳机出来。

- **内核**：底座就够。A2DP 全在用户态，跑在 L2CAP 上。
- **用户态要写**：
  - SDP 的服务端：耳机回连时会问掌机有没有 A2DP。
  - AVDTP：协商编码、开流、停流。
  - SBC 编码器，自己用 Rust 写。libsbc 是 LGPL 的 C 库：静态链进去要给人重新链接的办法，和 ADR 0072 第 3 条不链 glibc 是同一个理由。规范定得很死，大约一千行。
  - AVRCP 的绝对音量：不做的话，耳机自己的音量和掌机的音量是两层，人会调糊涂。
  - 音频进程（`qaudio`）现在写 ALSA。要加一条出口：PCM 交给蓝牙进程，耳机连上切过去，断了切回来。
  - 配对、钥匙、允许名单和 B 一样。
- **工作量**：三到五周。最难的是声音不断：和 Wi‑Fi 抢 2.4 GHz 时会卡，要在板子上调。
- **安全**：和 B 一样（不被发现，只认名单里的）。耳机只收声音，危害小。耳机发来的 AVRCP 命令（播放、暂停）只认音量。
- **另一面**：
  - 延迟 150–250 毫秒 **[推断]**。音乐游戏、动作游戏会觉得慢。
  - 掌机有 3.5 毫米耳机孔（VibePlay 的 `machine/qing.toml` 写着），线耳机已经能用。

### 另一种：蓝牙耳机的麦克风（HFP）

不在任务给的三种里，列出来对照。掌机机身没有麦克风，「说话做游戏」现在要插 USB 声卡（ADR 0063）。蓝牙耳机的麦克风能省掉这个转接头。

- 内核要 `BT_RFCOMM=y`。用户态写 HFP 的 AT 命令、SCO 的声音、mSBC 解码（16 kHz，识别够用）。
- **[待验]** 8821CS 的 SCO 声音走串口（HCI）还是单独的 PCM 脚。走 PCM 脚的话 H700 这边没接，做不了。
- 工作量三到四周，加上这个不确定。产品更看重「说话做游戏」的话，它比 A2DP 值。

## 6. 总的安全考虑

- **内核的蓝牙代码对着空口**。它出过远程的洞（2020 年的 BleedingTooth，在 L2CAP、A2MP 和 HCI 事件的解析里）。控制器通电、能被连的时候，附近的人就能碰到这些代码。
  所以：默认关；只编用到的协议（不编 HIDP、RFCOMM、BNEP，直到真用）；能连的时间尽量短。
- **钥匙是秘密**。配对的钥匙存在状态盘上，和模型 key 一样不进日志、不进仓库。状态盘还没加密（AGENTS.md「以后做」）。
- **确认**：配对新设备要人在掌机上确认。模型和 app 发不起配对。蓝牙的开关、配对、删除做成系统设置，不做成能力。
- **省电**：开着蓝牙、开着 page scan 都费电。默认关也是为了电池。

## 7. 比一比

| 用途 | 内核加什么 | 用户态的大头 | 工作量 | 要配对 | 掌机能被连的时候 |
|---|---|---|---|---|---|
| 底座 | `BT`、`BT_LE`、`BT_HCIUART`、`BT_HCIUART_RTL`，两个固件 | 蓝牙进程骨架、设置开关 | 三到五天 | — | 不能 |
| A 从网站装 | 不加 | GATT 服务端、ADR 0040 的消息 | 一到两周 | 不要 | 只在那一页开着时 |
| B 手柄 | `UHID`、三个手柄驱动 | 配对和钥匙、SDP 客户端、L2CAP HID、HOGP、小屏热插拔 | 三到四周 | 要 | 只有配过的手柄 |
| C 耳机 | 不加 | SDP 服务端、AVDTP、SBC、AVRCP 音量、音频进程的出口 | 三到五周 | 要 | 只有配过的耳机 |
| HFP 麦克风 | `BT_RFCOMM` | AT 命令、SCO、mSBC | 三到四周，SCO 不一定通 | 要 | 只有配过的耳机 |

B 和 C 共用配对、钥匙、允许名单、SDP，先做哪个，另一个省一周左右。
