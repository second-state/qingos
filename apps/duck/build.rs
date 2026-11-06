//! 把 XGO 的策略文件（ONNX）里的站姿和权重取出来，按顺序写成一段 f32 小端，编进 app。
//!
//! 一段的顺序：站姿 14、mean 61、div 61、(W, b) × 4。W 是 [输出, 输入]（Gemm 的 transB = 1）。
//! 策略文件不进仓库：`sim/vibeduck/get.sh` 拉到 image/out/vibeduck。没拉就写空的，app 起来说没有策略。
//! 别的地方的策略：环境变量 `VIBEDUCK_POLICIES` 指向放 .onnx 的目录。

use std::path::PathBuf;

const POLICIES: [(&str, &str); 8] = [
    ("walk", "xgoduck_walk"),
    ("getup", "xgoduck_getup"),
    ("sitstand", "xgoduck_sitstand"),
    ("pick", "xgoduck_pick"),
    ("roulade", "xgoduck_roulade"),
    ("kick-left", "xgoduck_ballkick_left"),
    ("kick-right", "xgoduck_ballkick_right"),
    ("roller", "xgoduck_roller"),
];
const DIMS: [usize; 5] = [61, 512, 256, 128, 14];
const JOINTS: &str = "left_hip_yaw,left_hip_roll,left_hip_pitch,left_knee,left_ankle,\
neck_pitch,head_pitch,head_yaw,head_roll,\
right_hip_yaw,right_hip_roll,right_hip_pitch,right_knee,right_ankle";

fn main() {
    println!("cargo:rerun-if-env-changed=VIBEDUCK_POLICIES");
    let dir = std::env::var("VIBEDUCK_POLICIES").map(PathBuf::from).unwrap_or_else(|_| {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../image/out/vibeduck/xgoduck_runtime_arduino/python")
    });
    println!("cargo:rerun-if-changed={}", dir.display());
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    for (name, file) in POLICIES {
        let path = dir.join(format!("{file}.onnx"));
        let blob = match std::fs::read(&path) {
            Ok(b) => extract(&b).unwrap_or_else(|e| panic!("{}：{e}", path.display())),
            Err(_) => Vec::new(),
        };
        std::fs::write(out.join(format!("{name}.bin")), blob).unwrap();
    }
}

fn extract(model: &[u8]) -> Result<Vec<u8>, String> {
    let (mut graph, mut meta) = (None, Vec::new());
    for (field, v) in fields(model)? {
        match (field, v) {
            (7, Val::Bytes(b)) => graph = Some(b),
            (14, Val::Bytes(b)) => {
                let (mut k, mut val) = ("", "");
                for (f, v) in fields(b)? {
                    match (f, v) {
                        (1, Val::Bytes(s)) => k = std::str::from_utf8(s).map_err(|e| e.to_string())?,
                        (2, Val::Bytes(s)) => val = std::str::from_utf8(s).map_err(|e| e.to_string())?,
                        _ => {}
                    }
                }
                meta.push((k, val));
            }
            _ => {}
        }
    }
    let get = |k: &str| meta.iter().find(|(m, _)| *m == k).map(|(_, v)| *v).ok_or(format!("没有 {k}"));
    if get("joint_names")? != JOINTS {
        return Err("关节顺序变了".into());
    }
    if get("action_scale")?.parse::<f32>().map_err(|e| e.to_string())? != 1.0 {
        return Err("action_scale 不是 1".into());
    }
    let home: Vec<f32> = get("default_joint_pos")?.split(',').map(|v| v.trim().parse::<f32>().map_err(|e| e.to_string())).collect::<Result<_, _>>()?;
    if home.len() != 14 {
        return Err("站姿不是 14 个数".into());
    }

    let mut tensors: Vec<(String, Vec<i64>, Vec<f32>)> = Vec::new();
    for (field, v) in fields(graph.ok_or("没有 graph")?)? {
        if let (5, Val::Bytes(t)) = (field, v) {
            tensors.push(tensor(t)?);
        }
    }
    let find = |pred: &dyn Fn(&str) -> bool, len: usize| -> Result<Vec<f32>, String> {
        let t = tensors.iter().find(|t| pred(&t.0)).ok_or("少了一个张量")?;
        if t.2.len() != len {
            return Err(format!("{} 是 {} 个数，该是 {len}", t.0, t.2.len()));
        }
        Ok(t.2.clone())
    };
    let mut all = home;
    all.extend(find(&|n| n == "obs_normalizer._mean", 61)?);
    all.extend(find(&|n| n.starts_with("onnx::Div"), 61)?);
    for l in 0..4 {
        let w = format!("mlp.{}.weight", 2 * l);
        let t = tensors.iter().find(|t| t.0 == w).ok_or(format!("没有 {w}"))?;
        if t.1 != [DIMS[l + 1] as i64, DIMS[l] as i64] {
            return Err(format!("{w} 的形状是 {:?}", t.1));
        }
        all.extend(&t.2);
        all.extend(find(&|n| n == format!("mlp.{}.bias", 2 * l), DIMS[l + 1])?);
    }
    Ok(all.iter().flat_map(|v| v.to_le_bytes()).collect())
}

/// TensorProto：名字（8）、形状（1）、类型（2，1 是 float）、raw_data（9）或 float_data（4）。
fn tensor(b: &[u8]) -> Result<(String, Vec<i64>, Vec<f32>), String> {
    let (mut name, mut dims, mut data, mut kind) = (String::new(), Vec::new(), Vec::new(), 0);
    for (f, v) in fields(b)? {
        match (f, v) {
            (8, Val::Bytes(s)) => name = String::from_utf8_lossy(s).into_owned(),
            (1, Val::Int(d)) => dims.push(d as i64),
            (1, Val::Bytes(p)) => dims.extend(varints(p)?.into_iter().map(|d| d as i64)),
            (2, Val::Int(t)) => kind = t,
            (9, Val::Bytes(r)) => data.extend(r.as_chunks::<4>().0.iter().map(|c| f32::from_le_bytes(*c))),
            (4, Val::Bytes(r)) => data.extend(r.as_chunks::<4>().0.iter().map(|c| f32::from_le_bytes(*c))),
            (4, Val::Fixed32(v)) => data.push(f32::from_bits(v)),
            _ => {}
        }
    }
    if kind != 1 {
        return Err(format!("{name} 不是 float"));
    }
    Ok((name, dims, data))
}

enum Val<'a> {
    Int(u64),
    Fixed32(u32),
    Bytes(&'a [u8]),
}

/// protobuf 的一层：（字段号，值）。
fn fields(b: &[u8]) -> Result<Vec<(u32, Val<'_>)>, String> {
    let (mut i, mut out) = (0, Vec::new());
    while i < b.len() {
        let key = varint(b, &mut i)?;
        let field = (key >> 3) as u32;
        let v = match key & 7 {
            0 => Val::Int(varint(b, &mut i)?),
            1 => {
                i += 8;
                continue;
            }
            2 => {
                let n = varint(b, &mut i)? as usize;
                let s = b.get(i..i + n).ok_or("截断了")?;
                i += n;
                Val::Bytes(s)
            }
            5 => {
                let s = b.get(i..i + 4).ok_or("截断了")?;
                i += 4;
                Val::Fixed32(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
            }
            t => return Err(format!("不认识的类型 {t}")),
        };
        out.push((field, v));
    }
    Ok(out)
}

fn varints(b: &[u8]) -> Result<Vec<u64>, String> {
    let (mut i, mut out) = (0, Vec::new());
    while i < b.len() {
        out.push(varint(b, &mut i)?);
    }
    Ok(out)
}

fn varint(b: &[u8], i: &mut usize) -> Result<u64, String> {
    let mut v = 0u64;
    for shift in (0..64).step_by(7) {
        let byte = *b.get(*i).ok_or("截断了")?;
        *i += 1;
        v |= ((byte & 0x7f) as u64) << shift;
        if byte < 0x80 {
            return Ok(v);
        }
    }
    Err("varint 太长".into())
}
