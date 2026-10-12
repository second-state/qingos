# UNO Q + Media Carrier + 微雪 8 寸 DSI 屏：怎么点亮

日期：2026-10-12。只读调研，没有上板。每条结论带来源。标「推断」的没有在实物上验过。

## 结论先说

1. Media Carrier 把 QRB2210 的 **DSI0 四条数据线**直接引到 22 针 DISPLAY 座。中间没有桥片。屏的 I2C 走 **CCI_I2C0**（SoC GPIO 22/23），不走 GENI I2C。
2. Arduino 出厂内核（7.0.0）用主线的 **jadard-jd9365da-h3** 面板驱动点这块屏，compatible 是 `waveshare,8.0-dsi-touch-a`。屏上的小单片机用 **gpio-waveshare-dsi** 驱动管电源、复位和背光。触摸是 **goodix,gt9271**，没接中断，内核轮询。
3. 这两样驱动在 **Linux v7.2** 进了主线。擎现在用的 **6.18 没有**。6.18 有 jadard 驱动，但不认微雪这块屏。
4. QCM2290 的 MDSS、DPU、DSI 控制器、14nm PHY 在 6.18 主线都有。msm 驱动支持 dumb buffer。qscreen 现在的 ioctl 路径能用。
5. QCM2290 的 DPU **不能硬件转 90 度**。只能转 0、180 和镜像。屏本身是竖的（800×1280）。擎要竖用就不用转。要横用，qscreen 自己转像素和触摸坐标。
6. DSI 只有一路。接了屏，USB‑C 的 DisplayPort 就没了。Arduino 的配置工具也这样互斥。

## 1. Media Carrier 的 DSI 接法

### 1.1 连接器

Arduino 官方引脚图（[ASX00083-full-pinout.pdf](https://docs.arduino.cc/resources/pinouts/ASX00083-full-pinout.pdf)）里 DISPLAY 座 22 针：

| 针 | 信号 |
|---|---|
| 1, 4, 7, 10, 13, 16, 19 | GND |
| 2 / 3 | MIPI_DSI0_L0_M / L0_P |
| 5 / 6 | MIPI_DSI0_L1_M / L1_P |
| 8 / 9 | MIPI_DSI0_CLK_M / CLK_P |
| 11 / 12 | MIPI_DSI0_L2_M / L2_P |
| 14 / 15 | MIPI_DSI0_L3_M / L3_P |
| 17, 18 | NC |
| 20 | CCI_I2C_SCL0 |
| 21 | CCI_I2C_SDA0 |
| 22 | +3V3 OUT |

要点：

- DSI0 四条数据线直通。没有桥片。
- I2C 是 **CCI_I2C0**，JMEDIA 上对应 SoC 的 **GPIO_22（SDA）/ GPIO_23（SCL）**（同一份引脚图 JMEDIA 表）。CCI 是高通相机子系统的 I2C 控制器，不是 GENI 的 i2c0/i2c1。
- 座上**没有触摸中断脚**（17、18 是 NC）。
- 座上**没有 5 V**。微雪说屏要 5 V、0.8 A（[微雪 wiki](https://www.waveshare.com/wiki/8-DSI-TOUCH-A)）。Arduino 文档只说整板要 5 V / 3 A 电源（[用户手册](https://docs.arduino.cc/tutorials/uno-media-carrier/user-manual/)）。屏的 5 V 从哪里接：**没查到**。推断：从载板的 4 针电源座（3V3 / 5V / VIN / GND）用 2 针线接到屏的电源口，微雪在别的主机上就是这样接的。
- 载板上的 I2C 经过两颗 TI TCA9406 电平转换（1.8 V ↔ 3.3 V）（用户手册「Voltage-Level Translators」）。

### 1.2 Arduino 出厂内核怎么描述这块屏

Arduino 的内核在 [arduino/linux-qcom](https://github.com/arduino/linux-qcom)，分支 `qcom-v7.0.0-unoq`（还有 `qcom-v6.16.7-unoq`、`qcom-v6.19.0-unoq`、`qcom-v7.0.14-unoq`）。设备树拆成一个底座加一组 overlay（`arch/arm64/boot/dts/qcom/`）：

| 文件 | 作用 |
|---|---|
| `qrb2210-arduino-imola-base.dts` | 底座。`mdss`、`mdss_dsi0`、`mdss_dsi0_phy` 开着；ANX7625 在 i2c1 的 0x58，**没有 DSI 输入端口** |
| `qrb2210-arduino-imola-video_sound-usbc.dtso` | 给 ANX7625 加 `port@0`，把 `mdss_dsi0_out` 接过去。这是 USB‑C 出 DP 的那条 |
| `qrb2210-arduino-imola-carrier-media.dtso` | 开 `camss`、`cci`；载板上的 PCA9555（cci_i2c0 的 0x26）管相机电源和 LED |
| `qrb2210-arduino-imola-carrier-media-panel-8in_touch_a-dsi.dtso` | **这块屏** |

8 寸屏 overlay 全文（[链接](https://github.com/arduino/linux-qcom/blob/qcom-v7.0.0-unoq/arch/arm64/boot/dts/qcom/qrb2210-arduino-imola-carrier-media-panel-8in_touch_a-dsi.dtso)）的要点：

- `cci_i2c0` 上两个设备：`gpio@45` compatible `waveshare,dsi-touch-gpio`；`goodix@5d` compatible `goodix,gt9271`，`reset-gpio = <&wsgpio 9>`，**没有 interrupts**。
- 三个 `regulator-fixed` 由 wsgpio 的 0（AVDD）、4（IOVCC）、8（VCC）控制。
- `mdss_dsi0` 下 `dsi_panel@0`，compatible `"waveshare,8.0-dsi-touch-a", "jadard,jd9365da-h3"`，`reset-gpio = <&wsgpio 1 GPIO_ACTIVE_LOW>`，`backlight = <&wsgpio>`，`vdd` / `vccio` 接上面两个 regulator。
- `mdss_dsi0_out` 的 `data-lanes = <0 1 2 3>`：四线。
- `mdss_dsi0` 的 `vdda-supply = <&pm4125_l5>`。

Arduino 的配置工具 [arduino-linux-config](https://github.com/arduino/arduino-linux-config) 的 `internal/registry/registry.go` 把 `display=8-dsi-touch-a` 对到 `carrier-media.dtbo` + `carrier-media-panel-8in_touch_a-dsi.dtbo`，并标 `video_sound-usbc.dtbo` 为不兼容。用户手册的命令：`sudo arduino-linux-config carrier enable media-carrier display=8-dsi-touch-a`，然后重启。

Arduino 文档说载板只认三块微雪屏：5、8、10.1 寸 DSI TOUCH A（[用户手册「Compatible MIPI DSI Displays」](https://docs.arduino.cc/tutorials/uno-media-carrier/user-manual/)）。

## 2. 这块屏的驱动

### 2.1 屏的硬件

微雪 wiki（[8-DSI-TOUCH-A](https://www.waveshare.com/wiki/8-DSI-TOUCH-A)）：

- 8 寸 IPS，800×1280，60 Hz，DSI。默认竖屏。
- 显示 IC **JD9365**。触摸 IC **GT9271**，十点电容。
- 板上有一颗单片机，I2C 地址 **0x45**，管电源、复位、背光。wiki 没写寄存器表；ESP32 那节写背光是 0x45 的 0x86 寄存器。
- 树莓派的 overlay 名：`dtoverlay=vc4-kms-dsi-waveshare-panel-v2,8_0_inch_a`。
- 树莓派的旋转方法：`video=DSI-1:800x1280M@60,rotate=270`（只对 fbcon 起作用）加 udev 的 `LIBINPUT_CALIBRATION_MATRIX`。

### 2.2 不是树莓派那套老驱动

树莓派下游的 `panel-waveshare-dsi.c`（[raspberrypi/linux rpi-6.12.y](https://raw.githubusercontent.com/raspberrypi/linux/rpi-6.12.y/drivers/gpu/drm/panel/panel-waveshare-dsi.c)）是老一代「DSI LCD」系列的驱动。它用 I2C 寄存器 0xAA / 0xAB / 0xAD / 0xC0 控制，compatible 是 `waveshare,8.0inch-panel`，模式是 1280×800 两线。**它不是这块屏的**。这块屏在树莓派上用的是 `-v2` overlay。`-v2` 驱动的内容：没查到。

### 2.3 主线怎么做

高通的 Dmitry Baryshkov 在 2026 年 4 月发了 19 补丁的系列「drm/panel: support Waveshare DSI TOUCH kits」（[封面](https://lkml.iu.edu/hypermail/linux/kernel/2604.0/00226.html)）。做法：

- 不写新的「waveshare 面板驱动」。按显示 IC 归到已有驱动：himax-hx83102、himax-hx8394、jadard-jd9365da-h3、ilitek-ili9881c，另加 focaltech-ota7290b。
- 新加 `drivers/gpio/gpio-waveshare-dsi.c`，管屏上那颗单片机。
- jadard 驱动改成按 `data-lanes` 数定两线还是四线（`drm_of_get_data_lanes_count_remote`）。

进主线的版本：**v7.2**。证据：`gpio: add GPIO controller found on Waveshare DSI TOUCH panels`，提交 `79f44c8acfe6`，2026‑05‑11（[GitHub commits](https://github.com/torvalds/linux/commits/master/drivers/gpio/gpio-waveshare-dsi.c)）。v7.1 的 `drivers/gpio/Makefile` 没有它，v7.2 有。jadard 驱动里的 `waveshare` 字样也是 v7.2 才有。

主线 master 的 jadard 驱动（[panel-jadard-jd9365da-h3.c](https://raw.githubusercontent.com/torvalds/linux/master/drivers/gpu/drm/panel/panel-jadard-jd9365da-h3.c)）里这块屏的描述：

- compatible `waveshare,8.0-dsi-touch-a`（绑定 [jadard,jd9365da-h3.yaml](https://raw.githubusercontent.com/torvalds/linux/master/Documentation/devicetree/bindings/display/panel/jadard,jd9365da-h3.yaml) 也列了，绑定允许 `rotation`、`backlight`、`reset-gpios`）。
- 模式：800×1280，h 40/20/20，v 30/12/4，60 Hz，107×172 mm。两线四线同一模式。
- `mode_flags = MIPI_DSI_MODE_VIDEO_HSE | MIPI_DSI_MODE_VIDEO | MIPI_DSI_MODE_LPM | MIPI_DSI_CLOCK_NON_CONTINUOUS`。
- 需要 `reset` GPIO、`vdd`、`vccio` 两个 regulator、`backlight` phandle。

`gpio-waveshare-dsi.c`（[master](https://raw.githubusercontent.com/torvalds/linux/master/drivers/gpio/gpio-waveshare-dsi.c)，绑定 [waveshare,dsi-touch-gpio.yaml](https://raw.githubusercontent.com/torvalds/linux/master/Documentation/devicetree/bindings/gpio/waveshare,dsi-touch-gpio.yaml)）：

- I2C 寄存器 0x94（TP）、0x95（LCD）、0x96（PWM）、0x97（SIZE）、0x98（ID）、0x99（VERSION）。
- 16 个只出不进的 GPIO：0 AVDD、1 面板复位、2 背光使能、4 IOVCC、8 VCC、9 触摸复位。
- 同时注册一个 backlight 设备，0–255。面板的 `backlight = <&wsgpio>` 靠 backlight 核心按父节点匹配（6.18 `drivers/video/backlight/backlight.c` 第 575 行）。
- Kconfig 符号 `CONFIG_GPIO_WAVESHARE_DSI_TOUCH`，依赖 `BACKLIGHT_CLASS_DEVICE`、`I2C`。
- 探测时先拉触摸复位。

Arduino 7.0.0 树里的这两个文件和主线 master 一致（我对了 gpio 驱动全文和 jadard 的 8 寸段）。

### 2.4 触摸

- `goodix,gt9271` 在 6.18 的 `drivers/input/touchscreen/goodix.c` 匹配表里（第 1554 行）。
- 没有 `interrupts` 时驱动走轮询，间隔 17 ms（`GOODIX_POLL_INTERVAL_MS`，第 51、1225–1232 行）。Arduino 的 overlay 就是没接中断。载板座上也没有中断脚。
- `reset-gpio`（单数）能用：gpiolib 同时认 `-gpios` 和 `-gpio` 后缀（6.18 `drivers/gpio/gpiolib.c` 第 107 行）。
- goodix 驱动调 `touchscreen_parse_properties`（第 1177 行），所以设备树里能写 `touchscreen-swapped-x-y`、`touchscreen-inverted-x` 这类属性翻坐标。
- evdev 节点名：没查到（上板看 `/proc/bus/input/devices`）。

## 3. QCM2290 的 MDSS 在 6.18 主线

本地 `image/out/linux`（v6.18）里查到：

- `arch/arm64/boot/dts/qcom/qcm2290.dtsi`：`mdss` (`qcom,qcm2290-mdss`，第 1791 行)、`mdp` (`qcom,qcm2290-dpu`)、`mdss_dsi0` (`qcom,qcm2290-dsi-ctrl`, `qcom,mdss-dsi-ctrl`，第 1891 行)、`mdss_dsi0_phy` (`qcom,dsi-phy-14nm-2290`，第 1966 行)。都 `status = "disabled"`。
- DPU 目录 `drivers/gpu/drm/msm/disp/dpu1/catalog/dpu_6_5_qcm2290.h`：一个 VIG、一个 DMA、一个 LM、一个 INTF（DSI）。
- `drivers/gpu/drm/msm/msm_mdss.c` 第 557 行认 `qcom,qcm2290-mdss`。
- `drivers/gpu/drm/msm/dsi/phy/dsi_phy.c` 第 540 行认 `qcom,dsi-phy-14nm-2290`。
- `drivers/gpu/drm/msm/msm_drv.c` 第 838、861 行：`dumb_create = msm_gem_dumb_create`。dumb buffer 有。
- `qualcomm-linux/kernel` 的 `qcom-6.18.y` 里 `qrb2210-arduino-imola.dts` 已经开了 `mdss`、`mdss_dsi0`（`vdda-supply = <&pm4125_l5>`）、`mdss_dsi0_phy`，并把 `mdss_dsi0_out` 接到 ANX7625 的 `port@0`（[dts](https://raw.githubusercontent.com/qualcomm-linux/kernel/qcom-6.18.y/arch/arm64/boot/dts/qcom/qrb2210-arduino-imola.dts)）。
- 同一棵树的 `qcom.config` 没有 `DRM_MSM` 相关行；`prune.config` 只关几个面板。`defconfig` 里 `DRM_MSM=m`、`QCM_DISPCC_2290=m`、`I2C_QCOM_CCI=m`、`TOUCHSCREEN_GOODIX=m`。擎不编模块，所以这些都要改成 `=y`。

DRM_MSM 的依赖（6.18 `drivers/gpu/drm/msm/Kconfig`）：`IOMMU_SUPPORT`、`COMMON_CLK`、`PM`；它自己 select `QCOM_SCM`、`REGULATOR`、`PM_OPP`、`PM_GENERIC_DOMAINS`、`NVMEM`。`ARM_SMMU_QCOM` 在 kernel.config 里已经开了。`DRM_MSM_DPU`、`DRM_MSM_DSI`、`DRM_MSM_DSI_14NM_PHY` 都 `default y`。

GPU：mainline imola dts 开了 `gpu`，要 `qcom/qcm2290/a702_zap.mbn` 固件。没固件时 `adreno_load_gpu` 只打一行 warn（`adreno_device.c` 第 240 行），显示不受影响。推断：擎不放固件也能出图。没验证。

fbdev：`DRM_FBDEV_EMULATION` 是 `default FB`。kernel.config 里 `# CONFIG_FB is not set`，所以不会有 fbcon 抢 CRTC。

## 4. 竖屏和旋转

- QCM2290 的 VIG 管线能力是 `VIG_QCM2290_MASK = VIG_BASE_MASK`（6.18 `dpu_hw_catalog.c` 第 43 行），**没有** `DPU_SSPP_INLINE_ROTATION`。
- 所以 plane 的 `rotation` 属性只有 `ROTATE_0 | ROTATE_180 | REFLECT_X | REFLECT_Y`（`dpu_plane.c` 第 1754–1760 行）。**硬件转不了 90 度**。
- 面板的 `rotation` 设备树属性只变成 connector 的只读 `panel orientation` 属性。内核里只有 fbdev 客户端看它（`drm_client_modeset.c` 第 959 行起；注释写「只支持 0 和 180」，90 度交给 fbcon 软转）。qscreen 用 dumb buffer + `SETCRTC`，内核不会替它转。
- 结论：模式是 800 宽 × 1280 高。擎**竖着用**就直接画。要**横着用**，qscreen 自己把 1280×800 的画面转置写进 800×1280 的 buffer，触摸坐标也自己换（或者在设备树里用 `touchscreen-swapped-x-y` 一类属性让 goodix 驱动换）。

## 5. 要改的配置和设备树

### 5.1 先定：留在 6.18，还是升到 7.2

| | 留 6.18（`qcom-6.18.y`） | 升 7.2（`qualcomm-linux/kernel` 有 `qcom-7.2` 分支） |
|---|---|---|
| gpio-waveshare-dsi | 没有，要自己搬 220 行 | 有 |
| jadard 认 `waveshare,8.0-dsi-touch-a` | 没有，要搬 8 寸那段（init 序列、模式、desc、匹配项）和按 `data-lanes` 定线数的改动 | 有 |
| imola 设备树 | 有（无载板 overlay） | 有（无载板 overlay） |
| 擎已验证的东西 | 在 6.18 上验过 | 要重新过一遍 QEMU 和 CI |

两条路都要自己写载板的设备树片段（主线和 qualcomm-linux 都没收 Arduino 的 overlay）。这是个要 dragon 定的事。下面的片段按**7.2 的驱动**写；留 6.18 就先搬驱动再用同样的片段。

### 5.2 kernel.config 要加的

```
# ---- 板子自己的屏：MDSS/DPU/DSI 出到 Media Carrier 的 DISPLAY 座 ----
CONFIG_DRM_MSM=y
CONFIG_DRM_MSM_DPU=y
CONFIG_DRM_MSM_DSI=y
CONFIG_DRM_MSM_DSI_14NM_PHY=y
CONFIG_QCM_DISPCC_2290=y
# 面板：微雪 8-DSI-TOUCH-A 的显示 IC 是 JD9365（主线 v7.2 起认 waveshare,8.0-dsi-touch-a）
CONFIG_DRM_PANEL_JADARD_JD9365DA_H3=y
CONFIG_BACKLIGHT_CLASS_DEVICE=y
# 屏上的单片机：电源、复位、背光（主线 v7.2 起）
CONFIG_GPIO_WAVESHARE_DSI_TOUCH=y
# 屏的 I2C 走相机子系统的 CCI，不走 GENI
CONFIG_I2C_QCOM_CCI=y
# 触摸 GT9271
CONFIG_TOUCHSCREEN_GOODIX=y
CONFIG_REGULATOR_FIXED_VOLTAGE=y
```

可以不开的（省体积，推断）：`DRM_MSM_DP`、`DRM_MSM_MDP4`、`DRM_MSM_MDP5`、`DRM_MSM_DSI_28NM_PHY`、`DRM_MSM_DSI_10NM_PHY`、`DRM_MSM_DSI_7NM_PHY`。它们 `default y`，要显式 `# ... is not set`。没验证关掉之后 Kconfig 依赖是不是还干净；`get-kernel.sh` 会报「没开上」。

载板上的 PCA9555（0x26）只管相机电源和 LED。擎不用相机，可以不开 `GPIO_PCA953X`（defconfig 里已经是 y）。

### 5.3 设备树片段

照 Arduino 的 overlay 改写成一份完整 dts，包含主线的 imola dts，和现在 `qrb2210-arduino-imola-host.dts` 一个路数。`get-kernel.sh` 里那条 cpp + dtc 的命令能编它。

```dts
// 擎的板级设备树：UNO Q + Media Carrier + 微雪 8-DSI-TOUCH-A。
// 来源：arduino/linux-qcom qcom-v7.0.0-unoq 的
// qrb2210-arduino-imola-carrier-media-panel-8in_touch_a-dsi.dtso，改成非 overlay 写法。
#include "qcom/qrb2210-arduino-imola.dts"

/ {
	panel_avdd: regulator-panel-avdd {
		compatible = "regulator-fixed";
		regulator-name = "panel-avdd";
		gpios = <&wsgpio 0 GPIO_ACTIVE_HIGH>;
		enable-active-high;
	};

	panel_iovcc: regulator-panel-iovcc {
		compatible = "regulator-fixed";
		regulator-name = "panel-iovcc";
		gpios = <&wsgpio 4 GPIO_ACTIVE_HIGH>;
		enable-active-high;
	};

	panel_vcc: regulator-panel-vcc {
		compatible = "regulator-fixed";
		regulator-name = "panel-vcc";
		gpios = <&wsgpio 8 GPIO_ACTIVE_HIGH>;
		enable-active-high;
		regulator-always-on;
	};
};

/* 屏的 I2C 在 CCI 的第 0 路（载板 DISPLAY 座 20/21 脚，SoC GPIO 22/23）。 */
&cci {
	status = "okay";
};

&cci_i2c0 {
	clock-frequency = <100000>;
	#address-cells = <1>;
	#size-cells = <0>;

	wsgpio: gpio@45 {
		compatible = "waveshare,dsi-touch-gpio";
		reg = <0x45>;
		gpio-controller;
		#gpio-cells = <2>;
	};

	touch: touchscreen@5d {
		compatible = "goodix,gt9271";
		reg = <0x5d>;
		reset-gpios = <&wsgpio 9 GPIO_ACTIVE_HIGH>;
		/* 载板座上没有中断脚：驱动 17 ms 轮询。 */
	};
};

/* DSI 只有一路。拿来接屏，就从 ANX7625（USB-C DP）上摘下来。推断，没验证。 */
&anx7625 {
	/delete-node/ ports;
};

&mdss_dsi0 {
	#address-cells = <1>;
	#size-cells = <0>;

	panel@0 {
		compatible = "waveshare,8.0-dsi-touch-a", "jadard,jd9365da-h3";
		reg = <0>;
		reset-gpios = <&wsgpio 1 GPIO_ACTIVE_LOW>;
		vccio-supply = <&panel_iovcc>;
		vdd-supply = <&panel_avdd>;
		backlight = <&wsgpio>;

		port {
			panel_in: endpoint {
				remote-endpoint = <&mdss_dsi0_out>;
			};
		};
	};
};

&mdss_dsi0_out {
	remote-endpoint = <&panel_in>;
	data-lanes = <0 1 2 3>;
};
```

要注意的：

- `&cci { status = "okay" }` 是我加的。Arduino 的屏 overlay 本身不开 cci，开它的是总随屏一起装的 `carrier-media.dtbo`。cci 节点在 `qcm2290.dtsi` 里默认 disabled，还带 `GCC_CAMSS_TOP_GDSC` 电源域和相机的时钟。
- `/delete-node/ ports` 删的是主线 imola dts 里 ANX7625 的 `ports`（里面只有 DSI 输入 `port@0`）。USB‑C 连接器的 `ports` 在 `connector` 子节点下，不受影响。Arduino 的底座 dts 就是没有这个 `port@0` 的，所以 ANX7625 驱动没有 DSI 输入也能探测、能管 Type‑C 角色——这是在 Arduino 7.0.0 内核上成立的，6.18 上没验证。
- `mdss_dsi0` 的 `vdda-supply`、`mdss`/`mdss_dsi0`/`mdss_dsi0_phy` 的 `status = "okay"` 主线 imola dts 已经有，不用重复。
- 屏的 5 V 供电不在设备树里，是接线的事（见 1.1）。
- `reset-gpios` 我用了复数。Arduino 写的单数也能用。

### 5.4 qscreen 要动的

- 不用动 DRM 路径：`GETCONNECTOR` 会看到一个 DSI connector，首选模式 800×1280。
- 竖用：不动。横用：加一层转置。
- 触摸设备会是 goodix 的 evdev 节点，坐标 0..799 × 0..1279。横用时坐标跟着转。

## 6. 还没查到的

- 屏的 5 V 在 UNO Q 上从哪里接。
- 树莓派 `-v2` 驱动的寄存器表（不影响擎，擎走主线驱动）。
- Arduino 的内核配置文件：仓库里 `arch/arm64/configs/` 只有 `defconfig`，Arduino 自己的 .config 没找到。
- 6.18 上 ANX7625 没有 DSI 输入时的行为。
- evdev 设备名、触摸坐标方向是否和屏一致。

## 来源

- Arduino 载板引脚图：<https://docs.arduino.cc/resources/pinouts/ASX00083-full-pinout.pdf>
- Arduino 载板用户手册：<https://docs.arduino.cc/tutorials/uno-media-carrier/user-manual/>（源码 [arduino/docs-content](https://github.com/arduino/docs-content/tree/main/content/hardware/uno/carriers/uno-media-carrier/tutorials)）
- Arduino 内核：<https://github.com/arduino/linux-qcom/tree/qcom-v7.0.0-unoq/arch/arm64/boot/dts/qcom>
- Arduino 配置工具：<https://github.com/arduino/arduino-linux-config/blob/main/internal/registry/registry.go>
- 微雪 wiki：<https://www.waveshare.com/wiki/8-DSI-TOUCH-A>
- 主线系列封面：<https://lkml.iu.edu/hypermail/linux/kernel/2604.0/00226.html>
- 主线 gpio 驱动提交记录：<https://github.com/torvalds/linux/commits/master/drivers/gpio/gpio-waveshare-dsi.c>
- 主线 jadard 驱动：<https://github.com/torvalds/linux/blob/master/drivers/gpu/drm/panel/panel-jadard-jd9365da-h3.c>
- 主线绑定：<https://github.com/torvalds/linux/blob/master/Documentation/devicetree/bindings/gpio/waveshare,dsi-touch-gpio.yaml>、<https://github.com/torvalds/linux/blob/master/Documentation/devicetree/bindings/display/panel/jadard,jd9365da-h3.yaml>
- 树莓派老驱动：<https://github.com/raspberrypi/linux/blob/rpi-6.12.y/drivers/gpu/drm/panel/panel-waveshare-dsi.c>
- qualcomm-linux 6.18 的 imola dts：<https://github.com/qualcomm-linux/kernel/blob/qcom-6.18.y/arch/arm64/boot/dts/qcom/qrb2210-arduino-imola.dts>
- 本地 v6.18 源码（`image/out/linux`）：`qcm2290.dtsi`、`dpu_6_5_qcm2290.h`、`dpu_hw_catalog.c`、`dpu_plane.c`、`drm_client_modeset.c`、`msm/Kconfig`、`goodix.c`、`gpiolib.c`、`backlight.c`
