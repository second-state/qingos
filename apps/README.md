# app

这里是 QingOS 自己带的 app。运行时不认这里的任何一个（docs/ARCHITECTURE.md「操作系统和 App 的边界」）。
怎么写 app 看 docs/APP.md。

- `apps/<名字>/`：真 app。
- `apps/duckpush`：样板游戏（整屏页，docs/adr/0030 第 16 条）。给游戏机，现在的机型都不预装。
- `apps/ironcamp`：游戏《铁壳守营》，俯视的坦克战，二十关。也只给游戏机。
- `apps/courier`：游戏《疾风邮差》，横版跳跃，六关，替了样板《鸭鸭快跑》。也只给游戏机。
- `apps/thunder`：游戏《雷霆突击》，横版射击，四关，替了样板《鸭鸭水枪队》。也只给游戏机。
  怎么做这种游戏看 `skills/qgame/SKILL.md`。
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
| `courier` | 疾风邮差 | 横版跳跃：小邮差送急件，跑、跳、顶箱子、踩发条兵，六关，最后打邮件大盗 | game |
| `duck` | 小黄鸭 | 走、转头、坐下站起、踢球、翻跟头、叼东西；摔了自己爬起来 | vibeduck |
| `duckpush` | 鸭鸭搬面包 | 推箱子：把面包推到盘子上，二十关，过一关存一关，能撤回 | game |
| `family` | 家庭时光屏 | 子女远程设的提醒和照片：到点提醒爸妈，点了已完成就回传 | desk、qemu |
| `ironcamp` | 铁壳守营 | 开小坦克守营地：砖墙打得碎，钢墙打不动，一关二十辆敌车，二十关 | game |
| `list` | 清单 | 购物清单：加一样、去掉一样、念一遍；数据存在设备上 | desk、qemu |
| `thunder` | 雷霆突击 | 横版射击：突击队员往前打，八个方向开枪，捡勋章换枪，四关，每关一个大怪 | game |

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
- `pixel-handheld`：没写预装清单，跟着机型
<!-- 表到这里 -->
