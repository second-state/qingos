---
name: qgame
description: 在 QingOS 上做 FC 年代样子的原创小游戏（整屏 app，240×160、256 色、60 帧）。用 qapp::full 画精灵和地图块、读键、发音调和放音乐，用 qgame run / --headless / shot 自己验。人要做游戏、改游戏机带的游戏（疾风邮差、雷霆突击、鸭鸭搬面包、铁壳守营）、问整屏页怎么写时用。
---

# 做游戏：整屏 app

游戏就是 app：一个 wasm 模块加一个清单（ADR 0030）。系统不认「游戏」这个词，只认四样能力。

## 四样能力

清单 `app.toml` 写这几行：

```toml
[app]
name    = "mygame"            # 英文小写，和目录名一样
title   = "我的游戏"
command = "bin/mygame.cwasm"
screen  = "full"              # 整屏页：没有系统栏
rate_hz = 60                  # 系统每秒调 60 次
memory_mb = 16
cover   = "assets/cover.png"  # 家上的封面（ADR 0033）：游戏里截一块，96×80
```

封面这样做：`qgame shot <app> --frames N --input s.txt --scale 1 --out a.png` 截一张开玩的画面，
裁一块 96×80、主角在里面的，存成 `assets/cover.png`。掌机上一个点对一个点画，不缩。没有封面，家上写名字的头一个字。

1. **整屏页**：`screen = "full"`。菜单键归系统，按了停下游戏。
2. **逐帧画面**：`qapp::full::Frame`，240×160，一个像素一个字节，指向调色板的一格。调色板 256 格，自己定。每帧 `frame.show()` 一次。
3. **按键状态**：`Keys`。每帧开头 `keys.read()` 一次，再问 `held`（按着）、`pressed`（刚按下）、`released`。
   键：`UP DOWN LEFT RIGHT A B X Y L1 R1 START SELECT`。
4. **音调**：`tone(声道, 频率, 毫秒, 音量)`。声道：`Square1`、`Square2`（方波）、`Triangle`（三角波）、`Noise`（噪声，频率是它变的快慢）。
   第五个声道放短录音：`tone_wav(&wav)`，16 位 PCM，最长 2 秒。

不用要权限。状态都放在自己的内存里（一个 `static Mutex<Option<Game>>`）。以后系统存下整块内存做随时存档（ADR 0030 第 20 条，还没做）。
自己的存档用 `qapp::host::data_write(名字, 字节)`，读用 `data_read`。

骨架（这几款都是这样）：

```rust
static STATE: Mutex<Option<Game>> = Mutex::new(None);
qapp::main!(|app| {
    app.every(|| {
        let mut s = STATE.lock().unwrap();
        let g = s.get_or_insert_with(Game::default);
        g.keys.read();
        g.step();      // 走一帧：动、算碰撞、发声、画
        g.frame.show();
    });
});
```

`Cargo.toml` 要 `crate-type = ["cdylib", "rlib"]`，依赖 `qapp = { path = "../../crates/qapp" }`。加进根目录 `Cargo.toml` 的 members。

## SDK 的小工具（`qapp::full`）

- `Sprite::art(&["..yy..", ".yooy."], &[('y', 11), ('o', 13)])`：字符画写精灵。`frame.blit(&s, x, y, 左右翻)` 画上去。
  `scaled(k)` 放大，`recolor(&[(旧, 新)])` 换色（被打中闪白、大怪换颜色）。
- `TileMap::parse(&行, 16, |字符| 格)`：地图块。`draw(&mut frame, &tiles, &cam)` 只画看得见的。`hits(x, y, w, h, |格| 实心?)` 做碰撞。
- `Camera::follow(x, y, 世界宽, 世界高)`：主角出了画面中间那块框才跟。`to_screen`、`sees` 换坐标、跳过看不见的。
- 点阵字：`frame.text(&FONT, x, y, "第 1 关", 颜色)`、`text_center`、`text_outlined`（压在花背景上加描边）。`FONT.sprite(字, 颜色).scaled(2)` 做标题大字。
- 音乐：`Track::parse(声道, 音量, "C4 E4 G4:2 r A#3")`，`Song::new(一格几帧, 循环, 几轨)`，`music.play(song)`，每帧 `music.tick()`。
  音效用 `music.sfx(声道, 频率, 毫秒, 音量)`：音乐在那个声道上让出这么久，响完接上。

## 约定

- **调色板**：每个游戏自己定一张 `const PALETTE: [(格, [r, g, b])]`，格用有名字的常量（`DUCK`、`INK`……）。第 0 格当背景色。
- **精灵**：精灵和地图块里颜色格 0 是透明。主角 16×16。动画是几张精灵换着画：走两张（脚换着迈）、跳一张。
- **地图块**：一格 16 像素，画面是 15×10 格。关卡写成字符画（一个字符一格），角色的起点也写在里面，读的时候变成角色、格子留空。
- **位置**：用 1/16 像素的整数，不用浮点。同样的按键每次跑出来一样，测试才稳。随机数用自己的整数随机，开局从同一个数开始。
- **字**：画面上的字写在字符串里。改了字就重跑
  `python3 scripts/bake-font.py <fusion-pixel-font-12px-monospaced-bdf 的 zip> apps/<游戏>`，它写 `src/font.rs`，只带用到的字。
  漏了的字画成空心框，截图一看就知道。字体是缝合像素字体（OFL‑1.1），许可证在 `scripts/fonts/fusion-pixel-font/`，别删。
- **镜像**：游戏放在 `apps/<名字>/`。现在的机型（desk、qemu、vibeduck）都写了 `[image] apps`，不带游戏。别往它们的清单里加。

## 声音

- 旋律放 `Square1`，低音放 `Triangle`，鼓点放 `Noise`（高音名比如 `C8`、`C9` 是沙沙声）。
- 音效放 `Square2`，或者用 `music.sfx` 临时借一个声道。跳、捡东西、打中各用一个不一样的高低。
- 炸开这种声音：代码里生成一小段 WAV（噪声慢慢变小），`tone_wav` 放，和音乐混着响（看 thunder 的 `boom_wav`）。
- 音乐自己写：自己的旋律、自己的和弦。别哼出一首听过的游戏曲子。

## 从哪抄

- **《疾风邮差》`apps/courier`**：要地图块、画面跟着走、跑和跳的手感（按久跳高、跑起来跳远、急转打滑）、踩敌人、顶箱子、大怪，抄它的 `move_hero`、`bump`、`levels.rs` 和 `move_boss`。
- **《雷霆突击》`apps/thunder`**：要子弹、八个方向打、几种枪、屏上一堆东西、竖着往上爬的关、几种大怪、音乐加音效加录音一起响，抄它的 `fire`、`move_mobs`、`hit_mobs` 和 `boom_wav`。
- **《鸭鸭搬面包》`apps/duckpush`**：要一格一格走、选关菜单、撤回、存档，抄它的 `walk`、`undo`、`save` 和测试里的求解器。
- **《铁壳守营》`apps/ironcamp`**：要俯视、四个方向开、地形打得碎、道具，抄它的 `drive`（拐弯对齐 8 像素）、`break_wall` 和 `apply`。

## 自己验

qgame 在 `crates/qgame`。用 `cargo run -q -p qgame -- …`，或者 `cargo install --path crates/qgame` 以后直接 `qgame …`。

```sh
qgame run apps/courier                                   # 开窗口玩：方向键，X=A，Z=B，回车=Start，Esc 退出
qgame run apps/courier --headless --frames 200 --input s.txt   # 不开窗口，印出每个音调：「帧 76 音调 声道=1 频率=523 …」
qgame shot apps/courier --frames 120 --input s.txt --out a.png  # 第 120 帧存成 PNG（放大 3 倍；--scale 1 是原大小）
qgame run apps/duckpush --headless --frames 40 --input s.txt --data /tmp/存档   # data_write 存进这个目录
```

按键脚本一行一条：`0-29 right` 前 30 帧按着右，`30 a` 第 30 帧按 A，`#` 后面是注释。

- **截图一定要自己看。** 改了画面就 `qgame shot` 几张（标题、开玩、打大怪），用读图片的方法看：看得清没有，有没有空心框（漏字），颜色对不对。
- 想知道哪一帧起跳正好，在单元测试里循环试一遍（`Game::default()`，`keys.set(位)`，`step()`），找到了写进脚本。
- 写测试：游戏 crate 里的单元测试直接改状态（把鸭子放到坏蛋头上）验规矩；
  `crates/qgame/tests/samples.rs` 跑真的 wasm：按脚本按键，验发了哪些音调、截图某个像素的颜色、存档文件的内容。新游戏照它加一个。
- 做完跑：`cargo test --workspace && cargo clippy --workspace && python3 scripts/boundary-lint.py && python3 scripts/language-lint.py`，
  再 `scripts/build-apps.sh apps/<游戏>` 编成 `.cwasm`。

## 推到游戏机

在设备上：设置的 app 页上整屏 app 有「开」。菜单键（QEMU 里是 Esc）停下游戏、叠上菜单层，A 接着玩，B 退出。

`qgame push` **还没做**。`qgame new`（从模板起一个）也还没做：先复制一款改名。
游戏机的运行时也还没接上整屏页，现在只在开发机的 `qgame` 里跑。

## 原创，不复刻

- 做「那个年代的样子」，不做那个年代的某一款。角色、关卡、画面、音乐都自己做。
- 不复刻《超级玛丽》《魂斗罗》这些别人的作品：不照它们的角色、关卡、画面画，不哼它们的曲子，不带它们的素材。
  比如：敌人不画成蘑菇和乌龟，关卡里没有水管和问号砖，主角不穿背带裤。
- 人要你照某款老游戏原样做时，说清楚这一条，再给一个原创的版本。
- 像素画用代码或字符画自己画，不从网上拿图。
