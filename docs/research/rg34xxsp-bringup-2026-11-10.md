# RG 34XXSP 上板准备：ROCKNIX 怎么起这台机器（2026-11-10）

目的：机器到货前，把内核、设备树、引导、固件都查清楚。到货当天直接做镜像。
只用一手来源：ROCKNIX 仓库、主线 Linux、主线 U-Boot、TF-A 文档。

## 钉住的版本

| 来源 | 版本 | 说明 |
|---|---|---|
| ROCKNIX/distribution | `next` 分支，提交 `901d3152fc72b247f66dc05f5ec30a9c321d94ae`（2026-11-10） | 下文 ROCKNIX 路径都在这个提交上 |
| Linux | `v7.2`（提交 `8d3ae59288f1e7d58d76558a6ee96d533bc5019f`） | ROCKNIX H700 用的内核 |
| U-Boot | `v2026.01`（标签对象 `168e3fe6d65a`） | ROCKNIX H700 用的 U-Boot |
| TF-A | `v2.12.0`（标签对象 `5f81f31da846`） | ROCKNIX H700 用的 BL31 |

链接写法：`R:` 开头的路径是
`https://github.com/ROCKNIX/distribution/blob/901d3152fc72b247f66dc05f5ec30a9c321d94ae/<路径>`。
`L:` 开头的是 `https://github.com/torvalds/linux/blob/v7.2/<路径>`。
`U:` 开头的是 `https://github.com/u-boot/u-boot/blob/v2026.01/<路径>`。

标记：**[源码]** 是在源码里看到的。**[推断]** 是我推出来的，到货要验。

## 先说要纠正 ADR 0030 的两处

- **[源码]** `panel-mipi-dpi-spi` 不是树外驱动。它是一个没合进主线的补丁系列（kikuchan98，v2，2025-02-26），
  补丁 `0110` 把 `drivers/gpu/drm/panel/panel-mipi.c` 加进内核树。树外的只有摇杆驱动 `rocknix-joypad`。
- **[源码]** 「21 个显示补丁」是一个文件 `0002-rg35xx-enable-HDMI-LCD.patch`，里面编号 1/21 到 21/21，实际只有 20 个（没有 15/21）。
- **[源码]** RG34XXSP 的屏有两版：`anbernic,rg34xx-sp-panel` 和 `anbernic,rg34xx-sp-v2-panel`（2026-05-15 加的）。
  两版初始化序列不同。ROCKNIX 不自动认，出两份 dtb。我们也要两份都备好。

## 1. 内核

**[源码]** H700 用主线 7.2 原版 tar 包，没有小版本号：
`R:projects/ROCKNIX/packages/linux/package.mk` 第 41–44 行，`PKG_VERSION="7.2"`，
`PKG_URL=https://www.kernel.org/pub/linux/kernel/v7.x/linux-7.2.tar.xz`，
`PKG_SHA256=f9fef3d14c0df53819026f4be74459835c2a0b0dcbf5b5bbd9ea19f0829402b3`。

**[源码]** 打补丁的顺序（`R:scripts/unpack` 第 135–159 行，加上 package.mk 的 `PKG_PATCH_DIRS`）：

1. `R:projects/ROCKNIX/packages/linux/patches/mainline/`：3 个。
2. `R:projects/ROCKNIX/packages/linux/patches/7.2/`：13 个，按版本号自动加。
3. `R:projects/ROCKNIX/devices/H700/patches/linux/`：30 个（另有 1 个 `.disabled` 不打）。
4. 设备树：`R:projects/ROCKNIX/devices/H700/linux/dts/` 整个拷进 `arch/arm64/boot/dts/`（package.mk 的 `post_patch`）。
5. 树外模块 `rocknix-joypad`：`https://github.com/hackbar/rocknix-joypad` 提交 `005033d1ddd8746c771f2c81f1174f2d892541c9`。

### H700 补丁表

「要」= 亮屏加键、Wi‑Fi、声音、电池、背光要用。「后」= 休眠、第二张卡、USB 这些以后要。「跳」= 我们不用。

| 补丁 | 做什么 | 判断 |
|---|---|---|
| `0002-rg35xx-enable-HDMI-LCD` | DE33 显示引擎、H616 TCON（LCD 和 TV）、TCON TOP、HDMI PHY、h616.dtsi 的显示通路和 LCD 引脚、rg35xx 的 LCD 输出、HDMI 接口、GPIO 背光。20 个补丁 | **要**。没有它屏不亮 |
| `0003-Update-sun8i_tcon_top.c` | TCON TOP 的 `PORT_SEL` 写 0x20 而不是 0。原注释「修屏第一行」 | **要**（小，先带上） |
| `0007-rg35xx-add-GPU-opp` | GPU 频率表 | 跳 |
| `0008-…h616_pwm_controller` | H616 PWM 控制器驱动和 dtsi 节点（v8，2026-08-04，未合入） | **要**，只为调背光亮度。不要它就用 0002 的 GPIO 背光，只能开关 |
| `0010-rg35xx-enable-pwm-backlight` | 背光改成 PWM0（PD28），40 µs 周期 | **要**，跟 0008 一起 |
| `0040-Revert-usb-musb-…` | 退回 musb 的一个修复（gadget 用） | 后（USB gadget） |
| `0110-…generic_mipi_panel_driver` | 通用 MIPI-DSI/DPI+SPI 屏驱动 `panel-mipi.c`，从固件文件读时序和初始化序列 | **要** |
| `0111-rg35xx-2024-use-panel-mipi-dpi-spi-driver` | 设备树：spi-gpio 上挂屏节点 | **要** |
| `0124-battery-name` | AXP717 电池的 power_supply 名改成 `battery` | 跳。我们按类型找电池 |
| `0126-…add_additional_hardware_support` | 第二个 TF 卡槽（mmc2）、mmc 别名、两张卡都加 `no-1-8-v` | **要**（别名和 `no-1-8-v`）。第二张卡可后 |
| `0127-enable-mmc1-for-RG35XX-2024` | Wi‑Fi 的 SDIO（mmc1）挪到基础设备树并打开 | **要** |
| `0140-rg35xx-2024-use-rocknix-joypad-driver` | 删掉主线的 gpio-keys 键盘，换成 `rocknix-singleadc-joypad`（键加两个摇杆） | 跳（先用主线 gpio-keys）。要摇杆时再看 |
| `0144-Update-…rg35xx-h.dts` | RG35XX-H 用 | 跳 |
| `0150-add-forcefeedback` | 振动 | 跳 |
| `0151-phy-fix-OTG-host-mode` | phy0 在 musb 和 HCI 间切换（OTG 主机） | 后 |
| `0152-rg35xx-2024-enable-usb-otg` | `dr_mode = "otg"`，ID 脚，VBUS | 后。主线是 `peripheral`，做 gadget 够了 |
| `0153-enable-rgb-leds` | 实际是打开 uart5（PH2/PH3） | 跳 |
| `0154-rocknix-dt-id` | 加 `rocknix-dt-id` 属性 | 跳 |
| `0155-sun4i-set-rgb-connector-as-DSI` | RGB 接口报成 DSI 类型 | 跳。qscreen 不看类型 |
| `0156-rg35xx-plus-add-pcf8563-rtc` | 外接 RTC | 跳（主线 plus 已有） |
| `0157-input-axp20x-pek-…woke-the-system` | 唤醒那一下电源键不上报 | 后（做休眠时要，不然一醒就又睡） |
| `0158-mmc-sunxi-mmc-mask-data0-…` | 第二卡槽的控制器休眠回来掉卡 | 后 |
| `0159-…keep-the-second-sd-card-powered` | 第二卡槽电源常开 | 后 |
| `0160-phy-sun4i-usb-disable-the-clock-…` | USB PHY2 时钟 | 后 |
| `0161-drm-sun4i-gate-the-display-pipeline-…` | 休眠时关显示时钟 | 后 |
| `0162-pinctrl-sunxi-release-the-lcd0-pads-…` | 屏关时 LCD 脚放成高阻。改 pinctrl 驱动、h616.dtsi、panel-mipi.c、板子设备树 | 后。**驱动和设备树要一起拿**（见第 8 节） |
| `0163-asoc-sun4i-codec-suspend-…` | 声卡休眠；喇叭功放电源 cldo1 交给声卡开关 | 后。**驱动和设备树要一起拿**（见第 8 节） |
| `0200-h700-update-opps` | CPU 频率表 | 跳 |
| `0203-…sunxi_v2-for-h616-ahub.patch.disabled` | 不打 | 跳 |
| `0204-dts-Enable-hdmi-sound` | HDMI 声音 | 跳 |
| `0210-h616-cpu-opp-mark-480MHz-as-suspend-opp` | 休眠用 480 MHz | 后 |
| `0901-dts-rg35xx-2024-fix-led-1-color` | LED 颜色 | 跳 |

`mainline/` 三个：`0003-pwm-add-pwm_set_period`（摇杆驱动振动用）、`0004-input-adc-keys-redirect-keycode-316-…`（别的机器用）、
`0005-Bluetooth-btrtl-…RTL8733BU`，都跳。`7.2/` 里是高通 msm 的修复和两个构建小修，都跳。

**[源码]** 主线 v7.4-rc2 的 `sun50i-h616.dtsi` 里还没有 `tcon_lcd0`，主线也没有 `panel-mipi.c`。
所以显示这一块短期内还得带补丁。

## 2. 设备树

**[源码]** 文件：`R:projects/ROCKNIX/devices/H700/linux/dts/allwinner/sun50i-h700-anbernic-rg34xx-sp.dts`。
它不是补丁，是 ROCKNIX 自己的文件，构建时拷进内核树。主线没有 RG34XXSP 的设备树。

包含链：`rg34xx-sp.dts` → `rg35xx-sp.dts`（主线，有盖子）→ `rg35xx-plus.dts`（主线，Wi‑Fi、蓝牙、RTC）→ `rg35xx-2024.dts`（主线，ROCKNIX 补丁改得最多）。

RG34XXSP 自己只改三处：

```dts
#include "sun50i-h700-anbernic-rg35xx-sp.dts"
/ {
	model = "Anbernic RG34XX-SP";
	compatible = "anbernic,rg34xx-sp", "allwinner,sun50i-h700";
	rocknix-dt-id = "sun50i-h700-anbernic-rg34xx-sp";
};
&panel {
	compatible = "anbernic,rg34xx-sp-panel", "panel-mipi-dpi-spi";
};
&joypad {
	invert-absrx;
	invert-absry;
	amux-count = <4>;
};
```

v2 屏那份是 `sun50i-h700-anbernic-rg34xx-sp-v2-panel.dts`，只把屏换成 `"anbernic,rg34xx-sp-v2-panel"`。

下面的节点是我在本地把 30 个 H700 补丁打到 v7.2 的设备树上看到的。
苹果的 `patch` 有三处没打上：0010 末尾的 `&pwm { status = "okay"; }`，0126 里 rg35xx-h 的一段，0204 的 HDMI 声音。
只有第一处跟我们有关，内容已知，下面照补丁补上了。

### 2.1 键码总表

**[源码]** 键码数值来自 `include/uapi/linux/input-event-codes.h`。

| 键 | GPIO | evdev 代码 | 数值 | 在哪个输入设备 |
|---|---|---|---|---|
| A | PA0 | `BTN_EAST` | 305 (0x131) | 键盘 |
| B | PA1 | `BTN_SOUTH` | 304 (0x130) | 键盘 |
| X | PA3 | `BTN_NORTH` | 307 (0x133) | 键盘 |
| Y | PA2 | `BTN_WEST` | 308 (0x134) | 键盘 |
| 上 | PA6 | `BTN_DPAD_UP` | 544 (0x220) | 键盘 |
| 下 | PE0 | `BTN_DPAD_DOWN` | 545 (0x221) | 键盘 |
| 左 | PA8 | `BTN_DPAD_LEFT` | 546 (0x222) | 键盘 |
| 右 | PA9 | `BTN_DPAD_RIGHT` | 547 (0x223) | 键盘 |
| L1 | PA10 | `BTN_TL` | 310 (0x136) | 键盘 |
| R1 | PA12 | `BTN_TR` | 311 (0x137) | 键盘 |
| L2 | PA11 | `BTN_TL2` | 312 (0x138) | 键盘 |
| R2 | PA7 | `BTN_TR2` | 313 (0x139) | 键盘 |
| Select | PA5 | `BTN_SELECT` | 314 (0x13a) | 键盘 |
| Start | PA4 | `BTN_START` | 315 (0x13b) | 键盘 |
| 菜单键 M（主线标签 "Key Menu"，ROCKNIX 标签 "GPIO BTN_F"） | PE3 | `BTN_MODE` | 316 (0x13c) | 键盘 |
| 左摇杆按下 | PE8 | `BTN_THUMBL` | 317 (0x13d) | 只在 ROCKNIX 的 joypad 里 |
| 右摇杆按下 | PE9 | `BTN_THUMBR` | 318 (0x13e) | 只在 ROCKNIX 的 joypad 里 |
| 音量加 | PE1 | `KEY_VOLUMEUP` | 115 | `gpio-keys-volume`，开了自动连发 |
| 音量减 | PE2 | `KEY_VOLUMEDOWN` | 114 | `gpio-keys-volume`，开了自动连发 |
| 电源 | AXP717 PEK | `KEY_POWER` | 116 | `axp20x-pek`（MFD 自动建，设备树里没节点） |
| 盖子 | PE7，低有效 | `EV_SW` / `SW_LID` | 0 | `gpio-keys-lid` |

「键盘」两种来源：

- **主线 v7.2**：`gpio-keys-gamepad` 节点（`compatible = "gpio-keys"`），15 个键，中断驱动。`L:arch/arm64/boot/dts/allwinner/sun50i-h700-anbernic-rg35xx-2024.dts`。
- **ROCKNIX**：补丁 0140 删掉上面那个，换成 `rocknix-singleadc-joypad`，名字 "H700 Gamepad"，每 10 ms 轮询一次 GPIO，代码一样。另加两个摇杆按下。

主线节点里一个键长这样（其余照表）：

```dts
gpio_keys_gamepad: gpio-keys-gamepad {
	compatible = "gpio-keys";
	button-a {
		label = "Action-Pad A";
		gpios = <&pio 0 0 GPIO_ACTIVE_LOW>; /* PA0 */
		linux,input-type = <EV_KEY>;
		linux,code = <BTN_EAST>;
	};
	button-menu {
		label = "Key Menu";
		gpios = <&pio 4 3 GPIO_ACTIVE_LOW>; /* PE3 */
		linux,input-type = <EV_KEY>;
		linux,code = <BTN_MODE>;
	};
	/* …共 15 个，见上表… */
};
```

**[推断]** A 用 `BTN_EAST`、B 用 `BTN_SOUTH`，是按位置给的（任天堂排法：A 在右，B 在下）。
工作区里 `crates/qscreen/src/input.rs` 的 `KEYMAP` 已按这些码写了（A=0x131、B=0x130、X=0x133、Y=0x134、菜单=0x13c），和上表一致。

### 2.2 摇杆（ADC）

**[源码]** 摇杆只在 ROCKNIX 的 joypad 里。十字键和 ABXY 都不在 ADC 上，全是 GPIO。

```dts
joypad: rocknix-singleadc-joypad {
	compatible = "rocknix-singleadc-joypad";
	joypad-name = "H700 Gamepad";
	pwms = <&pwm 2 1000000 0>;           /* 振动 */
	pinctrl-0 = <&joy_mux_pin>, <&pwm2_pin>;   /* PI0, PH2 */
	io-channel-names = "amux_adc";
	io-channels = <&gpadc 0>;            /* GPADC 通道 0 */
	amux-count = <0>;                    /* RG34XXSP 改成 4 */
	amux-channel-mapping = <0 2 1 3>;    /* ABS_RY ABS_RX ABS_Y ABS_X */
	amux-a-gpios = <&pio 8 1 GPIO_ACTIVE_LOW>;  /* PI1 */
	amux-b-gpios = <&pio 8 2 GPIO_ACTIVE_LOW>;  /* PI2 */
	button-adc-scale = <2>; button-adc-deadzone = <128>;
	button-adc-fuzz = <32>; button-adc-flat = <32>;
	abs_x-p-tuning = <70>; … invert-absx; invert-absy;  /* RG34XXSP 另加 invert-absrx、invert-absry */
	poll-interval = <10>;
	sw1 … sw17 { gpios = …; linux,code = <BTN_…>; };  /* 同上表 */
};
```

**[源码]** 四个轴共用一个 GPADC 通道，靠 PI1、PI2 两个 GPIO 选模拟开关（4 选 1）。
驱动报 `ABS_X/ABS_Y/ABS_RX/ABS_RY`，范围 ±32760（`rocknix-singleadc-joypad.c` 第 892–901 行）。
主线的 `adc-joystick` 不会切模拟开关，所以不能直接替。ADR 0030 说摇杆先当十字键，第一版可以不做。

### 2.3 屏

```dts
reg_lcd: regulator-gpio-lcd-vdd {
	compatible = "regulator-fixed";
	regulator-min-microvolt = <3300000>;
	regulator-max-microvolt = <3300000>;
	regulator-name = "vdd-lcd";
	gpio = <&pio 8 15 GPIO_ACTIVE_HIGH>; // PI15
	enable-active-high;
};
spi_lcd: spi {
	compatible = "spi-gpio";
	sck-gpios = <&pio 8 9 GPIO_ACTIVE_HIGH>;  // PI9
	mosi-gpios = <&pio 8 10 GPIO_ACTIVE_HIGH>; // PI10
	cs-gpios = <&pio 8 8 GPIO_ACTIVE_HIGH>;   // PI8
	num-chipselects = <1>;
	panel: panel@0 {
		compatible = "anbernic,rg35xx-plus-panel", "panel-mipi-dpi-spi"; /* RG34XXSP 覆盖成 rg34xx-sp-panel */
		reg = <0>;
		spi-max-frequency = <3125000>;
		spi-3wire;
		reset-gpios = <&pio 8 14 GPIO_ACTIVE_LOW>; // PI14
		backlight = <&backlight>;
		power-supply = <&reg_lcd>;
		pinctrl-0 = <&lcd0_rgb888_pins>;     /* PD0–PD27 */
		pinctrl-1 = <&lcd0_suspend_pins>;    /* 补丁 0162 加的 */
		pinctrl-names = "default", "sleep";
		port { panel_in_rgb: endpoint { remote-endpoint = <&tcon_lcd0_out_lcd>; }; };
	};
};
&de { status = "okay"; };
&tcon_lcd0 { status = "okay"; };
&tcon_lcd0_out_lcd { remote-endpoint = <&panel_in_rgb>; };
```

**[源码]** 屏的 SPI 只用来发初始化序列。画面走 RGB888 并口（TCON LCD0）。

### 2.4 背光

```dts
backlight: backlight {
	compatible = "pwm-backlight";
	pwms = <&pwm 0 40000 0>;            /* PWM0，40 µs */
	pinctrl-0 = <&lcd_backlight_pin>;   /* PD28，function "pwm0" */
	pinctrl-names = "default";
};
&pwm { status = "okay"; };
```

**[源码]** 不打 0008/0010 时，0002 第 21 个补丁给的是 `gpio-backlight`（PD28，只能开关）。

### 2.5 声音

```dts
&codec {
	/* Both speakers and headphone jack connected to 74HC4052D analog mux*/
	allwinner,audio-routing = "Speaker", "LINEOUT",
				  "Headphone", "LINEOUT";
	allwinner,pa-gpios = <&pio 8 5 GPIO_ACTIVE_HIGH>; // PI5  功放使能
	allwinner,pa-supply = <&reg_cldo1>;               // 补丁 0163 加的
	hp-det-gpios = <&pio 8 3 GPIO_ACTIVE_HIGH>;       // PI3  耳机插入
	status = "okay";
};
```

**[源码]** 喇叭和耳机都接在 LINEOUT 上，中间一个 74HC4052D 模拟开关。驱动是主线的 `sun4i-codec`（`allwinner,sun50i-h616-codec`）。
**[源码]** ROCKNIX 的 ALSA UCM 只开 `DAC Playback Switch`、把 `DAC Playback Volume` 设成 63
（`R:projects/ROCKNIX/packages/audio/alsa-ucm-conf/patches/H700/0002_Add-Allwinner-H616-configuration.patch`）。
醒来后它再开一次 DAC：`amixer -c0 sset DAC on`（`R:projects/ROCKNIX/packages/hardware/quirks/platforms/H700/sleep.d/post/003-codec`）。

### 2.6 电源、电池、存储、Wi‑Fi（摘要）

- **[源码]** AXP717 在 `r_i2c` 0x34。子节点：`axp717-adc`、`axp717-battery-power-supply`（`x-powers,no-thermistor`）、`axp717-usb-power-supply`（输入限流 1.5 A）。
  电池：`simple-battery`，充电最大 1.024 A，满电 4.2 V。
- **[源码]** 电压：dcdc1 vdd-cpu 0.9–1.16 V，dcdc2 vdd-gpu-sys，dcdc3 vdd-dram **1.1 V**，cldo3 vcc-io 3.3 V 常开，cldo4 vcc-wifi，aldo4 1.8 V。
- **[源码]** mmc0：TF 卡 1，CD 是 PF6，`no-1-8-v`。mmc2：TF 卡 2，CD 是 PE22。mmc1：Wi‑Fi SDIO，`non-removable`。
  别名 `mmc0=&mmc0`、`mmc1=&mmc2`、`mmc2=&mmc1`。主线 v7.2 只有 `serial0` 别名，不打 0126 时 mmcblk 编号不固定。
- **[源码]** Wi‑Fi：mmc1 上的 RTL8821CS，`wifi@1`，中断 PG15，复位 PG18（`mmc-pwrseq-simple`，带 RTC 的 32 kHz 时钟输出），供电 cldo4。
- **[源码]** 蓝牙在 uart1（RTL8821CS-BT），我们不用。

## 3. 内核配置

**[源码]** 文件：`R:projects/ROCKNIX/devices/H700/linux/linux.aarch64.conf`（头部写 7.2.0）。要的选项：

| 方面 | 选项 |
|---|---|
| 显示 | `DRM=y` `DRM_SUN4I=y` `DRM_SUN8I_MIXER=y` `DRM_SUN8I_TCON_TOP=y` `DRM_SUN50I_PLANES=y`（0002 加的）`SUN8I_DE2_CCU=y` `SUN50I_DE2_BUS=y` `DRM_KMS_HELPER=y` `DRM_FBDEV_EMULATION=y` |
| HDMI（可关） | `DRM_SUN8I_DW_HDMI=y` `DRM_DW_HDMI=y` |
| 屏 | `DRM_PANEL=y` `DRM_PANEL_MIPI=y`（0110 加的）`DRM_MIPI_DBI=y` `DRM_PANEL_BRIDGE=y` `SPI_GPIO=y` `SPI_BITBANG=y` |
| 背光 | `PWM=y` `PWM_SUN8I=y`（0008 加的）`BACKLIGHT_CLASS_DEVICE=y` `BACKLIGHT_PWM=y` `BACKLIGHT_GPIO=y` |
| 声音 | `SND=y` `SND_SOC=y` `SND_SUN4I_CODEC=y`（I2S、SPDIF、HDMI codec 也开着，可关） |
| PMIC、电池 | `MFD_AXP20X=y` `MFD_AXP20X_I2C=y` `REGULATOR_AXP20X=y` `AXP20X_ADC=y` `AXP20X_POWER=y` `BATTERY_AXP20X=y` `CHARGER_AXP20X=y` `INPUT_AXP20X_PEK=y` `I2C_MV64XXX=y` `POWER_SUPPLY=y` |
| Wi‑Fi | `CFG80211=y` `MAC80211=y` `RTW88=y` `RTW88_CORE=y` `RTW88_SDIO=y` `RTW88_8821C=y` `RTW88_8821CS=y` |
| 键 | `KEYBOARD_GPIO=y` `KEYBOARD_GPIO_POLLED=y` `INPUT_EVDEV=y` |
| 摇杆用（可关） | `SUN20I_GPADC=y` `IIO=y` `JOYSTICK_ADC=y` `INPUT_PWM_VIBRA=y` |
| 存储 | `MMC=y` `MMC_SUNXI=y` `MMC_BLOCK=y` `SQUASHFS=y` |
| USB | `USB_MUSB_HDRC=y` `USB_MUSB_SUNXI=y` `USB_MUSB_DUAL_ROLE=y` `PHY_SUN4I_USB=y` `NOP_USB_XCEIV=y` `USB_EHCI_HCD(_PLATFORM)=y` `USB_OHCI_HCD(_PLATFORM)=y` `USB_GADGET=y` `USB_CONFIGFS=y` `USB_CONFIGFS_NCM/ECM/RNDIS/F_FS/MASS_STORAGE=y` `USB_ROLE_SWITCH=y` |
| 串口 | `SERIAL_8250=y` `SERIAL_8250_DW=y` `SERIAL_8250_CONSOLE=y` |
| 固件 | `FW_LOADER=y` `EXTRA_FIRMWARE`（构建时改写，见第 4、6 节）`EXTRA_FIRMWARE_DIR="external-firmware"` |
| 其它 | `ARCH_SUNXI=y` `SUN50I_H616_CCU=y` `SUNXI_RSB=y` `SUNXI_NMI_INTC=y` `RTC_DRV_SUN6I=y` `RTC_DRV_PCF8563=y` `LEDS_GPIO=y` `CPUFREQ_DT=y` `ARM_ALLWINNER_SUN50I_CPUFREQ_NVMEM=y` `SUN8I_THERMAL=y` `NVMEM_SUNXI_SID=y` `CMA_SIZE_MBYTES=32` |

**[源码]** 几乎全是 `=y`，不靠模块。蓝牙是 `=m`。

## 4. 屏的固件文件

- **[源码]** 位置：`R:projects/ROCKNIX/packages/linux-firmware/kernel-firmware/extra-firmware/panels/anbernic,rg34xx-sp-panel.panel`（562 字节，2025-07-13 加）
  和 `…/anbernic,rg34xx-sp-v2-panel.panel`（826 字节，2026-05-15 加，提交 `c78399656f`）。
- **[源码]** 是提交进仓库的二进制。仓库里没有文本源，也没有生成脚本。
- **[源码]** 格式在补丁 0110 的 `panel-mipi.c` 注释里：
  15 字节魔数 `PANEL-FIRMWARE\0`、1 字节版本（1）、48 字节配置（大端）、若干条 32 字节时序、剩下是初始化序列。
  初始化序列：`0x00` 等 10 ms；`0x01–0x7f` 后跟命令和 (n-1) 个参数；`0x80` 等 100 ms。
- **[源码]** 内核怎么找：取设备树 `compatible` 的第一个字符串，拼成 `panels/<compatible>.panel`，调 `request_firmware()`（补丁第 709–715 行）。
  ROCKNIX 把它编进内核：package.mk 第 243–262 行把 `rtw88/rtw8821c_fw.bin`、两个蓝牙文件和所有 `panels/*.panel` 拷到 `external-firmware/`，写进 `CONFIG_EXTRA_FIRMWARE`。
  我们也编进内核，就不用在根文件系统里放 `/lib/firmware`。

我解出来的两份内容（脚本自己写的，按补丁里的结构体）：

| 文件 | 大小 | 时序 | 其它 |
|---|---|---|---|
| `rg34xx-sp-panel` | 71×48 mm | 720×480，h 47/4/42，v 33/4/16，26 MHz → 60 Hz；第二条 52 MHz → 120 Hz | 复位后 1 ms，初始化前 10 ms，睡眠 120 ms，背光 120 ms；`bus_flags=0xa`；序列以 `FF 30 52 01` 开头 |
| `rg34xx-sp-v2-panel` | 71×48 mm | 只有 60 Hz 一条 | 复位后 10 ms，初始化前 50 ms；序列完全不同 |

**[源码]** 时序 flags 0xa 是 `NHSYNC|NVSYNC`。`bus_flags` 0xa 是 `DE_HIGH|PIXDATA_DRIVE_NEGEDGE`。
**[推断]** v1 的 `FF 30 52 xx` 是 NV3052C 的翻页命令，v1 应该是 NV3052C。v2 是哪个芯片看不出来。
**[推断]** ROCKNIX 不认屏的版本。用错了 dtb，屏不亮或花屏。到货先用 v1 试，不亮换 v2。

## 5. 引导链

### 5.1 组成

| 环节 | 内容 | 来源 |
|---|---|---|
| BROM | 从 SD 卡第 16 扇区（8 KiB）读 SPL；H3 以后的芯片 8 KiB 没有再看 128 KiB | **[源码]** `U:doc/board/allwinner/sunxi.rst` 第 117–130 行 |
| SPL + U-Boot | 主线 U-Boot `v2026.01`，一个文件 `u-boot-sunxi-with-spl.bin`，里面带 BL31 | **[源码]** `R:projects/ROCKNIX/devices/H700/packages/u-boot-DDR4/package.mk` |
| BL31 | TF-A `v2.12.0`，`PLAT=sun50i_h616`，`bl31.bin`，跑在 DRAM 里 | **[源码]** `R:projects/ROCKNIX/devices/H700/options`、`R:projects/ROCKNIX/packages/tools/atf/package.mk`、TF-A `docs/plat/allwinner.rst` 的 H616 一节 |
| 内核 | `Image`（initramfs 编在里面），文件名 `KERNEL` | **[源码]** `options` 的 `KERNEL_TARGET="Image"` |
| 设备树 | `dtb.img`（就是某一个 dtb 改了名） | **[源码]** `R:projects/ROCKNIX/config.xml` 的 `fdt="dtb.img"` |
| 启动配置 | `extlinux/extlinux.conf`，不用 boot.scr | **[源码]** `config.xml` 的 `mkimage_options="dtb,extlinux,uboot"` |

### 5.2 U-Boot 的两个变体

**[源码]** ROCKNIX 出两份 U-Boot，内存类型不同：

- DDR4：`anbernic_rg35xx_h700_lpddr4_defconfig`（`R:projects/ROCKNIX/devices/H700/packages/u-boot-DDR4/sources/configs/`）。
  它等于主线的 `U:configs/anbernic_rg35xx_h700_defconfig`，再加 4 行：`AXP_DISABLE_BOOT_ON_POWERON=y`、`EFI_LOADER=n`、`BOOTDELAY=0`、状态灯（`LED_STATUS_BIT=267`，就是 PI11 红灯）。
- DDR3：`anbernic_rg35xx_h700_lpddr3_defconfig`，DRAM 参数不同，`SUNXI_DRAM_H616_LPDDR3=y`，`AXP_DCDC3_VOLT=1200`。
- 两个补丁：`0001` 改 LPDDR3 的 TPR6 取位（只影响 DDR3）；`0002` 插 USB 不开机、只充电。

**[源码]** 升级脚本按 dcdc3 电压认内存：1.1 V 是 DDR4，1.2 V 是 DDR3（`R:projects/ROCKNIX/devices/H700/bootloader/update.sh`）。
**[推断]** RG34XXSP 的 ROCKNIX 设备树在 DDR4 和 DDR3 两组里都有。我们的板子是哪种不知道。
设备树里 dcdc3 写的是 1.1 V，倾向 LPDDR4。两份 U-Boot 都备好。SPL 初始化 DRAM 失败时屏上什么也没有，只能看串口或灯。

### 5.3 TF-A

**[源码]** `v2.12.0` 加两个 ROCKNIX 补丁（`R:projects/ROCKNIX/packages/tools/atf/patches/H700/`）：
`000-use-gcc-for-asm`（构建），`001-allwinner-h616-psci-system-suspend`（PSCI SYSTEM_SUSPEND：把一段代码拷进 SRAM A1，DRAM 自刷新，WFI 等唤醒）。
它要 `SUNXI_SYSTEM_SUSPEND=1` 和 `h700-suspend-stub`（`https://github.com/MagnominusGit/h700-suspend-stub` 提交 `712653d1…`）。
**[推断]** 只要开机，用原版 v2.12.0 就行。ADR 0030 第 5 条「合上盖子休眠」要深睡，到那时再加这两个。
**[源码]** H616 没有 SCP，`SUNXI_PSCI_USE_SCPI=0`；BL31 的 PMIC 设置只认 AXP805（`plat/allwinner/sun50i_h616/platform.mk`），AXP717 交给 U-Boot。

### 5.4 SD 卡布局

**[源码]** `R:scripts/mkimage`、`R:distributions/ROCKNIX/options` 第 190–203 行、`R:projects/ROCKNIX/bootloader/mkimage`：

| 位置 | 内容 |
|---|---|
| 0 | MBR（`PARTITION_TABLE="msdos"`） |
| 8 KiB 起 | `u-boot-sunxi-with-spl.bin`（`dd bs=1K seek=8`） |
| 扇区 32768（16 MiB）起，2048 MiB | 分区 1，FAT32，卷标 `ROCKNIX`，boot 标志 |
| 紧接着，32 MiB（首次开机再扩） | 分区 2，ext4，卷标 `STORAGE` |

分区 1 里的文件：`KERNEL`、`KERNEL.md5`、`SYSTEM`（squashfs）、`SYSTEM.md5`、`extlinux/extlinux.conf`、`device_trees/*.dtb`、`overlays/*.dtbo`、`dtb.img`。

`extlinux.conf`（DDR4 那份）：

```
LABEL ROCKNIX
  LINUX /KERNEL
  FDT /dtb.img
  APPEND boot=LABEL=ROCKNIX disk=LABEL=STORAGE quiet console=ttyS0,115200 console=tty0 systemd.debug_shell=ttyS0
```

DDR3 那份多一行 `FDTOVERLAYS /overlays/sun50i-h700-anbernic-rg35xx-2024-ddr3.dtbo`（把 dcdc3 改成 1.2 V）。

**[推断]** 新烧的卡上 `dtb.img` 是哪个 dtb，仓库里没找到写它的代码。升级时 `update.sh` 按 `/proc/device-tree/rocknix-dt-id` 拷对应的 dtb。
首次大概是人自己拷。我们自己的镜像直接放 RG34XXSP 的 dtb，不需要这一步。

### 5.5 哪个卡槽

**[源码]** U-Boot 文档：BROM 找「接在第一个 MMC 控制器上的」SD 卡（`sunxi.rst` 第 117–118 行）。第一个控制器是 mmc0，CD 脚 PF6。
**[推断]** mmc0 就是机壳上标 TF1 的槽（厂家系统卡插的那个）。TF2 接在 mmc2（H616 的 eMMC 控制器），BROM 会不会从 TF2 起没查到一手资料。
系统卡插 TF1。

## 6. Wi‑Fi 固件

- **[源码]** 驱动要 `rtw88/rtw8821c_fw.bin`（`L:drivers/net/wireless/realtek/rtw88/rtw8821c.c` 第 1981、2065 行）。
- **[源码]** 来自 linux-firmware `20260309`（`R:projects/ROCKNIX/packages/linux-firmware/kernel-firmware/package.mk`），路径 `rtw88/rtw8821c_fw.bin`。
  H700 的清单：`R:projects/ROCKNIX/devices/H700/config/kernel-firmware.dat`。
- **[源码]** 驱动用主线 `rtw88_8821cs`。仓库里有树外的 `lwfinger/rtw88` 包，但 H700 的 `ADDITIONAL_DRIVERS` 是空的，不用它。
- **[源码]** 蓝牙的 `rtl_bt/rtl8821cs_fw.bin`、`rtl8821cs_config.bin` 我们不用。

## 7. 盖子

- **[源码]** 在主线 `L:arch/arm64/boot/dts/allwinner/sun50i-h700-anbernic-rg35xx-sp.dts`，RG34XXSP 原样继承：

```dts
gpio-keys-lid {
	compatible = "gpio-keys";
	lid-switch {
		label = "Lid Switch";
		gpios = <&pio 4 7 GPIO_ACTIVE_LOW>; /* PE7 */
		linux,can-disable;
		linux,code = <SW_LID>;
		linux,input-type = <EV_SW>;
		wakeup-event-action = <EV_ACT_DEASSERTED>;
		wakeup-source;
	};
};
```

- **[源码]** 事件是 `EV_SW`、`SW_LID`（代码 0）。值 1 是合上，0 是打开。打开盖子（信号撤销）能唤醒。
- **[源码]** ROCKNIX 没有针对霍尔传感器的特殊处理（H700 的 quirks 和补丁里都没找到）。
- **[源码]** 盖子是单独一个输入设备（`gpio-keys-lid`）。工作区里 qscreen 的 `input.rs` 已经按 `EV_SW`/`SW_LID` 认它。

## 8. 第一次开机可能踩的坑

1. **串口**：**[源码]** uart0 用 PH0（TX）、PH1（RX），115200 8N1（`stdout-path = "serial0:115200n8"`，ROCKNIX 命令行 `console=ttyS0,115200`）。
   **[推断]** 板上是测试点，不是插座。焊线要提前准备。没串口时只能看 PI11 红灯（ROCKNIX 的 U-Boot 点它）和屏。U-Boot 本身不点屏。
2. **屏两版**：见第 4 节。备两个 dtb。
3. **内存两种**：见 5.2。备两份 U-Boot。
4. **补丁要成对拿**：
   - `0163` 把 cldo1 的 `regulator-always-on` 删了，改由声卡开关功放电源。只拿设备树不拿驱动，喇叭没电。最小版本保留主线的 always-on。
   - `0162` 在设备树里加了 `lcd0_suspend_pins`（功能名 `io_disabled`），驱动里才有这个功能。只拿设备树，pinctrl 解析失败，屏驱动起不来。
   - `0140`、`0150` 的设备树引用 `&pwm`。不打 `0008` 时 `&pwm` 节点不存在，dtc 报错。
5. **Wi‑Fi 偶尔不起**：**[源码]** ROCKNIX 开机后 10、20、30 秒各查一次。SDIO 设备 `sdio:*v024CdC821*` 没绑驱动就手动写 `/sys/bus/sdio/drivers/rtw88_8821cs/bind`（`R:projects/ROCKNIX/packages/hardware/quirks/platforms/H700/040-wifi_probe_retry`）。
   它还关掉省电：`iw dev wlan0 set power_save off`（`R:projects/ROCKNIX/devices/H700/filesystem/usr/lib/udev/rules.d/wlan0.powersave.off.rules`）。我们的 qnet 要做同样两件事。
6. **mmcblk 编号**：不打 0126 的别名，Wi‑Fi 和两张卡的编号不固定。根分区按卷标找，不按编号。
7. **HDMI**：0002 也开 HDMI。qscreen 选「第一个连着、有模式的接口」。插着 HDMI 开机可能选到 HDMI。要么关 HDMI 节点，要么按接口类型挑。
8. **USB**：主线 `dr_mode = "peripheral"`，做 USB 网卡（NCM）调试够了。ROCKNIX 为 gadget 退回了一个 musb 修复（0040），原因补丁里没写。先不打，出问题再看。
9. **休眠**：深睡要 TF-A 补丁、0157、0161、0162、0163、0210 一起。ROCKNIX 默认 `suspendmode mem`。第一版不做。
10. **ROCKNIX 不在主线的东西**：显示通路、屏驱动、PWM 控制器都是没合入的补丁。主线升级时它们可能打不上。钉住 7.2。

## 查不到的

- RG34XXSP 是 LPDDR4 还是 LPDDR3。只有设备树里 dcdc3 1.1 V 这一条线索。
- 怎么从机器上分辨屏是 v1 还是 v2。仓库里没有自动判断。
- 新烧的卡上 `dtb.img` 由谁放。
- BROM 能不能从 TF2 起。
- 串口测试点在板上哪里。
- RG34XXSP 和 RG35XX SP 的 GPIO 是不是完全一样。ROCKNIX 的设备树只改了屏和摇杆，说明它当作一样。到货用 `evtest` 逐个按一遍。
