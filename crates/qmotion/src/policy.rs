//! 策略网络（ADR 0052）：读产品交的 ONNX 文件，在控制线程里算。只认全连接的网络。
//!
//! 认的算子：Gemm（`transB` 是 1、alpha 和 beta 是 1）、MatMul、Add、Elu、Relu、Tanh。
//! 节点按文件里的顺序算，一个输入、一个输出。打开时分好所有的内存，算的时候不分配。
//! ONNX 是 protobuf：这里只解要用的几个字段，不带 protobuf 的库。

use std::collections::HashMap;

#[derive(Debug)]
enum Op {
    /// y = x·Wᵀ + b。`w` 是 [out, in]。
    Gemm { w: Vec<f32>, b: Vec<f32>, n_in: usize, n_out: usize },
    Elu(f32),
    Relu,
    Tanh,
}

#[derive(Debug)]
pub struct Policy {
    ops: Vec<(Op, usize, usize)>,
    /// 每一层的输出。`bufs[0]` 是输入。
    bufs: Vec<Vec<f32>>,
    pub n_in: usize,
    pub n_out: usize,
}

// ---- protobuf ----

struct Pb<'a>(&'a [u8]);

enum Val<'a> {
    Int(u64),
    Bytes(&'a [u8]),
    Fixed32(u32),
}

impl<'a> Pb<'a> {
    fn varint(&mut self) -> Option<u64> {
        let mut v = 0u64;
        for i in 0..10 {
            let (&b, rest) = self.0.split_first()?;
            self.0 = rest;
            v |= ((b & 0x7f) as u64) << (7 * i);
            if b & 0x80 == 0 {
                return Some(v);
            }
        }
        None
    }

    fn next(&mut self) -> Option<Option<(u32, Val<'a>)>> {
        if self.0.is_empty() {
            return Some(None);
        }
        let key = self.varint()?;
        let (field, wire) = ((key >> 3) as u32, key & 7);
        let v = match wire {
            0 => Val::Int(self.varint()?),
            1 => {
                let (_, rest) = self.0.split_at_checked(8)?;
                self.0 = rest;
                Val::Int(0)
            }
            2 => {
                let n = self.varint()? as usize;
                let (a, rest) = self.0.split_at_checked(n)?;
                self.0 = rest;
                Val::Bytes(a)
            }
            5 => {
                let (a, rest) = self.0.split_at_checked(4)?;
                self.0 = rest;
                Val::Fixed32(u32::from_le_bytes(a.try_into().ok()?))
            }
            _ => return None,
        };
        Some(Some((field, v)))
    }

    /// 一条消息里所有的字段。
    fn fields(b: &'a [u8]) -> Result<Vec<(u32, Val<'a>)>, String> {
        let mut p = Pb(b);
        let mut out = Vec::new();
        loop {
            match p.next() {
                Some(Some(f)) => out.push(f),
                Some(None) => return Ok(out),
                None => return Err("the ONNX file is damaged".into()),
            }
        }
    }
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

struct Tensor {
    dims: Vec<usize>,
    data: Vec<f32>,
}

fn tensor(b: &[u8]) -> Result<(String, Tensor), String> {
    let (mut name, mut dims, mut data, mut kind) = (String::new(), Vec::new(), Vec::new(), 1u64);
    for (f, v) in Pb::fields(b)? {
        match (f, v) {
            (1, Val::Int(d)) => dims.push(d as usize),
            (1, Val::Bytes(packed)) => {
                let mut p = Pb(packed);
                while !p.0.is_empty() {
                    dims.push(p.varint().ok_or("a dimension is damaged")? as usize);
                }
            }
            (2, Val::Int(t)) => kind = t,
            (4, Val::Bytes(packed)) => data.extend(packed.chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap()))),
            (4, Val::Fixed32(x)) => data.push(f32::from_bits(x)),
            (8, Val::Bytes(n)) => name = text(n),
            (9, Val::Bytes(raw)) => data = raw.chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect(),
            (13, _) => return Err(format!("{name}: the weights are in an external file, not supported")),
            _ => {}
        }
    }
    if kind != 1 {
        return Err(format!("{name}: only float32 weights are supported"));
    }
    if data.len() != dims.iter().product::<usize>() {
        return Err(format!("{name}: the number of weights does not match the dimensions"));
    }
    Ok((name, Tensor { dims, data }))
}

struct Node {
    op: String,
    inputs: Vec<String>,
    output: String,
    attrs: HashMap<String, f32>,
}

fn node(b: &[u8]) -> Result<Node, String> {
    let mut n = Node { op: String::new(), inputs: vec![], output: String::new(), attrs: HashMap::new() };
    for (f, v) in Pb::fields(b)? {
        match (f, v) {
            (1, Val::Bytes(s)) => n.inputs.push(text(s)),
            (2, Val::Bytes(s)) => n.output = text(s),
            (4, Val::Bytes(s)) => n.op = text(s),
            (5, Val::Bytes(a)) => {
                let (mut name, mut val) = (String::new(), 0.0f32);
                for (f, v) in Pb::fields(a)? {
                    match (f, v) {
                        (1, Val::Bytes(s)) => name = text(s),
                        (2, Val::Fixed32(x)) => val = f32::from_bits(x),
                        (3, Val::Int(i)) => val = i as i64 as f32,
                        _ => {}
                    }
                }
                n.attrs.insert(name, val);
            }
            _ => {}
        }
    }
    Ok(n)
}

/// 图的输入的名字和宽度。
fn value_info(b: &[u8]) -> Result<(String, Vec<usize>), String> {
    let mut name = String::new();
    let mut dims = Vec::new();
    for (f, v) in Pb::fields(b)? {
        match (f, v) {
            (1, Val::Bytes(s)) => name = text(s),
            // type → tensor_type → shape → dim → dim_value
            (2, Val::Bytes(t)) => {
                for (f, v) in Pb::fields(t)? {
                    if let (1, Val::Bytes(tt)) = (f, v) {
                        for (f, v) in Pb::fields(tt)? {
                            if let (2, Val::Bytes(shape)) = (f, v) {
                                for (f, v) in Pb::fields(shape)? {
                                    if let (1, Val::Bytes(dim)) = (f, v) {
                                        for (f, v) in Pb::fields(dim)? {
                                            if let (1, Val::Int(d)) = (f, v) {
                                                dims.push(d as usize);
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
    Ok((name, dims))
}

impl Policy {
    /// 读一个 ONNX 文件。
    pub fn load(bytes: &[u8]) -> Result<Policy, String> {
        let graph = Pb::fields(bytes)?
            .into_iter()
            .find_map(|(f, v)| match (f, v) {
                (7, Val::Bytes(g)) => Some(g),
                _ => None,
            })
            .ok_or("the ONNX file has no graph")?;
        let (mut nodes, mut inits, mut inputs) = (Vec::new(), HashMap::new(), Vec::new());
        for (f, v) in Pb::fields(graph)? {
            match (f, v) {
                (1, Val::Bytes(n)) => nodes.push(node(n)?),
                (5, Val::Bytes(t)) => {
                    let (name, t) = tensor(t)?;
                    inits.insert(name, t);
                }
                (11, Val::Bytes(i)) => inputs.push(value_info(i)?),
                _ => {}
            }
        }
        // 权重也可能列在输入里：真的输入是不在权重里的那个。
        let (in_name, in_dims) = inputs.into_iter().find(|(n, _)| !inits.contains_key(n)).ok_or("the graph has no input")?;
        let n_in = *in_dims.last().ok_or("the dimension of the input is unknown")?;
        let mut width: HashMap<String, (usize, usize)> = HashMap::new(); // 名字 → （第几个缓冲，宽度）
        width.insert(in_name, (0, n_in));
        let mut bufs = vec![vec![0.0; n_in]];
        let mut ops = Vec::new();
        let mut pending_matmul: Option<(String, Vec<f32>, usize, usize, usize)> = None;
        for n in nodes {
            let src = |name: &str| width.get(name).copied().ok_or(format!("{}: the source of input {name} is unknown", n.op));
            let (op, from, w_out) = match n.op.as_str() {
                "Gemm" => {
                    let (from, w_in) = src(&n.inputs[0])?;
                    let a = |k: &str, d: f32| n.attrs.get(k).copied().unwrap_or(d);
                    if a("transB", 0.0) != 1.0 || a("alpha", 1.0) != 1.0 || a("beta", 1.0) != 1.0 || a("transA", 0.0) != 0.0 {
                        return Err("Gemm supports only transB=1, alpha=1, beta=1".into());
                    }
                    let w = inits.get(&n.inputs[1]).ok_or("the weights of Gemm are not in the file")?;
                    let (n_out, k) = (w.dims[0], w.dims[1]);
                    if k != w_in {
                        return Err(format!("the width of Gemm does not match: {k} and {w_in}"));
                    }
                    let b = match n.inputs.get(2) {
                        Some(b) => inits.get(b).ok_or("the bias of Gemm is not in the file")?.data.clone(),
                        None => vec![0.0; n_out],
                    };
                    (Op::Gemm { w: w.data.clone(), b, n_in: k, n_out }, from, n_out)
                }
                "MatMul" => {
                    // x·W，W 是 [in, out]：转成 Gemm 的 [out, in]，等后面的 Add 给偏置。
                    let (from, w_in) = src(&n.inputs[0])?;
                    let w = inits.get(&n.inputs[1]).ok_or("the weights of MatMul are not in the file")?;
                    let (k, n_out) = (w.dims[0], w.dims[1]);
                    if k != w_in {
                        return Err(format!("the width of MatMul does not match: {k} and {w_in}"));
                    }
                    let mut wt = vec![0.0; k * n_out];
                    for i in 0..k {
                        for j in 0..n_out {
                            wt[j * k + i] = w.data[i * n_out + j];
                        }
                    }
                    pending_matmul = Some((n.output.clone(), wt, from, k, n_out));
                    continue;
                }
                "Add" => {
                    let Some((name, w, from, k, n_out)) = pending_matmul.take().filter(|p| n.inputs.contains(&p.0)) else {
                        return Err("Add is supported only as the bias after MatMul".into());
                    };
                    let bias = n.inputs.iter().find(|i| **i != name).and_then(|i| inits.get(i)).ok_or("the bias of Add is not in the file")?;
                    (Op::Gemm { w, b: bias.data.clone(), n_in: k, n_out }, from, n_out)
                }
                "Elu" | "Relu" | "Tanh" => {
                    let (from, w) = src(&n.inputs[0])?;
                    let op = match n.op.as_str() {
                        "Elu" => Op::Elu(n.attrs.get("alpha").copied().unwrap_or(1.0)),
                        "Relu" => Op::Relu,
                        _ => Op::Tanh,
                    };
                    (op, from, w)
                }
                other => return Err(format!("operator {other} is not supported: only fully connected networks are")),
            };
            bufs.push(vec![0.0; w_out]);
            let to = bufs.len() - 1;
            width.insert(n.output.clone(), (to, w_out));
            ops.push((op, from, to));
        }
        if pending_matmul.is_some() {
            return Err("no Add after MatMul".into());
        }
        let n_out = bufs.last().map(Vec::len).unwrap_or(0);
        if ops.is_empty() {
            return Err("the graph has no operators".into());
        }
        Ok(Policy { ops, bufs, n_in, n_out })
    }

    /// 算一次。`input` 有 n_in 个，返回 n_out 个。不分配内存。
    pub fn run(&mut self, input: &[f32]) -> &[f32] {
        self.bufs[0].copy_from_slice(&input[..self.n_in]);
        for (op, from, to) in &self.ops {
            let (a, b) = self.bufs.split_at_mut(*to);
            let (x, y) = (&a[*from], &mut b[0]);
            match op {
                Op::Gemm { w, b, n_in, n_out } => {
                    for j in 0..*n_out {
                        let row = &w[j * n_in..(j + 1) * n_in];
                        y[j] = b[j] + row.iter().zip(x.iter()).map(|(w, x)| w * x).sum::<f32>();
                    }
                }
                Op::Elu(alpha) => {
                    for (y, x) in y.iter_mut().zip(x) {
                        *y = if *x > 0.0 { *x } else { alpha * (x.exp() - 1.0) };
                    }
                }
                Op::Relu => {
                    for (y, x) in y.iter_mut().zip(x) {
                        *y = x.max(0.0);
                    }
                }
                Op::Tanh => {
                    for (y, x) in y.iter_mut().zip(x) {
                        *y = x.tanh();
                    }
                }
            }
        }
        self.bufs.last().unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // 手写一个很小的 ONNX：输入 2 个，Gemm 到 2 个，Elu。
    fn varint(mut v: u64, out: &mut Vec<u8>) {
        loop {
            let b = (v & 0x7f) as u8;
            v >>= 7;
            if v == 0 {
                out.push(b);
                return;
            }
            out.push(b | 0x80);
        }
    }
    fn field(n: u32, bytes: &[u8], out: &mut Vec<u8>) {
        varint(((n as u64) << 3) | 2, out);
        varint(bytes.len() as u64, out);
        out.extend_from_slice(bytes);
    }
    fn int(n: u32, v: u64, out: &mut Vec<u8>) {
        varint((n as u64) << 3, out);
        varint(v, out);
    }
    fn tensor(name: &str, dims: &[u64], data: &[f32]) -> Vec<u8> {
        let mut t = Vec::new();
        for d in dims {
            int(1, *d, &mut t);
        }
        int(2, 1, &mut t);
        field(8, name.as_bytes(), &mut t);
        let raw: Vec<u8> = data.iter().flat_map(|x| x.to_le_bytes()).collect();
        field(9, &raw, &mut t);
        t
    }
    fn attr_int(name: &str, v: u64) -> Vec<u8> {
        let mut a = Vec::new();
        field(1, name.as_bytes(), &mut a);
        int(3, v, &mut a);
        a
    }
    fn tiny() -> Vec<u8> {
        let mut g = Vec::new();
        let mut gemm = Vec::new();
        for i in ["obs", "w", "b"] {
            field(1, i.as_bytes(), &mut gemm);
        }
        field(2, b"h", &mut gemm);
        field(4, b"Gemm", &mut gemm);
        field(5, &attr_int("transB", 1), &mut gemm);
        field(1, &gemm, &mut g);
        let mut elu = Vec::new();
        field(1, b"h", &mut elu);
        field(2, b"out", &mut elu);
        field(4, b"Elu", &mut elu);
        field(1, &elu, &mut g);
        field(5, &tensor("w", &[2, 2], &[1.0, 2.0, 3.0, 4.0]), &mut g);
        field(5, &tensor("b", &[2], &[0.5, -100.0]), &mut g);
        // 输入 obs，形状 [1, 2]。
        let mut dim1 = Vec::new();
        int(1, 1, &mut dim1);
        let mut dim2 = Vec::new();
        int(1, 2, &mut dim2);
        let mut shape = Vec::new();
        field(1, &dim1, &mut shape);
        field(1, &dim2, &mut shape);
        let mut tt = Vec::new();
        int(1, 1, &mut tt);
        field(2, &shape, &mut tt);
        let mut ty = Vec::new();
        field(1, &tt, &mut ty);
        let mut vi = Vec::new();
        field(1, b"obs", &mut vi);
        field(2, &ty, &mut vi);
        field(11, &vi, &mut g);
        let mut m = Vec::new();
        int(1, 8, &mut m);
        field(7, &g, &mut m);
        m
    }

    #[test]
    fn runs_a_tiny_gemm_elu() {
        let mut p = Policy::load(&tiny()).unwrap();
        assert_eq!((p.n_in, p.n_out), (2, 2));
        let y = p.run(&[1.0, 1.0]);
        // [1·1+2·1+0.5, 3·1+4·1−100] = [3.5, −93] → ELU → [3.5, e^−93 − 1]
        assert!((y[0] - 3.5).abs() < 1e-6);
        assert!((y[1] + 1.0).abs() < 1e-6);
    }

    /// 真的策略文件（sim/robot/get.sh 取的）和 onnxruntime 算的一样。没取过就跳过。
    #[test]
    fn matches_onnxruntime_on_the_real_policy() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../sim/robot/out/policy/go2_walk.onnx");
        let Ok(bytes) = std::fs::read(path) else { return };
        let mut p = Policy::load(&bytes).unwrap();
        assert_eq!((p.n_in, p.n_out), (48, 12));
        let x: Vec<f32> = (0..48).map(|i| (i as f32 * 0.7).sin() * 0.5).collect();
        let want = [-1.39884, 0.00373, -0.35521, 1.97605, -0.2383, -0.35912, 0.60255, -0.43136, 1.0643, 0.57682, 0.01388, 0.63997];
        for (a, b) in p.run(&x).iter().zip(want) {
            assert!((a - b).abs() < 1e-4, "{a} 和 {b}");
        }
    }

    #[test]
    fn rejects_junk() {
        assert!(Policy::load(b"not onnx").is_err());
        assert!(Policy::load(&[]).is_err());
    }
}
