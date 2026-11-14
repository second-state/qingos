# app

这里是 QingOS 自己带的 app。运行时不认这里的任何一个（docs/ARCHITECTURE.md「操作系统和 App 的边界」）。
怎么写 app 看 docs/APP.md。

- `apps/<名字>/`：真 app。
- 游戏机的游戏不在这里：在公开的 vibeplay-sdk 仓库的 `examples/`（ADR 0034）。镜像带的是它们打好的 `.vp` 包。
- 小黄鸭的 app 也不在这里：在私有的 second-state/vibeduck 仓库的 `app/`（ADR 0046）。镜像按机型配置的 `[[image.git]]` 钉的提交编进去。
- `apps/samples/<名字>/`：样板。七个样板各有一个清单，代码都在 `samples/qcaps` 一个模块里。
- 镜像里不分这两种，都放在 `/apps/<名字>/`。

哪个机型预装哪个 app，写在机型或产品配置的 `[image] apps` 里（docs/adr/0020）。没写就预装全部。
要 MCU 的 app（清单里 `mcu = true`）只进有 MCU 的机型。下面的表照这些配置生成，不要手改。
改了清单或配置，跑 `python3 scripts/apps-table.py`。`scripts/boundary-lint.py` 会查表和配置对不对得上。

<!-- 表从这里起，scripts/apps-table.py 生成 -->

### 真 app

| 目录 | 名字 | 做什么 | 预装它的机型 |
|---|---|---|---|
| `agenda` | 日程 | 从你的日历取今天明天的安排，开会前十分钟提醒 | desk、qemu |
| `family` | 家庭时光屏 | 子女远程设的提醒和照片：到点提醒爸妈，点了已完成就回传 | desk、qemu |
| `list` | 清单 | 购物清单：加一样、去掉一样、念一遍；数据存在设备上 | desk、qemu |

### 样板（演示用，五个是假数据；代码共用 `samples/qcaps`）

| 目录 | 名字 | 做什么 | 预装它的机型 |
|---|---|---|---|
| `samples/flight` | 航班 | 查航班（样板：远端可逆，数据是假的） | desk、qemu |
| `samples/light` | 灯 | 调房间灯的亮度（样板：本地可逆） | desk、qemu |
| `samples/message` | 发消息 | 推送到手机：Bark / ntfy / 任何 webhook。不可逆 | desk、qemu |
| `samples/miles` | 里程 | 用你的航空账户查里程（样板：每次都要允许） | desk、qemu |
| `samples/order` | 外卖 | 点外卖并付款（样板：不可逆，只认实体键） | desk、qemu |
| `samples/timer` | 计时 | 倒计时、提醒（样板：本地可逆，到点推卡） | desk、qemu |
| `samples/weather` | 天气 | Open-Meteo 查天气，不要 key；早上简报 | desk、qemu |

产品：
- `family-display`：没写预装清单，跟着机型
- `vibeplay`：没写预装清单，跟着机型
<!-- 表到这里 -->
