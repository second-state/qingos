# 真机上验蓝牙底座、量两台掌机之间的速度

照 ADR 0092「先后」的第 1、2 步。2026-12-28 写的，还没有人照着跑过。
不发公开通道，掌机从局域网里的 Mac 上拿升级包。

用两台 Mac，它们不用在同一个网络：

| 哪台 | 做什么 | 为什么 |
|---|---|---|
| Mac Studio | 第 1 节：出镜像、签名 | 签名的私钥、出镜像的工具在那里 |
| MacBook Pro | 第 2 节起的全部 | 它和掌机连同一个 Wi‑Fi。不要私钥，不要 Docker |

**先看这三条：**

- 正在反复测休眠的那台掌机，先别拿来做这个。两件事不能同时用一台。
- 第 1 到 4 节要一台掌机，第 5、6 节要两台。两台都装同一份测试镜像。
- 掌机要在开发者模式。没开的话，在控制台「升级」那一栏输开发者口令。

## 1. 出测试镜像（Mac Studio）

内核配置变了，内核会重编，约二十分钟。以前一次出镜像的目录约 44 GB，先看硬盘够不够。

```sh
df -h ~
mkdir ~/vibeplay-bt-test
cd ~/vibeplay-bt-test
git clone -b claude/bt-nearby-adr https://github.com/second-state/qingos
git clone -b claude/project-thread-dam0r9 https://github.com/second-state/vibeplay
```

预装的四个游戏不在仓库里。从平时出镜像的目录拷（不在这个位置就换成你的）：

```sh
cp -R ~/workspace/vibeplay/packages vibeplay/
```

版本写成 `1.0.35-bt1`。它比 1.0.35 旧，所以量完能从 beta 装回 1.0.35：

```sh
sed -i '' 's/^version = "1.0.35"/version = "1.0.35-bt1"/' vibeplay/product/qing.toml
grep '^version' vibeplay/product/qing.toml
```

第二行要印出 `version = "1.0.35-bt1"`。然后出镜像：

```sh
BOARD=rg34xxsp vibeplay/product/build.sh
```

看蓝牙进程在不在镜像里：

```sh
ls -l vibeplay/out/image-rg34xxsp/rootfs/bin/qbt
```

出升级包，签名：

```sh
QING_OTA_SRC=$PWD/vibeplay/out/image-rg34xxsp QING_OTA_KEY=~/.config/qing/vibeplay-update.key qingos/scripts/ota-pack.sh $PWD/ota
```

要印出「包的版本：1.0.35-bt1」和「签好了」。打成一个文件：

```sh
tar -cf bt-ota.tar ota
ls -lh bt-ota.tar
```

把 `bt-ota.tar` 传到 MacBook Pro 的「下载」里。用 iCloud 云盘或 `scp`。两台不在一起，隔空投送用不了。不要传到公开的地方。
包是签过名的，路上被改了掌机不装。

## 2. 装到掌机上（从这里起都在 MacBook Pro 上）

拿看日志的脚本，解开升级包：

```sh
mkdir ~/vibeplay-bt-test
cd ~/vibeplay-bt-test
git clone --depth 1 -b claude/bt-nearby-adr https://github.com/second-state/qingos
tar -xf ~/Downloads/bt-ota.tar
```

看包传全了没有，每一行都要是 `OK`：

```sh
(cd ota && shasum -a 256 -c SHA256SUMS)
```

掌机和 MacBook Pro 连同一个 Wi‑Fi。掌机上：设置 → 系统 → 打开控制台，记下地址和六位口令。
两台都叫 `qing.local`，会撞名，所以下面都用 IP 地址。换成你的：

```sh
export A=192.168.1.11 CA=123456
export B=192.168.1.12 CB=654321
export MAC=$(ipconfig getifaddr en0)
echo $MAC
```

最后一行要印出 MacBook Pro 的地址。空的话它走的是别的网口，把 `en0` 换成 `en1` 再试。

另开一个终端窗口，把包递出去，一直开着。macOS 问让不让 Python 接收连接时，点允许：

```sh
python3 -m http.server 8000 -d ~/vibeplay-bt-test/ota
```

装 A：

```sh
curl -H "X-Qing-Code: $CA" -d "{\"url\":\"http://$MAC:8000\"}" http://$A/api/ota
```

等它回 `"ok":true`，再重启。不是 `true` 就不要重启：

```sh
curl -X POST -H "X-Qing-Code: $CA" http://$A/api/reboot
```

重启以后口令可能换了，控制台可能又关着。在掌机上重新看，再设一次 `CA`。
B 也照这样装：命令里的 `CA`、`$A` 换成 `CB`、`$B`。

## 3. 蓝牙芯片在不在（一台）

```sh
QING_HOST=$A QING_CODE=$CA qingos/scripts/board-log.sh all blue
```

| 看到 | 说明 |
|---|---|
| 有 `hci0`、`RTL: fw version` | 对 |
| 有 `firmware load failed` | 固件没进内核 |
| 没有 `hci0` | 芯片没起来。停下，把整份日志发回来 |

整份日志：

```sh
QING_HOST=$A QING_CODE=$CA qingos/scripts/board-log.sh all > a.log
```

## 4. 底座（一台）

1. 掌机上：设置 → 系统 → 打开蓝牙。回家，进集市的「网站」一栏。
2. 看日志：

   ```sh
   QING_HOST=$A QING_CODE=$CA qingos/scripts/board-log.sh all '\[bt\]' | tail -20
   ```

   要有这三行：

   - `[bt] controller hci0: address …`。**记下地址。** 全是 0，或者两台一样，就不对。
   - `[bt] the bluetooth process is listening`
   - `[bt] the Web tab is open: advertising`
3. Mac 的 Chrome 打开 `chrome://bluetooth-internals`，点 Devices，再点 Start Scan。要看得到 `VibePlay`。
4. 掌机退出「网站」再进一次，Chrome 再扫。`VibePlay` 的地址要和刚才不一样。
   macOS 上 Chrome 显示的可能是系统编的号，不是真地址。拿不准就用安卓手机上的 nRF Connect 看。
5. 安卓手机上用 nRF Connect 连它。要看得到服务 `89058a6a-…` 和两个特征。
6. 掌机离开「网站」。日志要有 `[bt] the Web tab is closed`，手机扫不到 `VibePlay`。

## 5. 量速度（两台）

两台都**离开集市**，停在家上。隔一米左右，别合盖。中间别去碰。

先看两台的蓝牙地址不一样（第 4 节那一行，B 也做一遍）。然后让 A 给：

```sh
curl -H "X-Qing-Code: $CA" -d '{"role":"give"}' http://$A/api/debug/bt-speed
```

看 A 好了没有：

```sh
QING_HOST=$A QING_CODE=$CA qingos/scripts/board-log.sh all bt-speed
```

有 `ready to give for 600 s` 就让 B 拿：

```sh
curl -H "X-Qing-Code: $CB" -d '{"role":"take"}' http://$B/api/debug/bt-speed
```

等一两分钟，看结果。没有 `[bt-speed] end` 就再等：

```sh
QING_HOST=$B QING_CODE=$CB qingos/scripts/board-log.sh all bt-speed
```

它传四次，每次 220 KB。前两次用内核默认的连接间隔（30 到 50 毫秒），后两次用短的（7.5 到 15 毫秒）。最后一行是：

```
[bt-speed] RESULT: 220 KB took … s at best, … s at worst, … of 4 failed
```

| 结果 | 怎么办 |
|---|---|
| 两种间隔都不超过 30 秒 | 过了，照 ADR 0092 写功能 |
| 只有短的间隔不超过 30 秒 | 也算过，功能里用短的间隔 |
| 都超过 30 秒 | 停下来，回来重新定 |
| `did not find the other device` | 看 A 的日志是不是 `end` 了。A 只开 10 分钟，过了要重新给 |
| `bluetooth is in use` | 掌机还开着「网站」一栏，或者上次没关干净。离开集市，不行就重启掌机 |
| 有几次 `FAIL` | 把两台的日志都发回来，先不算过 |

再反过来量一次：B 给，A 拿。A 要等到 `end`，或者重启 A，才能换过来。

掌机这时还连着 Wi‑Fi，Wi‑Fi 和蓝牙共用天线。所以这里量到的可能比没有 Wi‑Fi 时慢。

把两台的日志存下来，发回来：

```sh
QING_HOST=$A QING_CODE=$CA qingos/scripts/board-log.sh all bt > a-bt.log
QING_HOST=$B QING_CODE=$CB qingos/scripts/board-log.sh all bt > b-bt.log
```

## 6. Wi‑Fi 上的「附近」（两台）

没找到它上过板的记录，这次一起验。两台连同一个 Wi‑Fi。

1. A 上从集市装一个 B 没有的游戏。
2. 两台都进集市的「附近」一栏。一分钟内要互相看得到。
3. B 上选 A，装那个游戏，打开玩一下。
4. 看 B 的日志：

   ```sh
   QING_HOST=$B QING_CODE=$CB qingos/scripts/board-log.sh all nearby
   ```

5. 两台都离开「附近」。日志要有 `[nearby] off`。

## 7. 装回去

掌机的通道是 beta 时，在设置 → 系统里会看到 1.0.35，装上就回去了。
通道是 stable 时先换：

```sh
curl -H "X-Qing-Code: $CA" -d '{"channel":"beta"}' http://$A/api/update/channel
```

都量完，两台 Mac 上的 `~/vibeplay-bt-test` 可以删。
