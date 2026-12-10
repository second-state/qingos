# 探本网段的 app 也能看附近的 Wi‑Fi、测本机网速：开关还是 lan_probe，运行时替它扫描和数字节

状态：2026-12-10 定，同一天做了（「做的时候定的」在最后）。dragon 要在 wardmend-box 上加第二个 app：Wi‑Fi 体检。

## 背景

- wardmend-box 跑在 Long Mini 上（ADR 0064 的背景）。第二个 app 回答三个问题：
  1. 每台热点用哪个信道、多宽。
  2. 它和谁抢空口。
  3. 在这个位置实际多快。
- 做法照 VibeScope 5G（dragon 的另一个项目，ESP32-C5 做的检测仪）：扫信标，解信息元素，量信道的忙闲，对一台插网线的电脑测速。
  测速服务是它的 `wifi_test_server.py`：TCP 收 `DOWN n` 连发 n 秒；收 `UP n` 收 n 秒，回 `RESULT 字节数 毫秒`；UDP 原样回显。
- ADR 0064 的五个函数做不到：
  - app 看不到附近的 Wi‑Fi，也看不到设备自己连着哪台热点。
  - `tcp_exchange` 一次最多收 64 KB，测不了速。wasm 里一个一个数字节也太慢。
- 运行时已经会扫 Wi‑Fi：`qnet::wifi` 给屏上选网用，走 nl80211，不带 wpa_supplicant。

## 决定

1. **不加清单的键**。四个新函数和 ADR 0064 的函数一样管：清单写了 `lan_probe`，人没在设置里关掉。
   - 都是只读地看设备周围的网。同一类 app 要它们。
   - 两个开关人分不清。设置页那一行改成「探本网段的设备和端口，看附近的 Wi‑Fi」。
2. **运行时加四个宿主函数**。app 还是不碰 nl80211，也不碰 socket：
   - `wifi_scan({bands, tag})`，异步：扫一遍，事件是 `{kind: "probe", op: "wifi_scan", tag, bss: [...]}`。
     每个是 `{bssid, ssid, freq, signal_dbm, age_ms, ies_b64}`。`bands` 是 `"2.4"`、`"5"`、`"6"`，空的是都要，按频率筛。
     `ies_b64` 是信息元素原样：先取探测响应的，没有再取信标的。运行时不解，解是 app 的事。
   - `wifi_link()`，同步：`{ssid, bssid, freq, signal_dbm, tx_mbps, rx_mbps, connected_secs, known}`。
     没连着时前七项是 null。`known` 是系统存过的 Wi‑Fi 的名字，照样有，不带口令。没有无线网卡回 0。
   - `wifi_survey()`，同步：每个信道一项 `{freq, active_ms, busy_ms, noise_dbm, in_use}`。驱动不给是空的。
   - `lan_speed({to, mode, secs, tag})`，异步：照上面测速服务的协议收发。运行时数字节、记时间，app 只拿到数。
     `down`、`up` 的事件是 `{bytes, ms}`。`echo` 发 40 个 UDP 包，隔 20 毫秒，事件是 `{rtt_ms: [...]}`，没回的是 null。
3. **扫描的限制**：
   - 同一时刻只扫一次。最多等 15 秒。
   - 上一次扫完不到 10 秒，不重新扫，直接给内核留着的结果。`age_ms` 说结果多旧。
     为什么：扫描时网卡要离开自己的信道，扫得太勤，设备自己的网会卡。
   - 扫描不断开现在的连接。不改网卡的任何设置。
4. **测速的限制**：
   - 对端照 ADR 0064 第 3 条查：本网段的私有地址。另外端口要 1024 以上，组播地址不行。
   - `secs` 是 1 到 10。同一时刻只测一次：第二个拿到错，不排队。两次一起测，量出来的都不对。
   - 下行从收到第一个字节记到最后一个字节。上行用测速服务回的数：它那边收到的才算。
5. **日志**：每次调用写一行，比如 `[probe] wardmend wifi_scan 5`、`[probe] wardmend wifi_scan 扫到 23 个`、
   `[probe] wardmend lan_speed down 192.168.1.20:5300 5 秒`。不写网络的名字和 BSSID。
6. **不过守门人**：和 ADR 0064 第 7 条一样。
7. **开发机上**：没有无线网卡。`wifi_link` 是 None，`wifi_survey` 是空的，扫描的事件是错。
   测速和 ADR 0064 第 8 条一样，默认只许 127.0.0.1。

## 不做

- 不做 `wifi_pin`（让设备改连同一个名字下的另一台热点）。它改设备自己的连接，连不回来时设备就断网。没有真硬件验不了。
- 不给 app 解信息元素。各种 app 要的不一样，标准也在变（6 GHz、Wi‑Fi 7）。
- 不做混杂模式、不抓别人的帧。扫描结果里的信息元素已经够了。
- 不设国家码。5 GHz 能不能主动扫，要先在真机上看（`kernel.config` 里没有 regdb）。

## 以后

- `wifi_pin`：等有真机能验，再写一份 ADR。要先定好连不上时怎么退回。
- 设备设国家码（`[net] country`），编进 regdb。
- `wifi_link` 带信道宽度和 PHY（HT、VHT、HE）：要读 GET_INTERFACE 的信道定义和 station 的速率信息。

## 后果

- 要改的地方：qnet（解 nl80211 的回复、扫描、测速），qmcp 的宿主函数，设置页的一行，qingos-sdk 的 qapp。
- `boundary-lint` 照样干净：运行时只认「热点」「信道」「测速服务」，不认 app 的词。
- 单元测试：手拼的 netlink 属性解得出扫描（信息元素原样）、station、survey；测速对本机的假服务测得到；
  对端不在本网段、端口小于 1024、组播、`secs` 不对，都拿到错。
- QEMU 里验：模拟网卡两块，hostapd 当热点，测试 app 扫得到它、`wifi_link` 说得出它的名字。测速对 Mac 上的测速服务测。
- 镜像的发布不跟着走，等 QEMU 里验过（铁规矩）。

## 做的时候定的（2026-12-10）

- nl80211 的编号对过主线 7.3 的 `include/uapi/linux/nl80211.h`。解回复的代码在 `qnet::nl80211`，所有平台都编，开发机上能测。
- `wifi_link` 先从扫描结果里找标着「连着」的热点，再找它的 station。热点模式（配网）下 station 是连上来的手机，这样不会认错。
  驱动不给 station 的，只有热点那一半：信号用扫描结果里的，速率和时间是 null。
- 驱动没给信号（只给 0 到 100 的质量）时，`signal_dbm` 是 null。
- `rtt_ms` 是毫秒，保留一位小数。包里带「qing」、序号和这一次的记号，上一次迟到的包不算。
- 测试 app 还是 `crates/probe-test`：加了 `probe.wifi` 和 `probe.speed`。QEMU 里验 Wi‑Fi 用 `image/wifi-scan-test.sh`，测速加在 `image/probe-test.sh`。
- QEMU 里验过（12-10）：`image/wifi-scan-test.sh` 12 项、`image/probe-test.sh` 18 项都过。测速对过真的 `wifi_test_server.py`。
- 模拟网卡（mac80211_hwsim）的 survey 只给一个信道，`active_ms` 和 `busy_ms` 是 0。真网卡上要再看。
