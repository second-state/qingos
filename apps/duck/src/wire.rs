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
    }
}
