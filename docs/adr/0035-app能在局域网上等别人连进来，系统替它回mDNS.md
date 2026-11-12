# app 能在局域网上等别人连进来，系统替它回 mDNS

状态：2026-11-12 定，同一天做了（「做的时候定的」在最后）。dragon 11-11 定了游戏机上跑 VibeBuddy，掌机要像盒子一样被电脑找到、连进来。

## 背景

- VibeBuddy 的盒子在局域网上是服务端：开 7340 端口，回 mDNS，电脑找到它、连过去（second-state/vibebuddy 的 docs/protocol.md）。
- 掌机照盒子做：开 7342 端口，回 `_vibebuddy-vibegame._tcp`。协议在 second-state/vibebuddy 的 docs/vibegame.md 和 ADR-0025。
  掌机 app 的代码放在 VibeBuddy 的仓库（`vibegame-app/`），QingOS 按钉住的提交编进镜像。
- QingOS 的 app 现在只能向外连（`http`、`call_listen`），不能等别人连进来。
- 系统的 mDNS（`qnet::mdns`）只回自己的名字（A 记录），不做服务发现。
- wasm 里没有随机数。掌机 app 要生成钥匙和配对码。

## 决定

1. 清单加两个字段：
   - `listen = 7342`：等连的端口，一个 app 一个，1024 以上。两个 app 要同一个端口，后装的装不上。
   - `mdns = "_vibebuddy-vibegame._tcp"`：系统替它回这个服务，端口就是 `listen`。没写 `listen` 就不许写 `mdns`。
2. 运行时开端口、收连接，按行交给 app。app 不碰 socket：
   - 事件：`{kind: "conn", id, what: "open", peer: "192.168.1.20:51234"}`、`{kind: "conn", id, what: "line", text}`、`{kind: "conn", id, what: "close"}`。
   - 宿主函数：`conn_send(id, 一行)` 发一行，系统补上换行；`conn_close(id)` 关掉。
   - 一行最长 8192 字节，再长的整行丢掉，连接不断。同时最多 4 个连接，多的直接关。
3. 宿主函数 `mdns_set({instance, txt})`：app 定实例名和 TXT（掌机要把自己的钥匙放进 TXT，钥匙是运行起来才有的）。
   系统回 PTR、SRV、TXT、A 四种记录。地址跟着现在的 Wi‑Fi 走，和回自己名字的那份一样。
4. 宿主函数 `random(长度)`：给一段随机字节，从系统的随机源来。不用写清单。
5. 只在局域网上等：只收私有地址（10/8、172.16/12、192.168/16、169.254/16）来的连接，别的直接关。
   系统不看内容，不配对。谁能连进来、连进来能做什么，app 自己管（VibeBuddy 用 Noise 握手，没配对的钥匙过不去）。
6. app 停下时，系统关掉端口和所有连接，撤掉 mDNS（发一遍 TTL 为 0 的记录）。游戏机合盖时 app 停下（ADR 0030 第 22 条），所以合盖时掌机找不到，这是对的。
7. 日志：开端口、撤端口、每个连接开和关，各记一行（`[listen] vibebuddy 7342 来了 192.168.1.20`）。收发的内容不记。
8. 设置的 app 页上，写了 `listen` 的 app 标一行「在局域网上等别人连进来」，和要网络、要麦克风那些写在一起。
9. 开发机上：qfull（qingos-sdk）照样实现这几样，qgame 能跑这种 app。端口在本机真开；mDNS 只记日志，不发。
   `QING_LISTEN_PORT` 换端口，几个仿真互不串。

## 不做

- 不让 app 自己开 socket、自己收 UDP：一个 app 卡住或写错，不该把设备的网络弄坏。
- 不做 TLS：要加密的 app 自己在行里做（VibeBuddy 用 Noise）。
- 不过守门人的确认：等连本身不做以人的名义的事。app 收到一行以后要做的事，照它原来的权限管。

## 做的时候定的（2026-11-12）

- 本机（127/8）来的连接也收。本机的程序本来就能从局域网的地址连进来，拦本机没有用；测试要它。
- 开端口、收连接、按行切在公开的 qfull（`qfull::listen`）。设备上的运行时和开发机上的 Player 用同一份，规矩只写一遍。
- 「app 停下」照 ADR 0030 第 22 条：整屏 app 不在前台、叠上菜单层、合盖都算。所以按菜单键调音量，连接也会断，对方要自己重连。
- app 的实例重建（panic、死循环）时，系统断掉它所有连接，端口照开：它记着的握手状态都没了。
- 写了 `listen` 的 app 不算「不要权限的整屏 app」：不能从卡上装、不能从开发机推（ADR 0034），在控制台「装 app」里装。
- 发一行最多等 5 秒，对方不收就断掉那条。
- 钉住的提交写在机型 game 的配置里（`[[image.git]]`）。`image/build.sh` 取整个仓库，用它自己的 Cargo.lock 编：app 会用到 `vibegame-app/` 外面的文件。

## 后果

- qcore 的清单、qmcp 的 wasm 宿主函数、qnet 的 mDNS、qingos-sdk 的 qapp 和 qfull、设置页都要改。
- VibeBuddy 的掌机 app 用 `qapp` 的 `listen`、`mdns_set`、`random` 写，照这里的事件格式收。
- 以后别的 app 要被局域网里的设备找到（比如手机直连），照这一份做。

2026-11-12：产品改名 VibePlay。VibeBuddy 的掌机 app 改到 `vibeplay-app/`，mDNS 服务改成 `_vibebuddy-vibeplay._tcp`。这里的正文是当时的记录，不改。
