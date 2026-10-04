# 擎 Qing

给嵌入式和可穿戴设备用的 agent OS。Linux 内核之上只有我们自己的用户态：没有发行版，没有桌面，没有 shell。人和 agent 是这台设备的两个使用者；推理在远端，权限、确认、记录在本机。

系统叫擎（Qing）；代码里一律小写 `qing`。

## 现在是什么样（M1）

一个能开机的镜像：自己配的内核（2.6 MB）+ `qing-init`（PID 1）+ `qing`（运行时）+ 四个能力进程（initramfs 3.5 MB）。QEMU 里不开 KVM 也是 1.2 秒亮灯，串口就是界面。

```sh
image/build.sh     # 静态编译、打 initramfs、编内核
image/run.sh       # 在 QEMU 里开机，串口接到你的终端
image/smoke.sh     # 开机验收：四件事走一遍，检查输出
```

内核是 Linux 6.18 源码按 `image/kernel.config` 编的：`allnoconfig` 之上只开串口、initramfs、cgroup、命名空间、virtio 这几十样，没有模块，没有图形。第一次要从 GitHub 浅克隆源码（约 300 MB）、编三四分钟，之后增量。

开机后整台机器上就这几个进程（`/ps`）：

```
  pid    uid       rss  cgroup         net  cmd
    1      0     1056K  -              有网   /init
   79      0     3928K  -              有网   /bin/qing --config /etc/qing.toml
   82   1001     1504K  /qing/light    无网   /bin/qing-cap light
   88   1002     1568K  /qing/timer    无网   /bin/qing-cap timer
   92   1003     1548K  /qing/flight   有网   /bin/qing-cap flight
   97   1004     1584K  /qing/order    有网   /bin/qing-cap order
```

每个能力一个进程，由运行时起：独立 Linux 用户、cgroup 限内存、不声明要网络的进程根本看不到网卡。核心和能力之间走 MCP。`/quit` 就是关机——运行时退出，init 断电。

网络也是自己的：`qing-net` 用几个 ioctl 配网卡，DHCP 客户端和 DNS 解析各一百来行，纯 Rust，镜像里没有 /etc/resolv.conf 也没有 C 的网络库；根证书编在程序里，没有 /etc/ssl。开机联网一秒内：

```
联网：eth0 10.0.2.15/24 网关 10.0.2.2 DNS 10.0.2.3
```

`/net` 看网络，`/resolve <名字>`、`/fetch <网址>` 走设备自己的网络栈。

要装的东西：`qemu-system-x86`、`cpio`，编内核要 `flex bison bc libelf-dev libssl-dev`。赶时间可以 `QING_KERNEL=ubuntu image/build.sh` 借 Ubuntu 的通用内核（15 MB，几十秒），或者 `QING_KERNEL=<bzImage>` 指一个现成的。

## 在开发机上跑（不开虚拟机）

同一个运行时程序，直接在终端里跑，能力放在同一个进程里：

```sh
cargo run --bin qing -- --script demo.txt --db :memory:   # 按脚本演示
cargo run --bin qing                                        # 自己对它说话
cargo test                                                  # 单元测试 + 四件事 + 跨进程 MCP
```

打字就是对它说话；`/a` `/b` `/c` 是三个实体键；`/ledger` 看账本；`/ps` 看进程；`/quit` 退出。

四件事：

```
你> 把灯调到 30%
  ▸ 账本 #1  灯 → 30%
  ✦✦✦✦✦✦✦✦  闪                      ← 本地可逆：直接做，不说话

你> 明天去北京的航班
  ◆ 要用「联网查航班」，允许吗？按 A 这一次，B 以后都行，C 不行。
你> /b
  ◆ 明天去北京最早一班 CA1302，08:05 起飞，一共 3 班。   ← 远端可逆：做了说一句

你> 点一份咖啡外卖
  ◆ 点一份咖啡并付款，确认吗？按确认键。
你> 好
  ◆ 这个得按键才算。                  ← 不可逆：嘴上说好不算
你> /a
  ◆ 下单了，咖啡，大约 35 分钟到。

你> 撤销
  ◆ 「点了咖啡，35 分钟到」撤不了，已经发出去了。
你> 你刚才做了什么
  ◆ 刚才：灯 → 30%；查了明天去北京的航班，3 班；点了咖啡，35 分钟到（你按键确认的）。
```

模型默认是假的（几条规则，不联网）。换真模型：`export QING_MODEL_KEY=...`，`qing.toml` 里 `backend = "anthropic"`（Claude）或 `"openai"`（OpenAI、DeepSeek、Qwen、本地 Ollama 都走这一个接口）。做镜像时 `QING_MODEL_KEY=... image/build.sh`，key 进 `/etc/qing/model.key`，设备开机就用真模型。

## 怎么分的

```
crates/
  qing-init/     PID 1：挂文件系统、起运行时、崩了拉起来、关机（~150 行）
  qing-core/     系统本体：总线、大脑、守门人、账本、记忆、表情、模型接口
  qing-net/      底座里的网络：网卡配置、DHCP、DNS，纯 Rust
  qing-mcp/      核心和能力进程之间的线：MCP、独立用户、cgroup、网络命名空间
  qing-caps/     四个样板能力；qing-cap 把其中一个挂成进程
  qing-device/   设备进程 qing：灯环和按键的终端界面（开发机上就是模拟器）
image/           build.sh / run.sh / smoke.sh、设备配置
docs/ARCHITECTURE.md   设计说明
```

## 下一步

- **M2** 真语音：sherpa-onnx 做唤醒词、识别、合成，先在开发机的麦克风和音箱上跑。
- **M3** 上板：Arduino UNO Q，同一份思路配 ARM64 内核加高通板级选项，MCU 固件，Modulino 灯环和按键。
