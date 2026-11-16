//! 机器人的配置（ADR 0050）：产品交的一个 TOML 文件。运动进程不认是哪种机器人，只照这个文件做。
//!
//! 文件写关节、增益、限制和姿势。「做什么」的名字就是姿势的名字，由产品定。

use serde::Deserialize;

/// 运动进程最多管几个关节。
pub const MAX_JOINTS: usize = 32;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Robot {
    /// 给人看的名字，Hello 里报给运行时。
    pub name: String,
    /// 控制回路每秒几次。
    #[serde(default = "rate_hz")]
    pub rate_hz: u32,
    /// 关节的名字，顺序就是「目标」和电机的顺序。
    pub joints: Vec<String>,
    /// 用力时每个关节的增益：力 = kp ×（目标 − 现在）− kd × 转速。写一个数就是每个关节都一样。
    #[serde(deserialize_with = "one_or_many")]
    pub kp: Vec<f32>,
    #[serde(deserialize_with = "one_or_many")]
    pub kd: Vec<f32>,
    /// 放软时的 kd：不用力，只让关节转得慢一点。
    #[serde(default = "damp_kd")]
    pub damp_kd: f32,
    /// 关节最快转多快（弧度每秒）。运动进程自己的速度上限，不管命令怎么说。
    pub max_vel: f32,
    /// 关节的范围（弧度）。
    pub lo: Vec<f32>,
    pub hi: Vec<f32>,
    /// 身体歪过这个角度就算摔了：马上放软，等下一个「做什么」。
    #[serde(default = "max_tilt_deg")]
    pub max_tilt_deg: f32,
    /// 收不到运行时的心跳时去哪个姿势。到了以后放软。
    pub safe: String,
    /// 多久收不到运行时的心跳算断了（毫秒）。
    #[serde(default = "lost_ms")]
    pub lost_ms: u64,
    #[serde(rename = "pose")]
    pub poses: Vec<Pose>,
    /// 真电机走 CAN 时的电机 ID 和范围。仿真不用。
    #[serde(default)]
    pub can: Option<crate::motors::CanCfg>,
}

/// 一个姿势：每个关节的角度，和最快多久到。
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pose {
    pub name: String,
    pub q: Vec<f32>,
    /// 从现在的样子到这个姿势用几秒。离得远、速度上限不够时会更久。
    pub secs: f32,
}

fn rate_hz() -> u32 {
    500
}
fn damp_kd() -> f32 {
    1.0
}
fn max_tilt_deg() -> f32 {
    60.0
}
fn lost_ms() -> u64 {
    500
}

fn one_or_many<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<f32>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum V {
        One(f32),
        Many(Vec<f32>),
    }
    Ok(match V::deserialize(d)? {
        V::One(x) => vec![x],
        V::Many(v) => v,
    })
}

impl Robot {
    pub fn parse(text: &str) -> Result<Robot, String> {
        let mut r: Robot = toml::from_str(text).map_err(|e| e.to_string())?;
        let n = r.joints.len();
        if n == 0 || n > MAX_JOINTS {
            return Err(format!("关节要 1 到 {MAX_JOINTS} 个，写了 {n} 个"));
        }
        for (what, v) in [("kp", &mut r.kp), ("kd", &mut r.kd)] {
            if v.len() == 1 {
                *v = vec![v[0]; n];
            }
            if v.len() != n {
                return Err(format!("{what} 要 1 个或 {n} 个数"));
            }
        }
        if r.lo.len() != n || r.hi.len() != n {
            return Err(format!("lo、hi 要 {n} 个数"));
        }
        if r.lo.iter().zip(&r.hi).any(|(l, h)| l >= h) {
            return Err("每个关节的 lo 要小于 hi".into());
        }
        if r.max_vel.is_nan() || r.max_vel <= 0.0 {
            return Err("max_vel 要大于 0".into());
        }
        if r.rate_hz == 0 || r.rate_hz > 2000 {
            return Err("rate_hz 要 1 到 2000".into());
        }
        if r.poses.len() > 255 {
            return Err("姿势最多 255 个".into());
        }
        for p in &r.poses {
            if p.q.len() != n {
                return Err(format!("姿势「{}」要 {n} 个角度", p.name));
            }
            if p.q.iter().enumerate().any(|(i, q)| *q < r.lo[i] || *q > r.hi[i]) {
                return Err(format!("姿势「{}」超出了关节的范围", p.name));
            }
        }
        if let Some(c) = &r.can {
            if c.ids.len() != n || (!c.dir.is_empty() && c.dir.len() != n) || (!c.offset.is_empty() && c.offset.len() != n) {
                return Err(format!("[can] 的 ids、dir、offset 要 {n} 个"));
            }
        }
        if r.pose(&r.safe).is_none() {
            return Err(format!("safe 写的姿势「{}」没有", r.safe));
        }
        Ok(r)
    }

    /// 按名字找姿势的序号。
    pub fn pose(&self, name: &str) -> Option<u8> {
        self.poses.iter().position(|p| p.name == name).map(|i| i as u8)
    }
}

#[cfg(test)]
pub(crate) const TWO: &str = r#"
name = "两个关节"
rate_hz = 100
joints = ["a", "b"]
kp = 20.0
kd = [1.0, 2.0]
max_vel = 2.0
lo = [-1.0, -2.0]
hi = [1.0, 2.0]
safe = "趴下"
lost_ms = 100

[[pose]]
name = "站起来"
q = [0.5, 1.0]
secs = 0.5

[[pose]]
name = "趴下"
q = [0.0, 0.0]
secs = 0.5
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_spreads_gains() {
        let r = Robot::parse(TWO).unwrap();
        assert_eq!(r.kp, vec![20.0, 20.0]);
        assert_eq!(r.kd, vec![1.0, 2.0]);
        assert_eq!(r.pose("趴下"), Some(1));
        assert_eq!(r.pose("跳"), None);
    }

    #[test]
    fn rejects_bad_files() {
        let bad = [
            TWO.replace("kd = [1.0, 2.0]", "kd = [1.0, 2.0, 3.0]"),
            TWO.replace("q = [0.5, 1.0]", "q = [0.5, 3.0]"),
            TWO.replace("safe = \"趴下\"", "safe = \"坐\""),
            TWO.replace("lo = [-1.0, -2.0]", "lo = [1.0, -2.0]"),
            TWO.replace("max_vel = 2.0", "max_vel = 0.0"),
            TWO.replace("name = \"两个关节\"", "name = \"x\"\ncolor = 1"),
        ];
        for b in bad {
            assert!(Robot::parse(&b).is_err(), "{b}");
        }
    }
}
