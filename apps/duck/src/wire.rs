//! 和 MCU 固件约定的帧内容（系统只管收发，见 crates/qbridge/src/frame.rs）。仿真那一头是 sim/vibeduck/mcu.py。
//!
//! 关节的顺序是策略的顺序（左腿 5、脖子和头 4、右腿 5），第 15 个是嘴。角度是弧度。
//! 舵机号和正负方向由 MCU 固件换算。
//!
//! - MCU → app，传感器，类型 1：序号 u32、时间 微秒 u32、角度 15×f32、角速度 15×f32（弧度/秒）、
//!   加速度 3×f32（比力，米/秒²，站着是 +9.8 朝上）、角速度计 3×f32（弧度/秒）、标记 u8（1：舵机在用力）。
//!   都在躯干坐标里。多字节的数都是小端。标记的第 2 位（2）：MCU 嫌舵机太热，让它们放松了。
//! - app → MCU，目标，类型 2：模式 u8（0 放松，1 用力）、目标角度 15×f32。
//!   MCU 收到第一个目标之后 500 毫秒没有新的，就让舵机放松。
//! - app → MCU，中位校准，类型 3：关节 u8。MCU 只在舵机放松时做：给那个舵机发飞特的 0x0B 指令，
//!   舵机把现在的位置记成中位（2048），存进它自己的 EEPROM。人先把关节扳到机械中位。
//! - MCU → app，校准的结果，类型 4：关节 u8、结果 u8（1 好了；0 没做成：舵机在用力，或者它没回话、读数不在中位）。
//! - MCU → app，舵机的体况，类型 5，每秒一帧：温度 15×u8（°C）、电压 15×u8（0.1 伏）、错误 15×u8（舵机回话里的错误字节）。
//!   这一秒没回话的舵机三项都是 0。舵机的电压就是电池的电压。
//! - app → MCU，舵机工具，类型 6：操作 u8，后面是参数（[`Tool`]）。照 XGO 的舵机工具（xgoduck_runtime_arduino 的 scs_bus.h）
//!   和飞特 STS 的寄存器表。写 EEPROM 的都先写 55 号（锁）= 0，写完写回 1。只有「这次开机的增益」不要舵机放松。
//!   - 1 查总线：没有参数。MCU 挨个 ping 0–253 号，六个一个周期；回了话的再读型号（3–4 号）、电压和温度（62–63 号）。
//!   - 2 改号：原来的号 u8、新号 u8。写 5 号寄存器（EEPROM），再 ping 新号。
//!   - 3 增益：关节 u8、KP u8、KD u8、存不存 u8。写 50、51 号（RAM，XGO 用来改正在用的增益），这次开机有效，
//!     MCU 记着，每次用力前再写一遍。存（1）的话也写 21、22 号（EEPROM），断电也在。
//!   - 4 保护：开 u8、保护电流 u16（毫安，0 是不改）。写 19 号（卸载条件：开是 0x0D，电压、过热、过流都卸力；关是 0x04，只管过热）
//!     和 28–29 号（保护电流，一格 6.5 毫安）。15 个舵机挨个写，读回来对。
//! - MCU → app，舵机工具的结果，类型 7：操作 u8、结果 u8（1 做成了，0 没做成），后面是这个操作的内容（[`Done`]）。
//!   - 1 查总线：个数 u8，每个是 号 u8、型号 u16、电压 u8（0.1 伏）、温度 u8（°C）。没做成（舵机在用力）个数是 0。
//!   - 2 改号：原来的号、新号。做成了是新号回了话。
//!   - 3 增益：关节、KP、KD（从 50、51 号读回来的）、存了没有。
//!   - 4 保护：开、没写成的关节 u16（一位一个）。
//! - MCU → app，测距，类型 8，每个测距测完一次一帧（约 50 毫秒）：哪个 u8（0 前、1 后）、距离 u16（毫米）、状态 u8、
//!   回光 u16（9.7 定点，MCPS）。前面是 VL53L1X（TOF400C），朝前下方斜 30°；后面是 VL6180X（TOF050C），朝后下方斜 60°。
//!   状态 MCU 统一成：0 量到了，1 没量到东西（太远、没回光），2 太近，3 芯片出错。没接的那个不发。
//! - app → MCU，后面测距的串扰补偿，类型 9：哪个 u8（只收 1）、u16（9.7 定点，MCPS）。光学盖片反回来的光，
//!   MCU 写进 VL6180X 的 SYSRANGE__CROSSTALK_COMPENSATION_RATE。

pub const JOINTS: usize = 15;
pub const MOUTH: usize = 14;
/// 每个关节的舵机号，和 firmware/qduck/duck.cpp 的 `IDS` 一样。人对着 XGO 的图说的是舵机号。
pub const SERVO_IDS: [u8; JOINTS] = [10, 11, 12, 13, 14, 30, 31, 32, 33, 20, 21, 22, 23, 24, 34];
const SENSOR_LEN: usize = 1 + 4 + 4 + 4 * (JOINTS * 2 + 6) + 1;

#[derive(Debug, Clone, PartialEq)]
pub struct Sensor {
    pub seq: u32,
    pub t_us: u32,
    pub q: [f32; JOINTS],
    pub dq: [f32; JOINTS],
    pub acc: [f32; 3],
    pub gyro: [f32; 3],
    pub on: bool,
    /// MCU 嫌舵机太热，让它们放松了。
    pub hot: bool,
}

impl Sensor {
    pub fn parse(b: &[u8]) -> Option<Sensor> {
        if b.len() != SENSOR_LEN || b[0] != 1 {
            return None;
        }
        let u32_at = |i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
        let mut f = (9..SENSOR_LEN - 1).step_by(4).map(|i| f32::from_bits(u32_at(i)));
        let mut take = |out: &mut [f32]| out.iter_mut().for_each(|v| *v = f.next().unwrap_or(f32::NAN));
        let mut s = Sensor { seq: u32_at(1), t_us: u32_at(5), q: [0.0; JOINTS], dq: [0.0; JOINTS], acc: [0.0; 3], gyro: [0.0; 3], on: b[SENSOR_LEN - 1] & 1 == 1, hot: b[SENSOR_LEN - 1] & 2 == 2 };
        take(&mut s.q);
        take(&mut s.dq);
        take(&mut s.acc);
        take(&mut s.gyro);
        let ok = s.q.iter().chain(&s.dq).chain(&s.acc).chain(&s.gyro).all(|v| v.is_finite());
        ok.then_some(s)
    }

    /// 测试用：MCU 那头怎么拼。
    #[cfg(test)]
    pub fn encode(&self) -> Vec<u8> {
        let mut out = vec![1];
        out.extend(self.seq.to_le_bytes());
        out.extend(self.t_us.to_le_bytes());
        for v in self.q.iter().chain(&self.dq).chain(&self.acc).chain(&self.gyro) {
            out.extend(v.to_le_bytes());
        }
        out.push(self.on as u8 | (self.hot as u8) << 1);
        out
    }
}

/// 哪个测距。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Side {
    Front = 0,
    Back = 1,
}

impl Side {
    pub fn name(self) -> &'static str {
        match self {
            Side::Front => "前面",
            Side::Back => "后面",
        }
    }
}

/// 一帧测距（类型 8）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Range {
    pub side: Side,
    pub mm: u16,
    pub status: u8,
    /// 回光，9.7 定点 MCPS。
    pub rate: u16,
}

/// 测距看到的。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Ground {
    /// 量到了，几毫米。太近算 0。
    At(u16),
    /// 没量到东西：前面太远，或者没回光。
    Nothing,
    /// 芯片自己出错。
    Broken,
}

impl Range {
    pub fn parse(b: &[u8]) -> Option<Range> {
        let side = match b.get(1) {
            Some(0) => Side::Front,
            Some(1) => Side::Back,
            _ => return None,
        };
        (b.len() == 7 && b[0] == 8).then(|| Range { side, mm: u16::from_le_bytes([b[2], b[3]]), status: b[4], rate: u16::from_le_bytes([b[5], b[6]]) })
    }

    pub fn ground(&self) -> Ground {
        match self.status {
            0 => Ground::At(self.mm),
            1 => Ground::Nothing,
            2 => Ground::At(0),
            _ => Ground::Broken,
        }
    }

    /// 回光（MCPS）。
    pub fn mcps(&self) -> f32 {
        self.rate as f32 / 128.0
    }
}

/// 后面测距的串扰补偿（类型 9）：MCPS。
pub fn xtalk(mcps: f32) -> Vec<u8> {
    let v = (mcps.clamp(0.0, 511.0) * 128.0).round() as u16;
    vec![9, Side::Back as u8, v as u8, (v >> 8) as u8]
}

/// 一个目标帧。`on` 是 false 时舵机放松，角度不管。
pub fn target(on: bool, q: &[f32; JOINTS]) -> Vec<u8> {
    let mut out = vec![2, on as u8];
    for v in q {
        out.extend(v.to_le_bytes());
    }
    out
}

/// 中位校准一个关节。
pub fn center(joint: usize) -> Vec<u8> {
    vec![3, joint as u8]
}

/// 校准的结果：(关节, 好了没有)。
pub fn centered(b: &[u8]) -> Option<(usize, bool)> {
    (b.len() == 3 && b[0] == 4 && (b[1] as usize) < JOINTS).then(|| (b[1] as usize, b[2] == 1))
}

/// 舵机工具：要 MCU 做的一件事。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Tool {
    Scan,
    SetId { from: u8, to: u8 },
    Gain { joint: usize, kp: u8, kd: u8, save: bool },
    Protect { on: bool, ma: u16 },
}

impl Tool {
    pub fn encode(&self) -> Vec<u8> {
        match *self {
            Tool::Scan => vec![6, 1],
            Tool::SetId { from, to } => vec![6, 2, from, to],
            Tool::Gain { joint, kp, kd, save } => vec![6, 3, joint as u8, kp, kd, save as u8],
            Tool::Protect { on, ma } => vec![6, 4, on as u8, ma as u8, (ma >> 8) as u8],
        }
    }

    /// 结果是不是这件事的。
    pub fn op(&self) -> u8 {
        self.encode()[1]
    }
}

/// 查总线时回了话的一个舵机。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Found {
    pub id: u8,
    pub model: u16,
    pub volt_dv: u8,
    pub temp_c: u8,
}

/// 舵机工具的结果。
#[derive(Debug, Clone, PartialEq)]
pub enum Done {
    Scan(Option<Vec<Found>>),
    SetId { from: u8, to: u8, ok: bool },
    Gain { joint: usize, kp: u8, kd: u8, save: bool, ok: bool },
    Protect { on: bool, ok: bool, missing: u16 },
}

impl Done {
    pub fn op(&self) -> u8 {
        match self {
            Done::Scan(_) => 1,
            Done::SetId { .. } => 2,
            Done::Gain { .. } => 3,
            Done::Protect { .. } => 4,
        }
    }

    pub fn parse(b: &[u8]) -> Option<Done> {
        if b.len() < 3 || b[0] != 7 {
            return None;
        }
        let ok = b[2] == 1;
        match (b[1], &b[3..]) {
            (1, [n, rest @ ..]) if rest.len() == *n as usize * 5 => Some(Done::Scan(ok.then(|| {
                rest.chunks(5).map(|c| Found { id: c[0], model: u16::from_le_bytes([c[1], c[2]]), volt_dv: c[3], temp_c: c[4] }).collect()
            }))),
            (2, [from, to]) => Some(Done::SetId { from: *from, to: *to, ok }),
            (3, [joint, kp, kd, save]) if (*joint as usize) < JOINTS => Some(Done::Gain { joint: *joint as usize, kp: *kp, kd: *kd, save: *save == 1, ok }),
            (4, [on, lo, hi]) => Some(Done::Protect { on: *on == 1, ok, missing: u16::from_le_bytes([*lo, *hi]) }),
            _ => None,
        }
    }

    /// 测试用：MCU 那头怎么拼。
    #[cfg(test)]
    pub fn encode(&self) -> Vec<u8> {
        match self {
            Done::Scan(found) => {
                let f = found.as_deref().unwrap_or(&[]);
                let mut out = vec![7, 1, found.is_some() as u8, f.len() as u8];
                for x in f {
                    out.extend([x.id, x.model as u8, (x.model >> 8) as u8, x.volt_dv, x.temp_c]);
                }
                out
            }
            Done::SetId { from, to, ok } => vec![7, 2, *ok as u8, *from, *to],
            Done::Gain { joint, kp, kd, save, ok } => vec![7, 3, *ok as u8, *joint as u8, *kp, *kd, *save as u8],
            Done::Protect { on, ok, missing } => vec![7, 4, *ok as u8, *on as u8, *missing as u8, (*missing >> 8) as u8],
        }
    }
}

/// 舵机的体况。没回话的舵机三项都是 0。
#[derive(Debug, Clone, PartialEq)]
pub struct Health {
    pub temp_c: [u8; JOINTS],
    pub volt_dv: [u8; JOINTS],
    pub err: [u8; JOINTS],
}

impl Health {
    pub fn parse(b: &[u8]) -> Option<Health> {
        if b.len() != 1 + 3 * JOINTS || b[0] != 5 {
            return None;
        }
        let part = |i: usize| -> [u8; JOINTS] { b[1 + i * JOINTS..1 + (i + 1) * JOINTS].try_into().unwrap() };
        Some(Health { temp_c: part(0), volt_dv: part(1), err: part(2) })
    }

    /// 测试用：MCU 那头怎么拼。
    #[cfg(test)]
    pub fn encode(&self) -> Vec<u8> {
        [&[5u8][..], &self.temp_c, &self.volt_dv, &self.err].concat()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sensor_round_trip_and_bad_frames() {
        let mut s = Sensor { seq: 7, t_us: 123_456, q: [0.1; JOINTS], dq: [-0.2; JOINTS], acc: [0.0, 0.0, 9.8], gyro: [0.01, 0.0, 0.0], on: true, hot: true };
        s.q[MOUTH] = 0.5;
        let b = s.encode();
        assert_eq!(b.len(), SENSOR_LEN);
        assert_eq!(Sensor::parse(&b), Some(s.clone()));
        assert_eq!(Sensor::parse(&b[1..]), None, "长度不对");
        s.acc[2] = f32::NAN;
        assert_eq!(Sensor::parse(&s.encode()), None, "有 NaN");
        assert_eq!(target(true, &[0.0; JOINTS]).len(), 62);
        assert_eq!(centered(&[4, 3, 1]), Some((3, true)));
        assert_eq!(centered(&[4, 15, 1]), None, "没有第 16 个关节");
        assert_eq!(center(MOUTH), vec![3, 14]);
        let h = Health { temp_c: [40; JOINTS], volt_dv: [78; JOINTS], err: [0; JOINTS] };
        assert_eq!(Health::parse(&h.encode()), Some(h.clone()));
        assert_eq!(Health::parse(&h.encode()[1..]), None, "长度不对");
        let found = Found { id: 12, model: 777, volt_dv: 80, temp_c: 40 };
        for d in [
            Done::Scan(Some(vec![found, Found { id: 1, ..found }])),
            Done::Scan(None),
            Done::SetId { from: 1, to: 12, ok: true },
            Done::Gain { joint: 3, kp: 32, kd: 8, save: true, ok: true },
            Done::Protect { on: true, ok: false, missing: 1 << 14 },
        ] {
            assert_eq!(Done::parse(&d.encode()), Some(d.clone()));
        }
        assert_eq!(Done::parse(&[7, 1, 1, 2, 12, 0, 0, 80, 40]), None, "说有两个，只带了一个");
        assert_eq!(Tool::SetId { from: 1, to: 12 }.encode(), vec![6, 2, 1, 12]);
        assert_eq!(Tool::Gain { joint: 3, kp: 32, kd: 8, save: false }.op(), 3);
        assert_eq!(Tool::Protect { on: true, ma: 1500 }.encode(), vec![6, 4, 1, 0xDC, 0x05]);
    }
}
