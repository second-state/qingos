//! 样板游戏《鸭鸭水枪队》：横版射击（docs/adr/0030 第 16 条）。
//!
//! 小黄鸭拿水枪往右走，机器青蛙从画面两边跳过来。按住上往上打，上加左右斜着往上打，
//! 在地上按下蹲着打，在空中按下加左右斜着往下打。打下飘过来的气球，掉下来的箱子换枪。
//! 走到头是大铁蛙，打倒它就赢了。十字键走，A 打（按住连着打），B 跳，START 开始。
//! 当模板抄：屏上一次很多东西（定长的数组、用完就删）、子弹、音效和背景音乐一起响（`Music::sfx` 和 `tone_wav`）。

mod font;

use font::FONT;
use qapp::full::{key, tone_wav, Camera, Channel, Frame, Keys, Music, Song, Sprite, TileMap, Track, H, W};
use std::sync::Mutex;

const T: i32 = 16;
const SUB: i32 = 16;
const GRAVITY: i32 = 6;
const MAX_FALL: i32 = 96;
/// 关卡多宽（格）。最后一屏是大铁蛙。
const WORLD_TILES: i32 = 150;
/// 屏上最多几个：多了就不再出。
const MAX_SHOTS: usize = 48;
const MAX_FROGS: usize = 14;
const MAX_SPITS: usize = 24;
const MAX_SPARKS: usize = 96;

// 地图块的格。
const FLOOR: u8 = 1;
const CRATE: u8 = 2;
const GRATE: u8 = 3;

// 调色板的格。
const SKY: u8 = 0;
const SKY2: u8 = 1;
const SKY3: u8 = 2;
const DUSK: u8 = 3;
const TOWN: u8 = 4;
const REED: u8 = 5;
const METAL: u8 = 6;
const METAL_HI: u8 = 7;
const METAL_LO: u8 = 8;
const WOOD: u8 = 9;
const WOOD_LO: u8 = 10;
const DUCK: u8 = 11;
const DUCK_LO: u8 = 12;
const BEAK: u8 = 13;
const INK: u8 = 14;
const WHITE: u8 = 15;
const WATER: u8 = 16;
const WATER_HI: u8 = 17;
const RED: u8 = 18;
const FROG: u8 = 19;
const FROG_HI: u8 = 20;
const FROG_LO: u8 = 21;
const STEEL: u8 = 22;
const OIL: u8 = 23;
const GOLD: u8 = 24;
const IRON: u8 = 25;
const IRON_HI: u8 = 26;
const SPARK: u8 = 27;
const GUN: u8 = 28;

const PALETTE: [(u8, [u8; 3]); 29] = [
    (SKY, [0x28, 0x30, 0x58]),
    (SKY2, [0x3c, 0x48, 0x78]),
    (SKY3, [0x5c, 0x5c, 0x8c]),
    (DUSK, [0xa8, 0x6c, 0x88]),
    (TOWN, [0x1c, 0x20, 0x38]),
    (REED, [0x2c, 0x50, 0x40]),
    (METAL, [0x70, 0x78, 0x88]),
    (METAL_HI, [0xa0, 0xa8, 0xb8]),
    (METAL_LO, [0x40, 0x48, 0x58]),
    (WOOD, [0xa8, 0x70, 0x38]),
    (WOOD_LO, [0x6a, 0x40, 0x20]),
    (DUCK, [0xff, 0xd8, 0x20]),
    (DUCK_LO, [0xe0, 0xa0, 0x00]),
    (BEAK, [0xff, 0x80, 0x20]),
    (INK, [0x14, 0x14, 0x20]),
    (WHITE, [0xff, 0xff, 0xff]),
    (WATER, [0x60, 0xc0, 0xff]),
    (WATER_HI, [0xc0, 0xec, 0xff]),
    (RED, [0xe0, 0x48, 0x48]),
    (FROG, [0x50, 0xa8, 0x68]),
    (FROG_HI, [0xa8, 0xe0, 0xb0]),
    (FROG_LO, [0x30, 0x58, 0x40]),
    (STEEL, [0x80, 0x88, 0x98]),
    (OIL, [0x30, 0x20, 0x30]),
    (GOLD, [0xff, 0xe0, 0x70]),
    (IRON, [0x6c, 0x6c, 0x80]),
    (IRON_HI, [0x9c, 0x9c, 0xb0]),
    (SPARK, [0xff, 0x90, 0x30]),
    (GUN, [0x30, 0x70, 0xd0]),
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

/// 机器青蛙：铁皮的，头上两根天线，肚子上有铆钉。
const FROG_ART: [&str; 16] = [
    "....r......r....",
    "....m......m....",
    "..gggg....gggg..",
    ".gwwkgg..ggwwkg.",
    ".gwwkggggggwwkg.",
    ".gggggggggggggg.",
    "gggmmmmmmmmmmggg",
    "gggggggggggggggg",
    "ggllllllllllllgg",
    "gglllbllllblllgg",
    ".gllllllllllllg.",
    "..gggggggggggg..",
    ".mmgg......ggmm.",
    "mmmg........gmmm",
    "mm............mm",
    "................",
];
const FROG_COLORS: [(char, u8); 7] = [('g', FROG), ('l', FROG_HI), ('b', FROG_LO), ('m', STEEL), ('w', WHITE), ('k', INK), ('r', RED)];

const BALLOON_ART: [&str; 20] = [
    "....rrrrrr......",
    "..rrrrrrrrrr....",
    ".rrwwrrrrrrrr...",
    ".rwwrrrrrrrrr...",
    "rrwrrrrrrrrrrr..",
    "rrrrrrrrrrrrrr..",
    "rrrrrrrrrrrrrr..",
    ".rrrrrrrrrrrr...",
    "..rrrrrrrrrr....",
    "....rrrrrr......",
    "......kk........",
    "......k.........",
    ".......k........",
    "......k.........",
    "...cccccccc.....",
    "...cCCCCCCc.....",
    "...cCccccCc.....",
    "...cCCCCCCc.....",
    "...cccccccc.....",
    "................",
];

const HEART_ART: [&str; 6] = [".rr.rr.", "rrrrrrr", "rrrrrrr", ".rrrrr.", "..rrr..", "...r..."];

/// 枪：普通、三叉、连发、大水球。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gun {
    Plain,
    Spread,
    Rapid,
    Big,
}

impl Gun {
    fn name(self) -> &'static str {
        match self {
            Gun::Plain => "普通",
            Gun::Spread => "三叉",
            Gun::Rapid => "连发",
            Gun::Big => "大水球",
        }
    }
    fn letter(self) -> &'static str {
        match self {
            Gun::Plain => "P",
            Gun::Spread => "S",
            Gun::Rapid => "R",
            Gun::Big => "B",
        }
    }
    /// 隔几帧打一发。
    fn cooldown(self) -> u32 {
        match self {
            Gun::Plain => 10,
            Gun::Spread => 14,
            Gun::Rapid => 5,
            Gun::Big => 20,
        }
    }
}

fn solid(v: u8) -> bool {
    matches!(v, FLOOR | CRATE)
}

/// 会动、受重力的一块。x、y 是左上角，单位 1/16 像素。和《鸭鸭快跑》的一样。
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
    fn blocked_below(&self, m: &TileMap, px: i32, py: i32) -> bool {
        let bottom = py + self.h;
        m.hits(px, py + 1, self.w, self.h, solid) || (bottom % T == 0 && m.hits(px, bottom, self.w, 1, |v| v == GRATE))
    }
    fn advance(&mut self, m: &TileMap) {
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
    }
}

/// 两块方框（左上角、宽、高，像素）有没有叠上。
fn hit(a: (i32, i32, i32, i32), b: (i32, i32, i32, i32)) -> bool {
    a.0 < b.0 + b.2 && b.0 < a.0 + a.2 && a.1 < b.1 + b.3 && b.1 < a.1 + a.3
}

/// 一发水：位置和速度都是 1/16 像素。
#[derive(Debug, Clone, Copy)]
pub struct Shot {
    pub x: i32,
    pub y: i32,
    pub vx: i32,
    pub vy: i32,
    pub big: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct Frog {
    pub body: Body,
    pub hp: i32,
    pub wait: u32,
    pub flash: u32,
}

#[derive(Debug, Clone, Copy)]
pub struct Boss {
    pub body: Body,
    pub hp: i32,
    pub timer: u32,
    pub flash: u32,
    /// 倒下以后过了几帧。0 是还在打。
    pub down: u32,
}

#[derive(Debug, Clone, Copy)]
struct Spark {
    x: i32,
    y: i32,
    vx: i32,
    vy: i32,
    life: u32,
    c: u8,
}

/// 气球（打破了掉箱子）和掉下来的箱子。
#[derive(Debug, Clone, Copy)]
pub struct Drop {
    pub body: Body,
    pub gun: Gun,
    pub balloon: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Title,
    Play,
    Over,
    Win,
}

fn march() -> Song {
    let lead = "D5 r D5 F5 A5:2 G5 F5 E5 r E5 G5 A5:2 F5 E5 D5 r D5 F5 A5 C6 A5 G5 F5:2 E5:2 D5:4 \
                F5 r F5 A5 C6:2 A5 G5 G5 r G5 A#5 A5:2 G5 F5 E5 F5 G5 A5 G5 F5 E5 C5 D5:8";
    let bass = "D3 D3 A2 A2 D3 D3 A2 A2 C3 C3 G2 G2 C3 C3 G2 G2 D3 D3 A2 A2 F2 F2 C3 C3 A2 A2 E3 E3 D3 A2 D3 r \
                F2 F2 C3 C3 F2 F2 C3 C3 G2 G2 D3 D3 G2 G2 D3 D3 A2 A2 E3 E3 A2 A2 C#3 C#3 D3 D3 A2 A2 D3:4";
    let drum = "C8 r C9 C9 C8 r C9 r ".repeat(8);
    Song::new(7, true, vec![
        Track::parse(Channel::Square1, 16, lead).unwrap(),
        Track::parse(Channel::Triangle, 40, bass).unwrap(),
        Track::parse(Channel::Noise, 7, &drum).unwrap(),
    ])
}

fn fanfare() -> Song {
    Song::new(7, false, vec![
        Track::parse(Channel::Square1, 28, "D5 F5 A5 D6:3 A5 D6:6").unwrap(),
        Track::parse(Channel::Triangle, 45, "D3:4 A2:4 D3:5").unwrap(),
    ])
}

/// 炸开的声音：一小段 WAV（8000 Hz、16 位、单声道），噪声越来越小。放在第五个声道，和音乐、音效一起响。
fn boom_wav() -> Vec<u8> {
    let rate = 8000u32;
    let n = rate as usize * 3 / 10;
    let mut seed = 0x1234_5678u32;
    let mut data = Vec::with_capacity(n * 2);
    for i in 0..n {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
        let noise = ((seed >> 16) as i32 & 0x7fff) - 0x4000;
        let fade = (n - i) as i32 * 1000 / n as i32;
        let s = (noise * fade / 1000 * 3 / 2).clamp(-32768, 32767) as i16;
        data.extend_from_slice(&s.to_le_bytes());
    }
    let mut w = Vec::with_capacity(44 + data.len());
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&16u32.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes());
    w.extend_from_slice(&rate.to_le_bytes());
    w.extend_from_slice(&(rate * 2).to_le_bytes());
    w.extend_from_slice(&2u16.to_le_bytes());
    w.extend_from_slice(&16u16.to_le_bytes());
    w.extend_from_slice(b"data");
    w.extend_from_slice(&(data.len() as u32).to_le_bytes());
    w.extend_from_slice(&data);
    w
}

/// 关卡：一整条铁地板，上面摆几处木箱和铁格子（从下面能跳上去）。
fn build_map() -> TileMap {
    let mut m = TileMap::new(WORLD_TILES, 10, T);
    for x in 0..WORLD_TILES {
        m.set(x, 8, FLOOR);
        m.set(x, 9, FLOOR);
    }
    // 木箱：（列，高几格）。
    for (x, h) in [(18, 1), (19, 1), (34, 2), (52, 1), (53, 2), (54, 1), (78, 1), (96, 2), (97, 2), (118, 1)] {
        for y in 0..h {
            m.set(x, 7 - y, CRATE);
        }
    }
    // 铁格子：（起列，止列，哪一行）。
    for (a, b, y) in [(24, 28, 5), (42, 46, 6), (62, 66, 5), (70, 73, 6), (86, 90, 5), (104, 108, 6), (124, 127, 6)] {
        for x in a..=b {
            m.set(x, y, GRATE);
        }
    }
    m
}

struct Art {
    tiles: Vec<Sprite>,
    duck: [Sprite; 3],
    frog: [Sprite; 2],
    boss: Sprite,
    balloon: Sprite,
    heart: Sprite,
}

impl Art {
    fn new() -> Art {
        let floor = Sprite::art(
            &[
                "hhhhhhhhhhhhhhhh",
                "hmmmmmmmmmmmmmml",
                "hmlmmmmmmmmmmlml",
                "hmmmmmmmmmmmmmml",
                "hmmmmmmmmmmmmmml",
                "hmmmmmmmmmmmmmml",
                "hmmmmmmmmmmmmmml",
                "hmmmmmmmmmmmmmml",
                "hmmmmmmmmmmmmmml",
                "hmmmmmmmmmmmmmml",
                "hmmmmmmmmmmmmmml",
                "hmmmmmmmmmmmmmml",
                "hmmmmmmmmmmmmmml",
                "hmlmmmmmmmmmmlml",
                "hmmmmmmmmmmmmmml",
                "llllllllllllllll",
            ],
            &[('h', METAL_HI), ('m', METAL), ('l', METAL_LO)],
        );
        let crate_ = Sprite::art(
            &[
                "dddddddddddddddd",
                "dwwwwwwwwwwwwwwd",
                "dwdwwwwwwwwwwdwd",
                "dwwdwwwwwwwwdwwd",
                "dwwwdwwwwwwdwwwd",
                "dwwwwdwwwwdwwwwd",
                "dwwwwwdwwdwwwwwd",
                "dwwwwwwddwwwwwwd",
                "dwwwwwwddwwwwwwd",
                "dwwwwwdwwdwwwwwd",
                "dwwwwdwwwwdwwwwd",
                "dwwwdwwwwwwdwwwd",
                "dwwdwwwwwwwwdwwd",
                "dwdwwwwwwwwwwdwd",
                "dwwwwwwwwwwwwwwd",
                "dddddddddddddddd",
            ],
            &[('w', WOOD), ('d', WOOD_LO)],
        );
        let grate = Sprite::art(
            &["hhhhhhhhhhhhhhhh", "lmlmlmlmlmlmlmlm", "llllllllllllllll", ".l............l.", ".l............l."],
            &[('h', METAL_HI), ('m', METAL), ('l', METAL_LO)],
        );
        let stand = Sprite::art(&DUCK_ART, &DUCK_COLORS);
        let mut walk = stand.clone();
        walk.px[14 * 16..].fill(0);
        for (x, y) in [(4, 14), (11, 14), (3, 15), (4, 15), (11, 15), (12, 15)] {
            walk.px[y * 16 + x] = BEAK;
        }
        // 蹲：上面 4 行去掉，整只往下挪 4 行，看起来矮一截。
        let mut crouch = Sprite { w: 16, h: 16, px: vec![0; 256] };
        crouch.px[4 * 16..].copy_from_slice(&stand.px[..12 * 16]);
        crouch.px[14 * 16..].copy_from_slice(&stand.px[14 * 16..]);
        let frog = Sprite::art(&FROG_ART, &FROG_COLORS);
        let mut leap = frog.clone();
        leap.px[12 * 16..].fill(0);
        for (x, y) in [(2, 12), (3, 12), (12, 12), (13, 12), (2, 13), (13, 13), (1, 14), (14, 14), (0, 15), (15, 15)] {
            leap.px[y * 16 + x] = STEEL;
        }
        let boss = frog.scaled(3).recolor(&[(FROG, IRON), (FROG_HI, IRON_HI), (FROG_LO, INK)]);
        Art {
            tiles: vec![Sprite::art(&[], &[]), floor, crate_, grate],
            duck: [stand, walk, crouch],
            frog: [frog, leap],
            boss,
            balloon: Sprite::art(&BALLOON_ART, &[('r', RED), ('w', WHITE), ('k', INK), ('c', WOOD_LO), ('C', WOOD)]),
            heart: Sprite::art(&HEART_ART, &[('r', RED)]),
        }
    }
}

pub struct Game {
    pub frame: Frame,
    pub keys: Keys,
    pub music: Music,
    art: Art,
    boom: Vec<u8>,
    pub mode: Mode,
    pub map: TileMap,
    pub cam: Camera,
    pub duck: Body,
    left: bool,
    crouch: bool,
    pub gun: Gun,
    pub hearts: u32,
    /// 被打中以后还有几帧不会再被打中。
    hurt: u32,
    cooldown: u32,
    pub shots: Vec<Shot>,
    pub frogs: Vec<Frog>,
    pub spits: Vec<Shot>,
    sparks: Vec<Spark>,
    pub drops: Vec<Drop>,
    pub boss: Option<Boss>,
    pub score: u32,
    spawn: u32,
    balloon_in: u32,
    rng: u32,
    timer: u32,
    tick: u32,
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
            boom: boom_wav(),
            mode: Mode::Title,
            map: build_map(),
            cam: Camera::default(),
            duck: Body::default(),
            left: false,
            crouch: false,
            gun: Gun::Plain,
            hearts: 3,
            hurt: 0,
            cooldown: 0,
            shots: Vec::new(),
            frogs: Vec::new(),
            spits: Vec::new(),
            sparks: Vec::new(),
            drops: Vec::new(),
            boss: None,
            score: 0,
            spawn: 0,
            balloon_in: 0,
            rng: 0,
            timer: 0,
            tick: 0,
        };
        g.reset();
        g
    }
}

impl Game {
    /// 回到关卡开头。随机数也从同一个数开始：同样的按键，每次跑出来一样。
    fn reset(&mut self) {
        self.duck = Body::at(40, 112, 10, 13);
        self.cam = Camera::default();
        self.left = false;
        self.gun = Gun::Plain;
        self.hearts = 3;
        self.hurt = 0;
        self.shots.clear();
        self.frogs.clear();
        self.spits.clear();
        self.sparks.clear();
        self.drops.clear();
        self.boss = None;
        self.score = 0;
        self.spawn = 90;
        self.balloon_in = 240;
        self.rng = 0x2468_ace1;
    }

    fn rand(&mut self, n: u32) -> u32 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 17;
        self.rng ^= self.rng << 5;
        self.rng % n.max(1)
    }

    /// 走一帧：按键已经读进 `keys`。
    pub fn step(&mut self) {
        self.tick += 1;
        match self.mode {
            Mode::Title => {
                if self.keys.pressed(key::START) || self.keys.pressed(key::A) {
                    self.reset();
                    self.mode = Mode::Play;
                    self.music.play(march());
                }
            }
            Mode::Play => self.play(),
            Mode::Over | Mode::Win => {
                self.timer += 1;
                self.move_sparks();
                if self.timer > 60 && (self.keys.pressed(key::START) || self.keys.pressed(key::A)) {
                    self.mode = Mode::Title;
                    self.music.stop();
                }
            }
        }
        self.music.tick();
        self.draw();
    }

    fn play(&mut self) {
        self.move_duck();
        self.fire();
        self.spawn_things();
        self.move_shots();
        self.move_frogs();
        self.move_boss();
        self.move_drops();
        self.move_spits();
        self.move_sparks();
        self.hurt = self.hurt.saturating_sub(1);
        if self.hearts == 0 {
            self.mode = Mode::Over;
            self.timer = 0;
            self.music.play(Song::new(8, false, vec![Track::parse(Channel::Square1, 28, "A4 G4 F4 E4 D4:4").unwrap()]));
        }
    }

    fn move_duck(&mut self) {
        let k = self.keys;
        let dir = k.held(key::RIGHT) as i32 - k.held(key::LEFT) as i32;
        // 在地上按下是蹲：不走，矮一截，子弹贴着地。
        self.crouch = self.duck.ground && k.held(key::DOWN) && dir == 0;
        self.duck.vx = if self.crouch { 0 } else { dir * 20 };
        if dir != 0 {
            self.left = dir < 0;
        }
        if k.pressed(key::B) && self.duck.ground {
            self.duck.vy = -88;
            self.music.sfx(Channel::Square2, 660, 60, 25);
        }
        if !k.held(key::B) && self.duck.vy < -30 {
            self.duck.vy = -30;
        }
        self.duck.advance(&self.map);
        // 画面只往右走：鸭子不能退出左边。
        let (dx, _) = self.duck.px();
        if dx < self.cam.x {
            self.duck.x = self.cam.x * SUB;
        }
        let (dx, dy) = self.duck.px();
        let old = self.cam.x;
        let (ww, wh) = self.map.px_size();
        self.cam.follow(dx + 5, dy, ww, wh);
        self.cam.x = self.cam.x.max(old);
    }

    /// 这一帧水枪朝哪：(dx, dy)，各是 -1、0、1。
    pub fn aim(&self) -> (i32, i32) {
        let k = self.keys;
        let face = if self.left { -1 } else { 1 };
        let dir = k.held(key::RIGHT) as i32 - k.held(key::LEFT) as i32;
        if k.held(key::UP) {
            (dir, -1)
        } else if k.held(key::DOWN) && !self.duck.ground && dir != 0 {
            (dir, 1)
        } else {
            (face, 0)
        }
    }

    /// 枪口在哪（像素）。
    fn muzzle(&self, a: (i32, i32)) -> (i32, i32) {
        let (dx, dy) = self.duck.px();
        let cy = dy + if self.crouch { 8 } else { 5 };
        (dx + 5 + a.0 * 9, cy + a.1 * 9)
    }

    fn fire(&mut self) {
        self.cooldown = self.cooldown.saturating_sub(1);
        if !self.keys.held(key::A) || self.cooldown > 0 {
            return;
        }
        self.cooldown = self.gun.cooldown();
        let a = self.aim();
        let (mx, my) = self.muzzle(a);
        // 斜着打的速度按 0.7 算，八个方向一样快。
        let speed = 64;
        let (vx, vy) = if a.0 != 0 && a.1 != 0 { (a.0 * speed * 7 / 10, a.1 * speed * 7 / 10) } else { (a.0 * speed, a.1 * speed) };
        let add = |vx: i32, vy: i32, big: bool, shots: &mut Vec<Shot>| {
            if shots.len() < MAX_SHOTS {
                shots.push(Shot { x: mx * SUB, y: my * SUB, vx, vy, big });
            }
        };
        match self.gun {
            Gun::Spread => {
                // 往两边各偏一点：横着打时上下偏，竖着打时左右偏。
                let (px, py) = (-vy / 4, vx / 4);
                for s in [-1, 0, 1] {
                    add(vx + px * s, vy + py * s, false, &mut self.shots);
                }
            }
            Gun::Big => add(vx * 3 / 4, vy * 3 / 4, true, &mut self.shots),
            _ => add(vx, vy, false, &mut self.shots),
        }
        let hz = if self.gun == Gun::Big { 700 } else { 1800 };
        self.music.sfx(Channel::Square2, hz, 30, 18);
    }

    fn spawn_things(&mut self) {
        let (ww, _) = self.map.px_size();
        let arena = self.cam.x >= ww - W as i32;
        if arena && self.boss.is_none() {
            let x = ww - 60;
            self.boss = Some(Boss { body: Body::at(x, 60, 40, 36), hp: 50, timer: 0, flash: 0, down: 0 });
        }
        if self.boss.is_some() {
            return;
        }
        self.spawn = self.spawn.saturating_sub(1);
        if self.spawn == 0 && self.frogs.len() < MAX_FROGS {
            // 越往右出得越快。
            let progress = (self.cam.x * 40 / ww) as u32;
            self.spawn = 40 + self.rand(60) - progress.min(30);
            let from_left = self.rand(3) == 0;
            let x = if from_left { self.cam.x - 14 } else { self.cam.x + W as i32 - 2 };
            let wait = 20 + self.rand(40);
            let mut body = Body::at(x, 40, 14, 12);
            body.vx = if from_left { 16 } else { -16 };
            self.frogs.push(Frog { body, hp: 2, wait, flash: 0 });
        }
        self.balloon_in = self.balloon_in.saturating_sub(1);
        if self.balloon_in == 0 {
            self.balloon_in = 420 + self.rand(200);
            let gun = [Gun::Spread, Gun::Rapid, Gun::Big][self.rand(3) as usize];
            let body = Body::at(self.cam.x + W as i32, 24, 14, 18);
            self.drops.push(Drop { body, gun, balloon: true });
        }
    }

    fn splash(&mut self, x: i32, y: i32, n: u32, colors: [u8; 2]) {
        for i in 0..n {
            if self.sparks.len() >= MAX_SPARKS {
                break;
            }
            let (vx, vy) = (self.rand(49) as i32 - 24, self.rand(40) as i32 - 32);
            let life = 10 + self.rand(14);
            self.sparks.push(Spark { x: x * SUB, y: y * SUB, vx, vy, life, c: colors[(i % 2) as usize] });
        }
    }

    fn move_shots(&mut self) {
        let mut i = 0;
        while i < self.shots.len() {
            let s = &mut self.shots[i];
            s.x += s.vx;
            s.y += s.vy;
            let (x, y) = (s.x / SUB, s.y / SUB);
            let size = if s.big { 8 } else { 3 };
            let (big, gone) = (s.big, !self.cam.sees(x, y, size, size) || self.map.hits(x, y, size, size, solid));
            let mut used = gone;
            let r = (x, y, size, size);
            for f in &mut self.frogs {
                let (fx, fy) = f.body.px();
                if !used && f.hp > 0 && hit(r, (fx, fy, 14, 12)) {
                    f.hp -= if big { 3 } else { 1 };
                    f.flash = 4;
                    used = !big;
                }
            }
            if let Some(b) = &mut self.boss {
                let (bx, by) = b.body.px();
                if !used && b.down == 0 && hit(r, (bx, by, 40, 36)) {
                    b.hp -= if big { 3 } else { 1 };
                    b.flash = 4;
                    used = true;
                }
            }
            let mut popped = None;
            for (j, d) in self.drops.iter().enumerate() {
                let (ddx, ddy) = d.body.px();
                if !used && d.balloon && hit(r, (ddx, ddy, 14, 10)) {
                    popped = Some(j);
                    used = true;
                }
            }
            if let Some(j) = popped {
                // 气球破了：箱子掉下来。
                self.drops[j].balloon = false;
                self.drops[j].body.y += 14 * SUB;
                self.drops[j].body.h = 6;
                self.music.sfx(Channel::Noise, 5000, 60, 30);
            }
            if used {
                self.shots.swap_remove(i);
                if !gone || self.map.hits(x, y, size, size, solid) {
                    self.splash(x, y, 4, [WATER, WATER_HI]);
                }
            } else {
                i += 1;
            }
        }
    }

    fn move_frogs(&mut self) {
        let (dx, dy) = self.duck.px();
        let mut i = 0;
        while i < self.frogs.len() {
            let mut f = self.frogs[i];
            f.flash = f.flash.saturating_sub(1);
            if f.hp <= 0 {
                let (fx, fy) = f.body.px();
                self.frogs.swap_remove(i);
                self.score += 100;
                self.splash(fx + 7, fy + 6, 10, [SPARK, STEEL]);
                tone_wav(&self.boom);
                continue;
            }
            if f.body.ground {
                f.body.vx = 0;
                f.wait = f.wait.saturating_sub(1);
                if f.wait == 0 {
                    // 朝鸭子跳。
                    let toward = if dx < f.body.px().0 { -1 } else { 1 };
                    f.body.vx = toward * (10 + self.rand(10) as i32);
                    f.body.vy = -60 - self.rand(24) as i32;
                    f.wait = 30 + self.rand(40);
                }
            }
            f.body.advance(&self.map);
            let (fx, fy) = f.body.px();
            if self.hurt == 0 && hit((dx + 1, dy + if self.crouch { 5 } else { 1 }, 8, 11), (fx + 1, fy + 2, 12, 10)) {
                self.ouch();
            }
            let far = fx < self.cam.x - 48 || fx > self.cam.x + W as i32 + 48;
            if far {
                self.frogs.swap_remove(i);
            } else {
                self.frogs[i] = f;
                i += 1;
            }
        }
    }

    fn ouch(&mut self) {
        self.hearts = self.hearts.saturating_sub(1);
        self.hurt = 90;
        self.music.sfx(Channel::Square2, 196, 250, 40);
    }

    fn move_boss(&mut self) {
        let Some(mut b) = self.boss else { return };
        b.flash = b.flash.saturating_sub(1);
        if b.down > 0 {
            b.down += 1;
            if b.down % 8 == 0 {
                let (bx, by) = b.body.px();
                let (ox, oy) = (self.rand(40) as i32, self.rand(36) as i32);
                self.splash(bx + ox, by + oy, 8, [SPARK, GOLD]);
                tone_wav(&self.boom);
            }
            if b.down > 120 {
                self.mode = Mode::Win;
                self.timer = 0;
                self.music.play(fanfare());
            }
            self.boss = Some(b);
            return;
        }
        if b.hp <= 0 {
            b.down = 1;
            self.score += 5000;
            self.frogs.clear();
            self.spits.clear();
            self.boss = Some(b);
            return;
        }
        b.timer += 1;
        let (dx, dy) = self.duck.px();
        let (bx, by) = b.body.px();
        if b.body.ground {
            b.body.vx = 0;
            if b.timer % 110 == 0 {
                b.body.vy = -80;
                b.body.vx = if dx < bx { -14 } else { 14 };
            }
        }
        // 吐三团油，朝鸭子那边散开。
        if b.timer % 70 == 35 {
            let toward = if dx < bx { -1 } else { 1 };
            for vy in [-24, -8, 8] {
                if self.spits.len() < MAX_SPITS {
                    self.spits.push(Shot { x: (bx + 20 + toward * 18) * SUB, y: (by + 12) * SUB, vx: toward * 36, vy, big: false });
                }
            }
            self.music.sfx(Channel::Noise, 300, 120, 35);
        }
        b.body.advance(&self.map);
        // 不出画面。
        let (ww, _) = self.map.px_size();
        b.body.x = b.body.x.clamp((ww - W as i32) * SUB, (ww - 44) * SUB);
        let (bx, by) = b.body.px();
        if self.hurt == 0 && hit((dx + 1, dy + 1, 8, 11), (bx + 2, by + 4, 36, 32)) {
            self.ouch();
        }
        self.boss = Some(b);
    }

    fn move_drops(&mut self) {
        let (dx, dy) = self.duck.px();
        let mut i = 0;
        while i < self.drops.len() {
            let d = &mut self.drops[i];
            if d.balloon {
                d.body.x -= 8;
                d.body.y = (24 + [0, 1, 2, 2, 1, 0, -1, -2, -2, -1][(self.tick / 8 % 10) as usize]) * SUB;
            } else {
                d.body.advance(&self.map);
            }
            let (x, y) = d.body.px();
            if !d.balloon && hit((dx, dy, 10, 13), (x, y, 14, 6)) {
                self.gun = d.gun;
                self.drops.swap_remove(i);
                self.music.sfx(Channel::Square2, 1320, 150, 35);
                continue;
            }
            if x < self.cam.x - 32 {
                self.drops.swap_remove(i);
                continue;
            }
            i += 1;
        }
    }

    fn move_spits(&mut self) {
        let (dx, dy) = self.duck.px();
        let mut i = 0;
        while i < self.spits.len() {
            let s = &mut self.spits[i];
            s.x += s.vx;
            s.y += s.vy;
            s.vy += 1;
            let (x, y) = (s.x / SUB, s.y / SUB);
            if self.hurt == 0 && hit((dx + 1, dy + 2, 8, 10), (x, y, 5, 5)) {
                self.spits.swap_remove(i);
                self.ouch();
                continue;
            }
            if !self.cam.sees(x, y, 5, 5) || self.map.hits(x, y, 5, 5, solid) {
                self.spits.swap_remove(i);
                continue;
            }
            i += 1;
        }
    }

    fn move_sparks(&mut self) {
        self.sparks.retain_mut(|s| {
            s.x += s.vx;
            s.y += s.vy;
            s.vy += 3;
            s.life = s.life.saturating_sub(1);
            s.life > 0
        });
    }

    fn draw(&mut self) {
        let a = self.aim();
        let (mx, my) = self.muzzle(a);
        let f = &mut self.frame;
        let cam = self.cam;
        // 天：几条横带，下面是傍晚的颜色。
        for (y0, c) in [(0, SKY), (40, SKY2), (70, SKY3), (92, DUSK)] {
            f.rect(0, y0, W as i32, H as i32 - y0, c);
        }
        // 远处的楼：走得比地面慢。
        let off = cam.x / 4;
        for n in off / 28..off / 28 + 10 {
            let h = 20 + (n * 37).rem_euclid(5) * 8;
            f.rect(n * 28 - off + n % 2 * 6, 112 - h, 22, h, TOWN);
        }
        for sx in 0..W as i32 {
            let t = (sx + cam.x / 2).rem_euclid(9);
            let h = [6, 9, 4, 11, 7, 5, 10, 3, 8][t as usize];
            f.rect(sx, 128 - h, 1, h, REED);
        }
        self.map.draw(f, &self.art.tiles, &cam);
        for d in &self.drops {
            let (x, y) = d.body.px();
            let (sx, sy) = cam.to_screen(x, y);
            if d.balloon {
                f.blit(&self.art.balloon, sx - 1, sy, false);
            } else {
                f.rect(sx, sy - 6, 14, 12, WOOD_LO);
                f.rect(sx + 1, sy - 5, 12, 10, GOLD);
                f.text(&FONT, sx + 4, sy - 6, d.gun.letter(), INK);
            }
        }
        let leap = |b: &Body| if b.ground { 0 } else { 1 };
        let (dx, _) = self.duck.px();
        for fr in &self.frogs {
            let (x, y) = fr.body.px();
            let spr = if fr.flash > 0 { self.art.frog[leap(&fr.body)].recolor(&[(FROG, WHITE), (FROG_HI, WHITE)]) } else { self.art.frog[leap(&fr.body)].clone() };
            f.blit(&spr, x - 1 - cam.x, y - 4 - cam.y, dx > x);
        }
        if let Some(b) = &self.boss {
            let (x, y) = b.body.px();
            if b.down == 0 || b.down % 6 < 3 {
                let spr = if b.flash > 0 { self.art.boss.recolor(&[(IRON, WHITE)]) } else { self.art.boss.clone() };
                f.blit(&spr, x - 4 - cam.x, y - 12 - cam.y, dx > x);
            }
        }
        let (dx, dy) = self.duck.px();
        if self.mode != Mode::Title && (self.hurt == 0 || self.tick % 6 < 3) {
            let pose = if self.crouch {
                2
            } else if self.duck.vx != 0 && self.duck.ground {
                (self.tick / 6 % 2) as usize
            } else {
                0
            };
            f.blit(&self.art.duck[pose], dx - 3 - cam.x, dy - 3 - cam.y, self.left);
            // 水枪：从身子往枪口画一截粗线。
            let (cx, cy) = (dx + 5, my - a.1 * 9);
            for t in 2..=9 {
                let (gx, gy) = (cx + a.0 * t - cam.x, cy + a.1 * t - cam.y);
                f.rect(gx - 1, gy - 1, 3, 3, GUN);
            }
            f.rect(mx - cam.x - 1, my - cam.y - 1, 3, 3, WATER_HI);
        }
        for s in &self.shots {
            let (x, y) = cam.to_screen(s.x / SUB, s.y / SUB);
            if s.big {
                f.rect(x + 1, y, 6, 8, WATER);
                f.rect(x, y + 1, 8, 6, WATER);
                f.rect(x + 2, y + 2, 2, 2, WATER_HI);
            } else {
                f.rect(x, y, 3, 3, WATER);
                f.set(x, y, WATER_HI);
            }
        }
        for s in &self.spits {
            let (x, y) = cam.to_screen(s.x / SUB, s.y / SUB);
            f.rect(x, y, 5, 5, OIL);
            f.rect(x + 1, y + 1, 2, 2, SPARK);
        }
        for s in &self.sparks {
            let (x, y) = cam.to_screen(s.x / SUB, s.y / SUB);
            f.rect(x, y, 2, 2, s.c);
        }
        self.draw_text();
    }

    fn draw_text(&mut self) {
        let f = &mut self.frame;
        if self.mode == Mode::Title {
            let big = FONT.sprite("鸭鸭水枪队", GOLD).scaled(2);
            let edge = big.recolor(&[(GOLD, INK)]);
            let tx = (W as i32 - big.w) / 2;
            for (ox, oy) in [(-2, 0), (2, 0), (0, -2), (0, 2), (2, 2)] {
                f.blit(&edge, tx + ox, 18 + oy, false);
            }
            f.blit(&big, tx, 18, false);
            f.blit(&self.art.duck[0].scaled(3), 40, 66, false);
            f.blit(&self.art.frog[0].scaled(2), 160, 82, true);
            for (y, s) in [(50, "A 打水枪  B 跳"), (118, "上：往上打  下：蹲下")] {
                f.text_outlined(&FONT, (W as i32 - FONT.width(s)) / 2, y, s, WHITE, INK);
            }
            if (self.tick / 30).is_multiple_of(2) {
                let s = "按 START 开始";
                f.text_outlined(&FONT, (W as i32 - FONT.width(s)) / 2, 140, s, WHITE, INK);
            }
            return;
        }
        for i in 0..3 {
            let spr = if i < self.hearts as i32 { self.art.heart.clone() } else { self.art.heart.recolor(&[(RED, INK)]) };
            f.blit(&spr, 4 + i * 9, 4, false);
        }
        f.text_outlined(&FONT, 34, 1, &format!("枪：{}", self.gun.name()), WHITE, INK);
        let s = format!("{:06}", self.score);
        f.text_outlined(&FONT, W as i32 - 4 - FONT.width(&s), 1, &s, GOLD, INK);
        if let Some(b) = &self.boss {
            if b.down == 0 {
                f.text_outlined(&FONT, 4, 15, "大铁蛙", WHITE, INK);
                f.rect(42, 18, 100, 6, INK);
                f.rect(42, 18, b.hp.max(0) * 2, 6, RED);
            }
        }
        let msg = match self.mode {
            Mode::Over => "打输了，按 START 再来".to_string(),
            Mode::Win => format!("水枪队赢了！{} 分", self.score),
            _ => String::new(),
        };
        if !msg.is_empty() {
            f.text_outlined(&FONT, (W as i32 - FONT.width(&msg)) / 2, 64, &msg, GOLD, INK);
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
    fn boom_is_a_short_16_bit_wav() {
        let w = boom_wav();
        assert_eq!(&w[..4], b"RIFF");
        assert_eq!(u16::from_le_bytes([w[34], w[35]]), 16);
        assert!(tone_wav(&w));
    }

    #[test]
    fn aims_eight_ways_and_shots_fly_that_way() {
        let mut g = Game::default();
        run(&mut g, 1, key::START);
        run(&mut g, 10, 0);
        g.keys.set(key::UP);
        assert_eq!(g.aim(), (0, -1));
        g.keys.set(key::UP | key::RIGHT);
        assert_eq!(g.aim(), (1, -1));
        g.keys.set(0);
        assert_eq!(g.aim(), (1, 0));
        run(&mut g, 1, key::A | key::UP | key::LEFT);
        let s = g.shots[0];
        assert!(s.vx < 0 && s.vy < 0, "{s:?}");
        // 按住 A：普通枪 10 帧一发。
        g.shots.clear();
        g.left = false;
        run(&mut g, 30, key::A);
        assert_eq!(g.shots.len(), 3);
    }

    #[test]
    fn frogs_come_from_both_sides_and_water_knocks_them_out() {
        let mut g = Game::default();
        run(&mut g, 1, key::START);
        let mut sides = (false, false);
        for _ in 0..1200 {
            g.keys.set(key::A | if g.tick % 240 < 120 { key::RIGHT } else { key::LEFT });
            g.step();
            for f in &g.frogs {
                let x = f.body.px().0;
                sides.0 |= x < g.cam.x + 20;
                sides.1 |= x > g.cam.x + 200;
            }
            if g.mode != Mode::Play {
                break;
            }
        }
        assert!(sides.0 && sides.1, "两边都来了");
        assert!(g.score >= 300, "打倒了几只：{}", g.score);
    }

    #[test]
    fn a_crate_from_a_balloon_changes_the_gun() {
        let mut g = Game::default();
        run(&mut g, 1, key::START);
        g.drops.push(Drop { body: Body::at(60, 100, 14, 6), gun: Gun::Spread, balloon: false });
        run(&mut g, 30, key::RIGHT);
        assert_eq!(g.gun, Gun::Spread);
        g.shots.clear();
        g.cooldown = 0;
        run(&mut g, 1, key::A);
        assert_eq!(g.shots.len(), 3);
    }

    #[test]
    fn the_boss_waits_at_the_end_and_goes_down() {
        let mut g = Game::default();
        run(&mut g, 1, key::START);
        let (ww, _) = g.map.px_size();
        g.duck = Body::at(ww - 80, 100, 10, 13);
        run(&mut g, 30, 0);
        assert!(g.boss.is_some());
        g.boss.as_mut().unwrap().hp = 0;
        g.hearts = 3;
        run(&mut g, 130, 0);
        assert_eq!(g.mode, Mode::Win);
    }
}
