//! 样板游戏《鸭鸭快跑》：横版跳跃（docs/adr/0030 第 16 条）。
//!
//! 小黄鸭往右跑，跳起来踩坏蛋，捡面包，走到鸭窝过关。三关，第三关的鸭窝前面有大坏蛋，踩三下才倒。
//! 十字键左右走，A 跳（按得短跳得低），按住 B 跑得快。START 开始。
//! 当模板抄：地图块（levels.rs 的字符画）、画面跟着走（Camera）、重力和碰撞（Body）、精灵动画（走两张、跳一张）。
//!
//! 位置用 1/16 像素的整数（`Body` 的 x、y），速度也是。这样慢慢加速也不丢小数，每次跑的结果都一样。

mod font;
mod levels;

use font::FONT;
use qapp::full::{key, Camera, Channel, Frame, Keys, Music, Song, Sprite, TileMap, Track, H, W};
use std::sync::Mutex;

/// 一格多少像素。
const T: i32 = 16;
/// 1 像素是 16 个小单位。
const SUB: i32 = 16;
const GRAVITY: i32 = 6;
const JUMP: i32 = -92;
const BOUNCE: i32 = -70;
const MAX_FALL: i32 = 96;
const WALK: i32 = 24;
const RUN: i32 = 36;

// 地图块的格。
const GRASS: u8 = 1;
const DIRT: u8 = 2;
const STONE: u8 = 3;
const PLANK: u8 = 4;
const NEST: u8 = 5;
const FLOWER: u8 = 6;

// 调色板的格。精灵里 0 是透明，所以天空用 0 当背景。
const SKY: u8 = 0;
const LEAF: u8 = 1;
const LEAF_LO: u8 = 2;
const SOIL: u8 = 3;
const SOIL_LO: u8 = 4;
const ROCK: u8 = 5;
const ROCK_HI: u8 = 6;
const ROCK_LO: u8 = 7;
const WOOD: u8 = 8;
const WOOD_LO: u8 = 9;
const STRAW: u8 = 10;
const DUCK: u8 = 11;
const DUCK_LO: u8 = 12;
const BEAK: u8 = 13;
const INK: u8 = 14;
const WHITE: u8 = 15;
const SHELL: u8 = 16;
const SHELL_LO: u8 = 17;
const RED: u8 = 18;
const CRUST: u8 = 19;
const CRUMB: u8 = 20;
const HILL_FAR: u8 = 21;
const HILL_NEAR: u8 = 22;
const GOLD: u8 = 24;
const PINK: u8 = 26;
const BOSS: u8 = 27;
const BOSS_LO: u8 = 28;

const PALETTE: [(u8, [u8; 3]); 27] = [
    (SKY, [0x8c, 0xd0, 0xf8]),
    (LEAF, [0x58, 0xc0, 0x40]),
    (LEAF_LO, [0x2c, 0x8a, 0x30]),
    (SOIL, [0xb0, 0x70, 0x40]),
    (SOIL_LO, [0x7a, 0x4a, 0x28]),
    (ROCK, [0xa0, 0xa0, 0xb0]),
    (ROCK_HI, [0xd0, 0xd0, 0xdc]),
    (ROCK_LO, [0x68, 0x68, 0x78]),
    (WOOD, [0xc8, 0x88, 0x48]),
    (WOOD_LO, [0x88, 0x50, 0x20]),
    (STRAW, [0xe8, 0xc0, 0x60]),
    (DUCK, [0xff, 0xd8, 0x20]),
    (DUCK_LO, [0xe0, 0xa0, 0x00]),
    (BEAK, [0xff, 0x80, 0x20]),
    (INK, [0x14, 0x14, 0x20]),
    (WHITE, [0xff, 0xff, 0xff]),
    (SHELL, [0xf4, 0xf0, 0xe0]),
    (SHELL_LO, [0xc0, 0xb8, 0xa0]),
    (RED, [0xe0, 0x40, 0x40]),
    (CRUST, [0xb8, 0x6a, 0x2c]),
    (CRUMB, [0xec, 0xb0, 0x5c]),
    (HILL_FAR, [0xb0, 0xe4, 0xc0]),
    (HILL_NEAR, [0x80, 0xcc, 0x90]),
    (GOLD, [0xff, 0xe0, 0x70]),
    (PINK, [0xff, 0x70, 0xa0]),
    (BOSS, [0xa8, 0x78, 0xd0]),
    (BOSS_LO, [0x70, 0x48, 0x98]),
];

const DUCK_ART: [&str; 16] = [
    "................",
    "......yyyy......",
    ".....yyyyyy.....",
    ".....yyykyyy....",
    ".....yyyyyyooo..",
    ".....yyyyyyoo...",
    "......yyyyy.....",
    ".......yyy......",
    ".y....yyyyyy....",
    ".yyyyyyyyyyyy...",
    ".yyyddyyyyyyyy..",
    "..yyyddddyyyy...",
    "..yyyyyyyyyyy...",
    "...ddddddddd....",
    ".....o...o......",
    "....oo..oo......",
];
const DUCK_COLORS: [(char, u8); 4] = [('y', DUCK), ('d', DUCK_LO), ('o', BEAK), ('k', INK)];

/// 坏蛋：一个生气的蛋，头上一道裂缝。
const EGG_ART: [&str; 16] = [
    "................",
    "......ssss......",
    ".....sskkss.....",
    "....sssskssss...",
    "...sssskssssss..",
    "...srrssssrrss..",
    "...ssrkssskrss..",
    "..ssskksskksss..",
    "..ssssssssssss..",
    "..sssskkkkssss..",
    "..ssskssssksss..",
    "..llssssssssll..",
    "...llssssssll...",
    "....llllllll....",
    "....oo....oo....",
    "...ooo....ooo...",
];
const EGG_COLORS: [(char, u8); 5] = [('s', SHELL), ('l', SHELL_LO), ('k', INK), ('r', RED), ('o', BEAK)];

const BREAD_ART: [&str; 7] = [
    "...cccccc...",
    ".ccmmmmmmcc.",
    "cmmcmmcmmcmc",
    "cmmmmmmmmmmc",
    "cmmmmmmmmmmc",
    ".cccccccccc.",
    "............",
];
const BREAD_COLORS: [(char, u8); 2] = [('c', CRUST), ('m', CRUMB)];

const CLOUD_ART: [&str; 8] = [
    ".......wwww.............",
    ".....wwwwwwww...www.....",
    "...wwwwwwwwwwwwwwwww....",
    "..wwwwwwwwwwwwwwwwwwww..",
    ".wwwwwwwwwwwwwwwwwwwwww.",
    "wwwwwwwwwwwwwwwwwwwwwwww",
    ".wwwwwwwwwwwwwwwwwwwwww.",
    "....wwwwwwwwwwwwwwww....",
];

fn tiles() -> Vec<Sprite> {
    let grass = Sprite::art(
        &[
            "gggggggggggggggg",
            "gGgggGggggGgggGg",
            "GGgGGGGgGGGGgGGG",
            "dGGddGGddGGddGGd",
            "dddddddddddddddd",
            "ddDddddddddDdddd",
            "dddddddDdddddddd",
            "dddddddddddddddd",
            "dDddddddddddDddd",
            "dddddddddddddddd",
            "ddddddDddddddddd",
            "dddddddddddddDdd",
            "ddddDddddddddddd",
            "dddddddddddddddd",
            "ddddddddddDddddd",
            "dddddddddddddddd",
        ],
        &[('g', LEAF), ('G', LEAF_LO), ('d', SOIL), ('D', SOIL_LO)],
    );
    let dirt = Sprite::art(
        &[
            "dddddddddddddddd",
            "ddDddddddddDdddd",
            "dddddddDdddddddd",
            "dddddddddddddddd",
            "dDddddddddddDddd",
            "dddddddddddddddd",
            "ddddddDddddddddd",
            "dddddddddddddDdd",
            "ddddDddddddddddd",
            "dddddddddddddddd",
            "ddddddddddDddddd",
            "dddddddddddddddd",
            "dDdddddddddddddd",
            "dddddddDdddddddd",
            "ddddddddddddDddd",
            "dddddddddddddddd",
        ],
        &[('d', SOIL), ('D', SOIL_LO)],
    );
    let stone = Sprite::art(
        &[
            "hhhhhhhhhhhhhhhl",
            "hrrrrrrrrrrrrrrl",
            "hrrrrrrrrrrrrrrl",
            "hrrhrrrrrrrrrrrl",
            "hrrrrrrrrrrrrrrl",
            "hrrrrrrrrrrhrrrl",
            "hrrrrrrrrrrrrrrl",
            "hrrrrrrrrrrrrrrl",
            "hrrrrrrrrrrrrrrl",
            "hrrrrrhrrrrrrrrl",
            "hrrrrrrrrrrrrrrl",
            "hrrrrrrrrrrrrrrl",
            "hrrrrrrrrrrrrhrl",
            "hrrrrrrrrrrrrrrl",
            "hrrrrrrrrrrrrrrl",
            "llllllllllllllll",
        ],
        &[('h', ROCK_HI), ('r', ROCK), ('l', ROCK_LO)],
    );
    let plank = Sprite::art(
        &[
            "wwwwwwwwwwwwwwww",
            "wwwWwwwwwwwwWwww",
            "wwwwwwwwwwwwwwww",
            "WWWWWWWWWWWWWWWW",
            ".W............W.",
            ".W............W.",
        ],
        &[('w', WOOD), ('W', WOOD_LO)],
    );
    let nest = Sprite::art(
        &[
            "................",
            "................",
            "................",
            "................",
            "................",
            "................",
            "................",
            ".....gggggg.....",
            "....gggggggg....",
            "s..ssssssssss..s",
            "sSsSsSsSsSsSsSsS",
            "SsSsSsSsSsSsSsSs",
            ".sSsSsSsSsSsSsS.",
            "..SsSsSsSsSsSs..",
            "...ssssssssss...",
            "................",
        ],
        &[('s', STRAW), ('S', WOOD_LO), ('g', DUCK)],
    );
    let flower = Sprite::art(
        &[
            "................",
            "................",
            "................",
            "................",
            "................",
            "................",
            "......p.p.......",
            ".....ppyppp.....",
            "......ppp.......",
            ".......g........",
            ".......g..gg....",
            "...gg..g.gg.....",
            "....gg.gg.......",
            "......gg........",
            ".......g........",
            ".......g........",
        ],
        &[('p', PINK), ('y', DUCK), ('g', LEAF_LO)],
    );
    vec![Sprite::art(&[], &[]), grass, dirt, stone, plank, nest, flower]
}

struct Art {
    tiles: Vec<Sprite>,
    duck: [Sprite; 3],
    egg: [Sprite; 2],
    squashed: Sprite,
    boss: Sprite,
    bread: Sprite,
    cloud: Sprite,
}

impl Art {
    fn new() -> Art {
        let stand = Sprite::art(&DUCK_ART, &DUCK_COLORS);
        // 走的第二张：脚迈开。
        let mut walk = stand.clone();
        walk.px[14 * 16..].fill(0);
        for (x, y) in [(4, 14), (11, 14), (3, 15), (4, 15), (11, 15), (12, 15)] {
            walk.px[y * 16 + x] = BEAK;
        }
        // 跳：翅膀往上扇，脚收起来。
        let mut jump = stand.clone();
        jump.px[14 * 16..].fill(0);
        for (x, y) in [(1, 7), (2, 6), (1, 6), (5, 14), (6, 14), (9, 14), (10, 14)] {
            jump.px[y * 16 + x] = if y == 14 { BEAK } else { DUCK };
        }
        let egg = Sprite::art(&EGG_ART, &EGG_COLORS);
        let mut egg2 = egg.clone();
        egg2.px[14 * 16..].fill(0);
        for (x, y) in [(5, 14), (10, 14), (5, 15), (6, 15), (10, 15), (11, 15)] {
            egg2.px[y * 16 + x] = BEAK;
        }
        // 踩扁了：只剩下面一半，压成 6 行。
        let squashed = Sprite { w: 16, h: 6, px: egg.px[10 * 16..].to_vec() };
        let boss = egg.scaled(2).recolor(&[(SHELL, BOSS), (SHELL_LO, BOSS_LO)]);
        Art {
            tiles: tiles(),
            duck: [stand, walk, jump],
            egg: [egg, egg2],
            squashed,
            boss,
            bread: Sprite::art(&BREAD_ART, &BREAD_COLORS),
            cloud: Sprite::art(&CLOUD_ART, &[('w', WHITE)]),
        }
    }
}

fn solid(v: u8) -> bool {
    matches!(v, GRASS | DIRT | STONE)
}

/// 会动、受重力的一块：鸭子、坏蛋、大怪。x、y 是左上角，单位 1/16 像素。
#[derive(Debug, Clone, Copy, Default)]
pub struct Body {
    pub x: i32,
    pub y: i32,
    pub vx: i32,
    pub vy: i32,
    pub w: i32,
    pub h: i32,
    pub ground: bool,
}

impl Body {
    fn at(px: i32, py: i32, w: i32, h: i32) -> Body {
        Body { x: px * SUB, y: py * SUB, w, h, ..Default::default() }
    }
    pub fn px(&self) -> (i32, i32) {
        (self.x.div_euclid(SUB), self.y.div_euclid(SUB))
    }
    fn overlaps(&self, o: &Body) -> bool {
        let ((ax, ay), (bx, by)) = (self.px(), o.px());
        ax < bx + o.w && bx < ax + self.w && ay < by + o.h && by < ay + self.h
    }

    /// 站在 (px, py) 时，往下一个像素会不会被挡住：实心的格，或者脚正好落在木板的顶上。
    fn blocked_below(&self, m: &TileMap, px: i32, py: i32) -> bool {
        let bottom = py + self.h;
        m.hits(px, py + 1, self.w, self.h, solid) || (bottom % T == 0 && m.hits(px, bottom, self.w, 1, |v| v == PLANK))
    }

    /// 走一帧：先横着走，撞墙停；再加重力竖着走，落地停。回横着撞没撞墙。
    fn advance(&mut self, m: &TileMap) -> bool {
        let (mut px, py) = self.px();
        let tx = (self.x + self.vx).div_euclid(SUB);
        let mut wall = false;
        while px != tx {
            let s = (tx - px).signum();
            if m.hits(px + s, py, self.w, self.h, solid) {
                wall = true;
                break;
            }
            px += s;
        }
        if wall {
            self.x = px * SUB;
            self.vx = 0;
        } else {
            self.x += self.vx;
        }
        self.vy = (self.vy + GRAVITY).min(MAX_FALL);
        let (px, mut py) = self.px();
        let ty = (self.y + self.vy).div_euclid(SUB);
        let mut stop = false;
        while py != ty {
            let s = (ty - py).signum();
            let hit = if s > 0 { self.blocked_below(m, px, py) } else { m.hits(px, py - 1, self.w, self.h, solid) };
            if hit {
                stop = true;
                break;
            }
            py += s;
        }
        if stop {
            self.y = py * SUB;
            self.vy = 0;
        } else {
            self.y += self.vy;
        }
        let (px, py) = self.px();
        self.ground = self.vy >= 0 && self.blocked_below(m, px, py);
        if self.ground {
            self.y = py * SUB;
            self.vy = 0;
        }
        wall
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Enemy {
    pub body: Body,
    pub dir: i32,
    pub alive: bool,
    /// 踩扁以后还要画几帧。
    pub squash: u32,
}

#[derive(Debug, Clone, Copy)]
pub struct Boss {
    pub body: Body,
    pub hp: u32,
    /// 被踩以后还有几帧不能再踩（一闪一闪）。
    pub hurt: u32,
    pub timer: u32,
    /// 倒下以后过了几帧。0 是还没倒。
    pub down: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Title,
    Play,
    /// 掉下去或碰到坏蛋：停一会儿再从这关开头来。
    Dying,
    Clear,
    Over,
    Win,
}

fn level_tune() -> Song {
    let lead = "G4 B4 D5 G5:2 E5 D5:2 C5 D5 E5 C5:2 B4 A4:2 B4 D5 G5 B5:2 A5 G5:2 F#5 E5 F#5 D5:4 r \
                E5 G5 E5 C5:2 D5 E5:2 D5 B4 G4 B4:2 C5 D5:2 C5 E5 D5 B4:2 A4 F#4:2 G4:2 D5:2 G4:4";
    let bass = "G2:2 D3:2 G2:2 D3:2 C3:2 G3:2 D3:2 F#3:2 G2:2 D3:2 G2:2 B2:2 D3:2 A2:2 D3:2 A2:2 \
                C3:2 G3:2 C3:2 E3:2 G2:2 D3:2 G2:2 D3:2 A2:2 E3:2 D3:2 F#3:2 G2:2 D3:2 G2:4";
    let drum = "C8 r C9 r C8 r C9 r ".repeat(8);
    Song::new(7, true, vec![
        Track::parse(Channel::Square1, 16, lead).unwrap(),
        Track::parse(Channel::Triangle, 40, bass).unwrap(),
        Track::parse(Channel::Noise, 6, &drum).unwrap(),
    ])
}

fn boss_tune() -> Song {
    let lead = "A4 C5 E5 A4 G4 B4 D5 G4 F4 A4 C5 F4 E4 G#4 B4 E4";
    let bass = "A2:4 G2:4 F2:4 E2:4";
    Song::new(6, true, vec![
        Track::parse(Channel::Square1, 18, lead).unwrap(),
        Track::parse(Channel::Triangle, 45, bass).unwrap(),
        Track::parse(Channel::Noise, 8, "C8 r C8 C9 ").unwrap(),
    ])
}

fn jingle(lead: &str, bass: &str) -> Song {
    Song::new(7, false, vec![Track::parse(Channel::Square1, 28, lead).unwrap(), Track::parse(Channel::Triangle, 45, bass).unwrap()])
}

pub struct Game {
    pub frame: Frame,
    pub keys: Keys,
    pub music: Music,
    art: Art,
    pub mode: Mode,
    /// 第几关（从 0 数）。
    pub level: usize,
    pub map: TileMap,
    pub cam: Camera,
    pub duck: Body,
    left: bool,
    pub enemies: Vec<Enemy>,
    /// 面包：左上角的像素位置、捡了没有。
    pub breads: Vec<(i32, i32, bool)>,
    pub boss: Option<Boss>,
    pub lives: u32,
    pub bread_count: u32,
    timer: u32,
    tick: u32,
    shake: u32,
}

impl Default for Game {
    fn default() -> Self {
        let mut frame = Frame::default();
        for (i, rgb) in PALETTE {
            frame.palette[i as usize] = rgb;
        }
        let mut g = Game {
            frame,
            keys: Keys::default(),
            music: Music::default(),
            art: Art::new(),
            mode: Mode::Title,
            level: 0,
            map: TileMap::new(0, 0, T),
            cam: Camera::default(),
            duck: Body::default(),
            left: false,
            enemies: Vec::new(),
            breads: Vec::new(),
            boss: None,
            lives: 3,
            bread_count: 0,
            timer: 0,
            tick: 0,
            shake: 0,
        };
        g.load(0);
        g
    }
}

const LEVELS: [&[&str; 10]; 3] = [&levels::LEVEL1, &levels::LEVEL2, &levels::LEVEL3];

impl Game {
    /// 读一关：地图块里的 `@ o e X` 变成鸭子、面包、坏蛋、大怪，格子留空。
    pub fn load(&mut self, level: usize) {
        self.level = level;
        let rows = LEVELS[level];
        self.map = TileMap::parse(rows, T, |c| match c {
            'G' => GRASS,
            'D' => DIRT,
            'S' => STONE,
            'W' => PLANK,
            'F' => NEST,
            '*' => FLOWER,
            _ => 0,
        });
        self.enemies.clear();
        self.breads.clear();
        self.boss = None;
        for (y, r) in rows.iter().enumerate() {
            for (x, c) in r.chars().enumerate() {
                let (px, py) = (x as i32 * T, y as i32 * T);
                match c {
                    '@' => self.duck = Body::at(px + 3, py + 3, 10, 13),
                    'o' => self.breads.push((px + 2, py + 5, false)),
                    'e' => self.enemies.push(Enemy { body: Body::at(px + 2, py + 2, 12, 14), dir: -1, alive: true, squash: 0 }),
                    'X' => self.boss = Some(Boss { body: Body::at(px + 2, py + 4, 28, 28), hp: 3, hurt: 0, timer: 0, down: 0 }),
                    _ => {}
                }
            }
        }
        self.left = false;
        self.cam = Camera::default();
        self.follow();
    }

    fn follow(&mut self) {
        let (x, y) = self.duck.px();
        let (ww, wh) = self.map.px_size();
        self.cam.follow(x + 5, y, ww, wh);
    }

    fn begin_level(&mut self, level: usize) {
        self.load(level);
        self.mode = Mode::Play;
        self.music.play(if self.boss.is_some() { boss_tune() } else { level_tune() });
    }

    fn die(&mut self) {
        self.mode = Mode::Dying;
        self.timer = 0;
        self.music.play(jingle("E5 D5 C5 B4 A4:2 r A3:4", "A2:6 E2:5"));
    }

    /// 走一帧：按键已经读进 `keys`。
    pub fn step(&mut self) {
        self.tick += 1;
        self.shake = self.shake.saturating_sub(1);
        match self.mode {
            Mode::Title => {
                if self.keys.pressed(key::START) || self.keys.pressed(key::A) {
                    self.lives = 3;
                    self.bread_count = 0;
                    self.begin_level(0);
                }
            }
            Mode::Play => self.play(),
            Mode::Dying => {
                self.timer += 1;
                if self.timer >= 100 {
                    self.lives -= 1;
                    if self.lives == 0 {
                        self.mode = Mode::Over;
                        self.timer = 0;
                    } else {
                        self.begin_level(self.level);
                    }
                }
            }
            Mode::Clear => {
                self.timer += 1;
                if self.timer >= 120 {
                    if self.level + 1 < LEVELS.len() {
                        self.begin_level(self.level + 1);
                    } else {
                        self.mode = Mode::Win;
                        self.music.play(level_tune());
                    }
                }
            }
            Mode::Over | Mode::Win => {
                self.timer += 1;
                if self.timer > 60 && (self.keys.pressed(key::START) || self.keys.pressed(key::A)) {
                    self.mode = Mode::Title;
                    self.music.stop();
                    self.load(0);
                }
            }
        }
        self.music.tick();
        self.draw();
    }

    fn play(&mut self) {
        let k = self.keys;
        // 走：慢慢加到目标速度，地上快、空中慢。
        let dir = k.held(key::RIGHT) as i32 - k.held(key::LEFT) as i32;
        let target = dir * if k.held(key::B) { RUN } else { WALK };
        let accel = if self.duck.ground { 3 } else { 2 };
        self.duck.vx += (target - self.duck.vx).clamp(-accel, accel);
        if dir != 0 {
            self.left = dir < 0;
        }
        if k.pressed(key::A) && self.duck.ground {
            self.duck.vy = JUMP;
            self.music.sfx(Channel::Square2, 523, 90, 35);
        }
        // 松开 A 就不再往上冲：按得短跳得低。
        if !k.held(key::A) && self.duck.vy < -32 {
            self.duck.vy = -32;
        }
        let bottom_before = self.duck.px().1 + self.duck.h;
        self.duck.advance(&self.map);
        // 不往画面左边外面走。
        if self.duck.px().0 < self.cam.x {
            self.duck.x = self.cam.x * SUB;
            self.duck.vx = 0;
        }
        if self.duck.px().1 > H as i32 {
            self.die();
            return;
        }
        self.follow();
        self.take_breads();
        self.move_enemies(bottom_before);
        if self.mode != Mode::Play {
            return;
        }
        self.move_boss(bottom_before);
        if self.mode != Mode::Play {
            return;
        }
        // 走进鸭窝过关。第三关要先打倒大怪。
        let boss_up = self.boss.is_some_and(|b| b.down == 0);
        let (dx, dy) = self.duck.px();
        if !boss_up && self.map.hits(dx, dy, self.duck.w, self.duck.h, |v| v == NEST) {
            self.mode = Mode::Clear;
            self.timer = 0;
            self.music.play(jingle("C5 E5 G5 C6:2 G5 C6:6", "C3:4 G3:4 C4:4"));
        }
    }

    fn take_breads(&mut self) {
        let (dx, dy) = self.duck.px();
        for b in &mut self.breads {
            if !b.2 && dx < b.0 + 12 && b.0 < dx + self.duck.w && dy < b.1 + 6 && b.1 < dy + self.duck.h {
                b.2 = true;
                self.bread_count += 1;
                self.music.sfx(Channel::Square2, 1568, 70, 30);
            }
        }
    }

    /// 踩：鸭子在往下掉，上一帧脚还在对方头顶上面（差几个像素也算）。
    fn stomps(&self, bottom_before: i32, top: i32) -> bool {
        self.duck.vy > 0 && bottom_before <= top + 6
    }

    fn move_enemies(&mut self, bottom_before: i32) {
        for i in 0..self.enemies.len() {
            let mut e = self.enemies[i];
            if !e.alive {
                e.squash = e.squash.saturating_sub(1);
                self.enemies[i] = e;
                continue;
            }
            // 离画面远的先不动：走到它跟前它才开始走。
            let (ex, ey) = e.body.px();
            if ex > self.cam.x + W as i32 + 32 {
                continue;
            }
            e.body.vx = e.dir * 8;
            let wall = e.body.advance(&self.map);
            // 撞墙、前面没地了就掉头。
            let (ex2, ey2) = e.body.px();
            let front = if e.dir > 0 { ex2 + e.body.w } else { ex2 - 1 };
            let edge = e.body.ground && !self.map.hits(front, ey2 + e.body.h, 1, 1, |v| solid(v) || v == PLANK);
            if wall || edge {
                e.dir = -e.dir;
            }
            if ey > H as i32 {
                e.alive = false;
            }
            if e.alive && self.duck.overlaps(&e.body) {
                if self.stomps(bottom_before, ey2) {
                    e.alive = false;
                    e.squash = 30;
                    self.duck.vy = BOUNCE;
                    self.music.sfx(Channel::Noise, 1200, 120, 40);
                } else {
                    self.enemies[i] = e;
                    self.die();
                    return;
                }
            }
            self.enemies[i] = e;
        }
    }

    fn move_boss(&mut self, bottom_before: i32) {
        let Some(mut b) = self.boss else { return };
        if b.down > 0 {
            b.down += 1;
            self.boss = Some(b);
            return;
        }
        b.timer += 1;
        b.hurt = b.hurt.saturating_sub(1);
        let was_air = !b.body.ground;
        if b.body.ground {
            b.body.vx = 0;
            // 隔一会儿朝鸭子跳一下。
            if b.timer % 70 == 0 {
                b.body.vy = -84;
                b.body.vx = if self.duck.px().0 < b.body.px().0 { -20 } else { 20 };
            }
        }
        b.body.advance(&self.map);
        if was_air && b.body.ground {
            self.shake = 10;
            self.music.sfx(Channel::Noise, 400, 150, 45);
        }
        if self.duck.overlaps(&b.body) {
            if self.stomps(bottom_before, b.body.px().1) {
                self.duck.vy = JUMP;
                if b.hurt == 0 {
                    b.hp -= 1;
                    b.hurt = 60;
                    self.music.sfx(Channel::Square2, 220, 200, 45);
                    if b.hp == 0 {
                        b.down = 1;
                        self.music.play(jingle("G5 E5 C5 G5 C6:4", "C3:4 G2:4"));
                    }
                }
            } else if b.hurt == 0 {
                self.boss = Some(b);
                self.die();
                return;
            }
        }
        self.boss = Some(b);
    }

    fn draw(&mut self) {
        let f = &mut self.frame;
        let shake = if self.shake > 0 { (self.shake as i32 % 2) * 2 - 1 } else { 0 };
        let cam = Camera { x: self.cam.x, y: self.cam.y + shake };
        f.clear(SKY);
        // 远处的云和山：走得比地面慢，看起来远。
        for i in -1..4 {
            let x = i * 110 - (cam.x / 4).rem_euclid(110);
            f.blit(&self.art.cloud, x, 14 + (i.rem_euclid(2)) * 18, false);
        }
        for (color, speed, base, period) in [(HILL_FAR, 3, 88, 140), (HILL_NEAR, 2, 104, 96)] {
            for sx in 0..W as i32 {
                let t = (sx + cam.x / speed).rem_euclid(period);
                let top = base - (period / 2 - (t - period / 2).abs()) / 2;
                f.rect(sx, top, 1, H as i32 - top, color);
            }
        }
        self.map.draw(f, &self.art.tiles, &cam);
        for &(x, y, taken) in &self.breads {
            if !taken && cam.sees(x, y, 12, 8) {
                let bob = [0, 0, 1, 1, 1, 0, 0, -1, -1, -1][(self.tick / 6 % 10) as usize];
                f.blit(&self.art.bread, x - cam.x, y - cam.y + bob, false);
            }
        }
        let step = (self.tick / 8 % 2) as usize;
        for e in &self.enemies {
            let (x, y) = e.body.px();
            if e.alive {
                f.blit(&self.art.egg[step], x - 2 - cam.x, y - 2 - cam.y, e.dir > 0);
            } else if e.squash > 0 {
                f.blit(&self.art.squashed, x - 2 - cam.x, y + 8 - cam.y, false);
            }
        }
        if let Some(b) = &self.boss {
            let (x, y) = b.body.px();
            let blink = (b.hurt > 0 || b.down > 0) && self.tick % 6 < 3;
            if b.down < 90 && !blink {
                f.blit(&self.art.boss, x - 2 - cam.x, y - 4 - cam.y, self.duck.px().0 > x);
            }
        }
        let (dx, dy) = self.duck.px();
        let pose = if !self.duck.ground {
            2
        } else if self.duck.vx != 0 {
            (self.tick / 6 % 2) as usize
        } else {
            0
        };
        let hide = self.mode == Mode::Dying && self.tick % 8 < 4;
        if self.mode != Mode::Title && !hide {
            f.blit(&self.art.duck[pose], dx - 3 - cam.x, dy - 3 - cam.y, self.left);
        }
        self.draw_text();
    }

    fn draw_text(&mut self) {
        let f = &mut self.frame;
        match self.mode {
            Mode::Title => {
                f.rect(0, 128, W as i32, 32, LEAF);
                let big = self.art.duck[(self.tick / 10 % 2) as usize].scaled(3);
                f.blit(&big, (W as i32 - 48) / 2, 78, false);
                // 标题用两倍大的字：字先变成精灵再放大。
                let big_title = FONT.sprite("鸭鸭快跑", GOLD).scaled(2);
                let edge = big_title.recolor(&[(GOLD, INK)]);
                let tx = (W as i32 - big_title.w) / 2;
                for (ox, oy) in [(-2, 0), (2, 0), (0, -2), (0, 2), (2, 2)] {
                    f.blit(&edge, tx + ox, 20 + oy, false);
                }
                f.blit(&big_title, tx, 20, false);
                f.text_outlined(&FONT, (W as i32 - FONT.width("十字键走  A 跳  B 跑")) / 2, 52, "十字键走  A 跳  B 跑", WHITE, INK);
                if (self.tick / 30).is_multiple_of(2) {
                    let s = "按 START 开始";
                    f.text_outlined(&FONT, (W as i32 - FONT.width(s)) / 2, 140, s, WHITE, INK);
                }
            }
            _ => {
                f.text_outlined(&FONT, 4, 3, &format!("第 {} 关", self.level + 1), WHITE, INK);
                f.blit(&self.art.bread, 96, 6, false);
                f.text_outlined(&FONT, 112, 3, &format!("x {}", self.bread_count), WHITE, INK);
                let head = &self.art.duck[0];
                for i in 0..self.lives as i32 {
                    f.blit(head, W as i32 - 18 - i * 14, 1, true);
                }
                if let Some(b) = &self.boss {
                    if b.down == 0 {
                        f.text_outlined(&FONT, 4, 18, "大坏蛋", RED, INK);
                        for i in 0..b.hp as i32 {
                            f.rect(42 + i * 10, 21, 8, 6, RED);
                        }
                    }
                }
                let msg = match self.mode {
                    Mode::Clear => format!("第 {} 关 过了！", self.level + 1),
                    Mode::Over => "没命了，按 START 再来".to_string(),
                    Mode::Win => format!("鸭鸭赢了！面包 {} 个", self.bread_count),
                    _ => String::new(),
                };
                if !msg.is_empty() {
                    f.text_outlined(&FONT, (W as i32 - FONT.width(&msg)) / 2, 60, &msg, GOLD, INK);
                }
            }
        }
    }
}

static STATE: Mutex<Option<Game>> = Mutex::new(None);

qapp::main!(|app| {
    app.every(|| {
        let mut s = STATE.lock().unwrap();
        let g = s.get_or_insert_with(Game::default);
        g.keys.read();
        g.step();
        g.frame.show();
    });
});

#[cfg(test)]
mod tests {
    use super::*;

    fn run(g: &mut Game, frames: u32, bits: u32) {
        for _ in 0..frames {
            g.keys.set(bits);
            g.step();
        }
    }

    #[test]
    fn levels_have_a_start_a_nest_and_the_last_one_a_boss() {
        for (i, rows) in LEVELS.iter().enumerate() {
            let all: String = rows.concat();
            assert_eq!(all.matches('@').count(), 1, "第 {} 关", i + 1);
            assert_eq!(all.matches('F').count(), 1, "第 {} 关", i + 1);
            assert_eq!(all.contains('X'), i == 2, "第 {} 关", i + 1);
        }
    }

    #[test]
    fn duck_stands_runs_jumps_and_lands() {
        let mut g = Game::default();
        run(&mut g, 1, key::START);
        assert_eq!(g.mode, Mode::Play);
        run(&mut g, 10, 0);
        assert!(g.duck.ground);
        let y0 = g.duck.y;
        run(&mut g, 1, key::A);
        run(&mut g, 10, key::A);
        assert!(g.duck.y < y0 - 20 * SUB, "跳起来了");
        run(&mut g, 60, 0);
        assert!(g.duck.ground && g.duck.y == y0, "落回地上");
        let x0 = g.duck.x;
        run(&mut g, 60, key::RIGHT);
        assert!(g.duck.x > x0 + 60 * SUB);
    }

    #[test]
    fn stomping_an_egg_kills_it_and_walking_into_one_kills_the_duck() {
        let mut g = Game::default();
        run(&mut g, 1, key::START);
        // 把鸭子放到第一个坏蛋头顶上，往下掉：踩扁，鸭子弹起来。
        let e = g.enemies[0].body;
        g.duck.x = e.x;
        g.duck.y = e.y - 20 * SUB;
        g.duck.vy = 40;
        run(&mut g, 8, 0);
        assert!(!g.enemies[0].alive);
        assert!(g.duck.vy < 0 && g.mode == Mode::Play);
        // 第二个坏蛋：鸭子横着走过去碰上，死，100 帧后少一条命，从这关开头来。
        let e = g.enemies[1].body;
        g.duck.x = e.x - 40 * SUB;
        g.duck.y = e.y;
        run(&mut g, 60, key::RIGHT);
        assert_eq!(g.mode, Mode::Dying);
        run(&mut g, 100, 0);
        assert_eq!((g.mode, g.lives), (Mode::Play, 2));
        assert!(g.enemies.iter().all(|e| e.alive));
    }

    #[test]
    fn three_stomps_bring_the_boss_down_and_open_the_nest() {
        let mut g = Game::default();
        g.begin_level(2);
        assert!(g.boss.is_some());
        for _ in 0..3 {
            let b = g.boss.unwrap().body;
            g.duck.x = b.x + 8 * SUB;
            g.duck.y = b.y - 24 * SUB;
            g.duck.vy = 40;
            g.duck.vx = 0;
            run(&mut g, 10, 0);
            run(&mut g, 70, 0);
            if g.mode != Mode::Play {
                break;
            }
        }
        assert_eq!(g.mode, Mode::Play);
        assert!(g.boss.unwrap().down > 0);
        // 走进鸭窝：过关。最后一关过了是赢。
        let (ex, ey) = (68 * T + 3, 7 * T + 3);
        g.duck = Body::at(ex, ey, 10, 13);
        run(&mut g, 2, 0);
        assert_eq!(g.mode, Mode::Clear);
        run(&mut g, 120, 0);
        assert_eq!(g.mode, Mode::Win);
    }
}
