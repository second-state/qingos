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
    /// 走路的策略网络（ADR 0052）。不写就不会走。
    #[serde(default)]
    pub policy: Option<PolicyCfg>,
}

/// 策略网络怎么接：输入是哪几项、输出怎么变成关节的目标。照训练时的设置写。
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PolicyCfg {
    /// ONNX 文件，从机器人配置所在的目录算。
    pub file: String,
    /// 哪个「做什么」让它走。参数是 JSON：vx、vy（米每秒）、yaw（弧度每秒）、secs（走几秒，不写一直走）。
    pub task: String,
    /// 策略每秒算几次。控制回路的频率要是它的整数倍。
    #[serde(default = "policy_hz")]
    pub hz: u32,
    /// 策略的关节顺序：每一项是 `joints` 里的一个名字。
    pub joints: Vec<String>,
    /// 策略的默认姿势，按策略的关节顺序。目标 = 默认 + action_scale × 输出。
    pub default: Vec<f32>,
    pub action_scale: f32,
    /// 走路时的增益。
    pub kp: f32,
    pub kd: f32,
    /// 输入是哪几项，按顺序：base_lin_vel、base_ang_vel、projected_gravity、command、joint_pos_rel、joint_vel、last_action。
    pub obs: Vec<String>,
    /// 命令最大多少。系统的速度上限再乘上去。
    pub max_vx: f32,
    pub max_vy: f32,
    pub max_yaw: f32,
    /// 走路时关节最快每秒多少弧度。
    pub max_joint_vel: f32,
}

fn policy_hz() -> u32 {
    50
}

/// 一项输入有几个数。`n` 是策略的关节数。
pub fn obs_width(term: &str, n: usize) -> Option<usize> {
    Some(match term {
        "base_lin_vel" | "base_ang_vel" | "projected_gravity" | "command" => 3,
        "joint_pos_rel" | "joint_vel" | "last_action" => n,
        _ => return None,
    })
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
            return Err(format!("a robot must have 1 to {MAX_JOINTS} joints, this one has {n}"));
        }
        for (what, v) in [("kp", &mut r.kp), ("kd", &mut r.kd)] {
            if v.len() == 1 {
                *v = vec![v[0]; n];
            }
            if v.len() != n {
                return Err(format!("{what} needs 1 or {n} numbers"));
            }
        }
        if r.lo.len() != n || r.hi.len() != n {
            return Err(format!("lo and hi need {n} numbers"));
        }
        if r.lo.iter().zip(&r.hi).any(|(l, h)| l >= h) {
            return Err("lo must be less than hi for each joint".into());
        }
        if r.max_vel.is_nan() || r.max_vel <= 0.0 {
            return Err("max_vel must be more than 0".into());
        }
        if r.rate_hz == 0 || r.rate_hz > 2000 {
            return Err("rate_hz must be 1 to 2000".into());
        }
        if r.poses.len() > 255 {
            return Err("at most 255 poses".into());
        }
        for p in &r.poses {
            if p.q.len() != n {
                return Err(format!("pose \"{}\" needs {n} angles", p.name));
            }
            if p.q.iter().enumerate().any(|(i, q)| *q < r.lo[i] || *q > r.hi[i]) {
                return Err(format!("pose \"{}\" is out of the range of the joints", p.name));
            }
        }
        if let Some(c) = &r.can {
            if c.ids.len() != n || (!c.dir.is_empty() && c.dir.len() != n) || (!c.offset.is_empty() && c.offset.len() != n) {
                return Err(format!("ids, dir and offset in [can] need {n} items"));
            }
        }
        if let Some(p) = &r.policy {
            let m = p.joints.len();
            if m == 0 || p.default.len() != m {
                return Err("joints and default in [policy] must have the same length and not be empty".into());
            }
            if let Some(j) = p.joints.iter().find(|j| !r.joints.contains(j)) {
                return Err(format!("joint \"{j}\" in [policy] is not in joints"));
            }
            if let Some(o) = p.obs.iter().find(|o| obs_width(o, m).is_none()) {
                return Err(format!("[policy] has the unknown input \"{o}\""));
            }
            if p.hz == 0 || !r.rate_hz.is_multiple_of(p.hz) {
                return Err(format!("rate_hz {} must be a multiple of [policy] hz {}", r.rate_hz, p.hz));
            }
            if r.poses.iter().any(|x| x.name == p.task) {
                return Err(format!("task \"{}\" in [policy] has the same name as a pose", p.task));
            }
        }
        if r.pose(&r.safe).is_none() {
            return Err(format!("safe names the pose \"{}\", which does not exist", r.safe));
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
