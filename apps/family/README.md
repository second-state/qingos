# 家庭时光屏

放在爸妈家客厅的屏。子女在手机上设提醒、传照片、捎话。屏到点提醒，爸妈点「已完成」或「稍后提醒」，结果回到子女手机上。

一共三端：

| 端 | 在哪 | 是什么 |
|---|---|---|
| 屏 | `apps/family/src` | QingOS 上的 wasm app。版面、提醒、照片、捎话、今天的事情、问 AI |
| 服务端 | `family-moments/server` | Rust（axum）。家庭、成员、配对、计划、回传、推送。网页子女端也在这里 |
| iOS | `family-moments/ios` | SwiftUI，子女用。今天、提醒、照片、捎话、设置 |

服务端和 iOS 不在 QingOS 的仓库里：在另一个项目 `family-moments`，和 QingOS 的仓库平级放（`../family-moments`）。
QingOS 的仓库只放屏这一头。接口在 `family-moments/server/src/main.rs` 开头，改接口两边一起改。

## 一条线

1. 子女在 iOS 上建一个家庭（`POST /api/family`），拿到口令。兄弟姐妹用邀请码加入。
2. 屏的设置 → app → 家庭时光屏：填服务端地址和六位配对码。屏第一次同步时用配对码换设备的口令。配对码用一次就换。
3. 子女加提醒。服务端合成到点念的那句（Edge 朗读接口，断了用 macOS `say`），版本号加一。
4. 屏每分钟问一次计划，带着手里的版本号。没变，服务端回 304。变了，屏换掉子女设的提醒，下照片和声音。
5. 到点，屏弹大卡、放声音，回传 `fired`。爸妈点「已完成」或「稍后提醒」，回传 `done` 或 `snooze`。断网时结果留在屏上，联网后补传。
6. 服务端按 `occurrence`（id@日期@时间）去重。要紧的推到子女手机（Bark）：已完成、稍后、换天时没确认、响了很久没确认、屏半小时没联网、爸妈捎话、爸妈看到了捎话。

## 跑起来

服务端和 iOS 怎么起，见 `family-moments/README.md`。屏这一头：开发机上 `./talk.sh`，或者 `apps/family/play.sh`（起服务端和 QEMU，人来玩）。

## 验

- `apps/family/demo.sh`：真服务端加开发机上的 QingOS，约四分钟。建家庭、配对、到点、已完成、稍后、捎话两头、回传不重复。
- `apps/family/tour.sh`：真服务端加 QEMU，屏上每一步截图。
- `apps/family/play.sh`：起服务端和 QEMU，人来玩。打出邀请码和配对码。
- `cargo test -p family`；服务端的在 `family-moments/server` 里 `cargo test`。

这几个脚本 `source apps/family/with-server.sh` 起服务端：它找 `FAMILY_MOMENTS`，没设就找 QingOS 仓库旁边的 `family-moments`。

## 数据和口令

服务端数据在一个目录里，都是 JSON（`family-moments/server/src/store.rs` 开头有说明）。口令只存 SHA-256。
推送地址（Bark）是每个子女自己在设置里填的，存在服务端的数据目录里，不进仓库。

上线前要做：服务端前面放 https（iOS 现在允许 http，`family-moments/ios/project.yml` 里的 `NSAllowsArbitraryLoads` 要去掉）。
