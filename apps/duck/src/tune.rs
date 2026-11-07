//! 调参不用重编，照 XGO 网页上的滑块（动作幅度、平滑、姿态滤波）。
//! 到货以后要对着真鸭子调的数放在这里：开机读 app 数据里的 `tune.json`，说「调参 名字 改成 值」当场改、马上存。
//! 文件里只存改过的。每个数有范围，改不出范围；电压、温度、打盹、测距的几条线还要保持先后。

use serde_json::{json, Map, Value};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tune {
    pub gyro_alpha: f32,
    pub vel_alpha: f32,
    pub gravity_tau: f32,
    pub action_scale: f32,
    pub leg_smooth: f32,
    pub head_smooth: f32,
    pub low_v: f32,
    pub empty_v: f32,
    pub back_v: f32,
    pub hot_c: f32,
    pub cool_c: f32,
    pub lift_rad: f32,
    pub down_rad: f32,
    pub idle_s: f32,
    pub nap_s: f32,
    pub wander_s: f32,
    pub front_edge_mm: f32,
    pub front_near_mm: f32,
    pub back_edge_mm: f32,
    pub range_xtalk: f32,
    pub imu_acc_x: f32,
    pub imu_acc_y: f32,
    pub imu_acc_z: f32,
    pub imu_gyro_x: f32,
    pub imu_gyro_y: f32,
    pub imu_gyro_z: f32,
    pub walk_acc_x: f32,
}

impl Default for Tune {
    /// 原来写死在 control.rs 里的数。出处见那边的注释。
    fn default() -> Tune {
        Tune {
            gyro_alpha: 0.5,
            vel_alpha: 0.4,
            gravity_tau: 0.3,
            action_scale: 1.0,
            leg_smooth: 0.35,
            head_smooth: 0.45,
            low_v: 7.0,
            empty_v: 6.6,
            back_v: 7.2,
            hot_c: 60.0,
            cool_c: 50.0,
            lift_rad: 0.35,
            down_rad: 0.02,
            idle_s: 10.0,
            nap_s: 300.0,
            wander_s: 30.0,
            front_edge_mm: 250.0,
            front_near_mm: 140.0,
            back_edge_mm: 160.0,
            range_xtalk: 0.0,
            imu_acc_x: 0.0,
            imu_acc_y: 0.0,
            imu_acc_z: 0.0,
            imu_gyro_x: 0.0,
            imu_gyro_y: 0.0,
            imu_gyro_z: 0.0,
            walk_acc_x: 1.5,
        }
    }
}

/// 一个能调的数：名字、说明、范围、读写哪个字段。
struct Knob {
    name: &'static str,
    what: &'static str,
    min: f32,
    max: f32,
    get: fn(&Tune) -> f32,
    set: fn(&mut Tune, f32),
}

macro_rules! knob {
    ($f:ident, $what:expr, $min:expr, $max:expr) => {
        Knob { name: stringify!($f), what: $what, min: $min, max: $max, get: |t| t.$f, set: |t, v| t.$f = v }
    };
}

const KNOBS: [Knob; 27] = [
    knob!(gyro_alpha, "角速度计的平滑，大了稳但慢（10 毫秒一个样本的权重）", 0.0, 0.95),
    knob!(vel_alpha, "关节角速度的平滑", 0.0, 0.95),
    knob!(gravity_tau, "姿态多快信加速度计（秒），小了快但抖", 0.05, 2.0),
    knob!(action_scale, "动作幅度：策略给的动作乘这个数，所有策略都乘", 0.5, 1.5),
    knob!(leg_smooth, "腿的动作平滑（走路、爬起来、坐下站起、捡东西），0 是不平滑", 0.0, 0.9),
    knob!(head_smooth, "脖子和头的动作平滑，同上", 0.0, 0.9),
    knob!(low_v, "电量低（伏）：提醒充电，翻跟头和踢球不做", 6.0, 8.4),
    knob!(empty_v, "电快没了（伏）：坐下放松，充上电才动", 6.0, 8.4),
    knob!(back_v, "充上电了（伏）：回到这个数又能动", 6.0, 8.4),
    knob!(hot_c, "舵机太热（°C）：坐下歇着。MCU 在 65°C 放松，要比它低", 40.0, 64.0),
    knob!(cool_c, "舵机凉下来（°C）：又能动", 30.0, 64.0),
    knob!(lift_rad, "拿起来：腿的目标和实际平均差过这个（弧度）满 0.2 秒", 0.1, 1.0),
    knob!(down_rad, "放回地上：两个膝盖平均差过这个（弧度）满 0.1 秒", 0.005, 0.2),
    knob!(idle_s, "没人管多少秒开始东张西望（idle.rs）", 3.0, 120.0),
    knob!(nap_s, "没人管多少秒坐下打盹，要比 idle_s 长", 20.0, 3600.0),
    knob!(wander_s, "闲逛：平均几秒自己走一小段。0 是不闲逛。默认 30", 0.0, 600.0),
    knob!(front_edge_mm, "前面的测距量到比这个远（毫米）就算前面没地。站着量到地约 190", 120.0, 600.0),
    knob!(front_near_mm, "前面的测距量到比这个近（毫米）就算前面有东西，要比 front_edge_mm 小", 40.0, 400.0),
    knob!(back_edge_mm, "后面的测距量到比这个远（毫米）就算后面没地。站着量到地约 110", 60.0, 250.0),
    knob!(range_xtalk, "后面测距的串扰补偿（MCPS），光学盖片反回来的光。说「校准 测距」量", 0.0, 10.0),
    // IMU 校准（照 XGO 11-05 的 standing_imu.py）：说「校准 IMU」量，量完存在这六个数里。都是 0 是没校准过。
    knob!(imu_acc_x, "IMU 校准：加速度计前后的读数加多少（米/秒²）。说「校准 IMU」量", -15.0, 15.0),
    knob!(imu_acc_y, "IMU 校准：加速度计左右的读数加多少（米/秒²）", -15.0, 15.0),
    knob!(imu_acc_z, "IMU 校准：加速度计上下的读数加多少（米/秒²）", -15.0, 15.0),
    knob!(imu_gyro_x, "IMU 校准：角速度计绕前后轴的零点（°/秒），读数减掉它", -12.0, 12.0),
    knob!(imu_gyro_y, "IMU 校准：角速度计绕左右轴的零点（°/秒）", -12.0, 12.0),
    knob!(imu_gyro_z, "IMU 校准：角速度计绕上下轴的零点（°/秒）", -12.0, 12.0),
    knob!(walk_acc_x, "校准过 IMU 后，走路时前后加速度补多少（米/秒²）：往前推补一个方向，往后、转向补另一个方向。XGO 说这是临时的。0 是不补", 0.0, 3.0),
];

impl Tune {
    /// 读存着的：认得的、在范围里的用上，别的跳过。返回跳过了什么，给日志。
    pub fn load(bytes: &[u8]) -> (Tune, Vec<String>) {
        let mut t = Tune::default();
        let mut skipped = vec![];
        let Ok(Value::Object(m)) = serde_json::from_slice::<Value>(bytes) else {
            return (t, vec!["tune.json 读不懂，全用默认".into()]);
        };
        for (k, v) in m {
            match v.as_f64() {
                Some(v) if t.put(&k, v as f32).is_ok() => {}
                _ => skipped.push(format!("{k} = {v}")),
            }
        }
        // 先后最后一起看：一个一个看，先读到的会被还没读到的拦住。
        if let Err(e) = t.ordered() {
            let d = Tune::default();
            (t.empty_v, t.low_v, t.back_v, t.hot_c, t.cool_c) = (d.empty_v, d.low_v, d.back_v, d.hot_c, d.cool_c);
            (t.idle_s, t.nap_s) = (d.idle_s, d.nap_s);
            (t.front_near_mm, t.front_edge_mm) = (d.front_near_mm, d.front_edge_mm);
            skipped.push(format!("{e}：电压、温度、打盹、测距的线用默认"));
        }
        (t, skipped)
    }

    /// IMU 校准过没有：六个数不全是 0。
    pub fn imu_fixed(&self) -> bool {
        [self.imu_acc_x, self.imu_acc_y, self.imu_acc_z, self.imu_gyro_x, self.imu_gyro_y, self.imu_gyro_z].iter().any(|v| *v != 0.0)
    }

    /// 要存的字节：只有和默认不一样的。
    pub fn save(&self) -> Vec<u8> {
        serde_json::to_vec_pretty(&Value::Object(self.changed())).unwrap_or_default()
    }

    /// 和默认不一样的：名字 → 值。现况里也给这个。
    pub fn changed(&self) -> Map<String, Value> {
        let d = Tune::default();
        KNOBS.iter().filter(|k| (k.get)(self) != (k.get)(&d)).map(|k| (k.name.to_string(), json!(round((k.get)(self))))).collect()
    }

    /// 改一个数。名字不认得、出了范围、电压和温度的线先后不对，回 Err，原样不动。
    pub fn set(&mut self, name: &str, v: f32) -> Result<(), String> {
        let mut t = *self;
        t.put(name, v)?;
        t.ordered()?;
        *self = t;
        Ok(())
    }

    /// 只看名字和范围。
    fn put(&mut self, name: &str, v: f32) -> Result<(), String> {
        let k = KNOBS.iter().find(|k| k.name == name).ok_or_else(|| format!("没有 {name} 这个参数：说「调参」看有哪些"))?;
        if !v.is_finite() || v < k.min || v > k.max {
            return Err(format!("{name} 要在 {} 到 {} 之间", k.min, k.max));
        }
        (k.set)(self, v);
        Ok(())
    }

    fn ordered(&self) -> Result<(), String> {
        if !(self.empty_v < self.low_v && self.low_v < self.back_v) {
            return Err(format!("电压的线要 empty_v < low_v < back_v（现在 {} < {} < {}）", self.empty_v, self.low_v, self.back_v));
        }
        if self.cool_c >= self.hot_c {
            return Err(format!("cool_c 要比 hot_c 低（现在 {} 和 {}）", self.cool_c, self.hot_c));
        }
        if self.idle_s >= self.nap_s {
            return Err(format!("nap_s 要比 idle_s 长（现在 {} 和 {}）", self.nap_s, self.idle_s));
        }
        if self.front_near_mm >= self.front_edge_mm {
            return Err(format!("front_near_mm 要比 front_edge_mm 小（现在 {} 和 {}）", self.front_near_mm, self.front_edge_mm));
        }
        Ok(())
    }

    /// 改回默认。
    pub fn reset(&mut self, name: &str) -> Result<f32, String> {
        let k = KNOBS.iter().find(|k| k.name == name).ok_or_else(|| format!("没有 {name} 这个参数：说「调参」看有哪些"))?;
        let v = (k.get)(&Tune::default());
        self.set(name, v)?;
        Ok(v)
    }

    pub fn get(&self, name: &str) -> Option<f32> {
        KNOBS.iter().find(|k| k.name == name).map(|k| (k.get)(self))
    }

    /// 给人看：每个数一行，现在的、默认的、范围、说明。
    pub fn list(&self) -> Value {
        let d = Tune::default();
        let rows: Vec<Value> = KNOBS
            .iter()
            .map(|k| json!({ "name": k.name, "now": round((k.get)(self)), "default": round((k.get)(&d)), "min": k.min, "max": k.max, "what": k.what }))
            .collect();
        json!(rows)
    }
}

/// f32 转 JSON 时去掉 0.35000001 这种尾巴。
fn round(v: f32) -> f64 {
    (v as f64 * 1000.0).round() / 1000.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_checks_ranges_and_order_then_saves_only_changes() {
        let mut t = Tune::default();
        assert_eq!(t.save(), b"{}");
        t.set("leg_smooth", 0.5).unwrap();
        assert!(t.set("leg_smooth", 1.2).is_err(), "出了范围");
        assert!(t.set("nope", 1.0).is_err());
        assert!(t.set("low_v", 6.5).is_err(), "比 empty_v 低");
        assert!(t.set("hot_c", 45.0).is_err() && t.cool_c < t.hot_c, "比 cool_c 低，原样不动");
        t.set("empty_v", 6.4).unwrap();
        let saved = t.save();
        let (back, skipped) = Tune::load(&saved);
        assert_eq!((back, skipped.len()), (t, 0));
        assert_eq!(serde_json::from_slice::<Value>(&saved).unwrap(), json!({ "leg_smooth": 0.5, "empty_v": 6.4 }));
        assert_eq!(t.reset("empty_v"), Ok(6.6));
        let (bad, skipped) = Tune::load(br#"{"leg_smooth": 0.2, "hot_c": 99, "who": 1}"#);
        assert_eq!((bad.leg_smooth, bad.hot_c, skipped.len()), (0.2, 60.0, 2), "出了范围的、不认得的跳过");
        assert_eq!(Tune::load(b"{").1.len(), 1);
        let (high, skipped) = Tune::load(br#"{"empty_v": 7.1, "low_v": 7.5, "back_v": 7.8}"#);
        assert_eq!((high.empty_v, high.low_v, high.back_v, skipped.len()), (7.1, 7.5, 7.8, 0), "读的先后不影响");
    }
}
