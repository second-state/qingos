//! 唤醒词（ADR 0071）：在本机认一个词，认到就开始听。声音不出音频进程。
//!
//! 模型是 sherpa-onnx 的流式 zipformer 认词模型（`kws-zipformer-zh-en-3M`，chunk-8），用纯 Rust 的 tract 跑（fp32）。
//! 目录里放 `encoder.onnx`、`decoder.onnx`、`joiner.onnx`、`tokens.txt`，是发布包里原样的文件改了名。
//! 认词照 sherpa-onnx 的 `transducer-keyword-decoder.cc`：4 条的 beam search，词的前缀树加分，
//! 词的几个 token 的平均概率过了门限、后面跟着空白，才算认到。试验和对照见 docs/research/wake-word-2026-12-06.md。
//!
//! - [`fbank`]：声音的特征，照 kaldi 的做法。

pub mod fbank;
mod graph;

use anyhow::{anyhow, bail, Context, Result};
use fbank::{Fbank, DIM};
use graph::Graph;
use std::collections::HashMap;
use std::path::Path;
use tract_onnx::pb;
use tract_onnx::prelude::*;
use tract_onnx::tract_hir::infer::Factoid;

type Plan = Arc<TypedRunnableModel>;

/// 一个要认的词。
#[derive(Clone, Debug)]
pub struct Word {
    /// 认到时报的名字，比如「你好糯糯」。
    pub name: String,
    /// 模型的 token，空格分开，比如 `n ǐ h ǎo n uò n uò`。中文是声母和带调的韵母，英文是音素。
    pub tokens: String,
    /// 几个 token 的平均概率过了它才算。sherpa-onnx 默认 0.25。
    pub threshold: f32,
}

/// 后面一直是空白超过这么久，从头再来（sherpa-onnx 一样）。
const RESET_SECS: f32 = 1.5;
/// 每个 token 在词的前缀树上加的分（sherpa-onnx 默认 1.0）。
const BOOST: f32 = 1.0;
const BEAM: usize = 4;
/// decoder 的结果缓存多少条，满了清空。
const CACHE: usize = 1024;

pub struct Spotter {
    enc: Plan,
    dec: Plan,
    joi: Plan,
    zero: TVec<TValue>,
    states: TVec<TValue>,
    /// encoder 一次吃几帧、往前挪几帧。
    t: usize,
    shift: usize,
    vocab: usize,
    joiner_dim: usize,
    unk: i64,
    fbank: Fbank,
    feats: Vec<[f32; DIM]>,
    graph: Graph,
    hyps: Vec<graph::Hyp>,
    cache: HashMap<(i64, i64), Vec<f32>>,
}

impl Spotter {
    /// 载入模型，记下要认的词。词里有模型不认的 token 就报错。
    pub fn load(dir: &Path, words: &[Word]) -> Result<Spotter> {
        if words.is_empty() {
            bail!("no word to recognize");
        }
        let tokens: HashMap<String, i64> = std::fs::read_to_string(dir.join("tokens.txt"))
            .context("tokens.txt")?
            .lines()
            .filter_map(|l| {
                let mut it = l.split_whitespace();
                Some((it.next()?.to_string(), it.next()?.parse().ok()?))
            })
            .collect();
        let unk = *tokens.get("<unk>").ok_or_else(|| anyhow!("tokens.txt has no <unk>"))?;
        let mut list = Vec::new();
        for w in words {
            let ids = w
                .tokens
                .split_whitespace()
                .map(|t| tokens.get(t).copied().ok_or_else(|| anyhow!("\"{}\" has the token `{t}`, which the model does not know", w.name)))
                .collect::<Result<Vec<i64>>>()?;
            if ids.is_empty() {
                bail!("\"{}\" has no tokens", w.name);
            }
            list.push((ids, w.name.clone(), BOOST, w.threshold));
        }
        let (enc, meta) = load(&dir.join("encoder.onnx"), &[])?;
        let (dec, dmeta) = load(&dir.join("decoder.onnx"), &[("y", vec![1, 2])])?;
        let (joi, jmeta) = load(&dir.join("joiner.onnx"), &[])?;
        let num = |m: &HashMap<String, String>, k: &str| -> Result<usize> {
            m.get(k).and_then(|v| v.parse().ok()).ok_or_else(|| anyhow!("the model metadata has no {k}"))
        };
        if num(&dmeta, "context_size")? != 2 {
            bail!("the context_size of the decoder is not 2");
        }
        let zero: TVec<TValue> = enc.model().input_outlets()?[1..]
            .iter()
            .map(|o| {
                let f = enc.model().outlet_fact(*o)?;
                let shape: Vec<usize> = f.shape.as_concrete().ok_or_else(|| anyhow!("the encoder state shape is not fixed"))?.to_vec();
                Ok(Tensor::zero_dt(f.datum_type, &shape)?.into_tvalue())
            })
            .collect::<Result<_>>()?;
        Ok(Spotter {
            enc,
            dec,
            joi,
            states: zero.clone(),
            zero,
            t: num(&meta, "T")?,
            shift: num(&meta, "decode_chunk_len")?,
            vocab: num(&dmeta, "vocab_size")?,
            joiner_dim: num(&jmeta, "joiner_dim")?,
            unk,
            fbank: Fbank::new(),
            feats: Vec::new(),
            graph: Graph::new(&list),
            hyps: graph::empty(),
            cache: HashMap::new(),
        })
    }

    /// 从头再来：声音、特征、模型的状态都清掉。开始听人说话、听完以后调。
    pub fn reset(&mut self) {
        self.fbank.reset();
        self.feats.clear();
        self.states = self.zero.clone();
        self.hyps = graph::empty();
    }

    /// 收一段 16 kHz 的样本（-1 到 1）。认到了回词的名字。
    pub fn push(&mut self, samples: &[f32]) -> Result<Option<String>> {
        self.feats.extend(self.fbank.push(samples));
        let mut found = None;
        while self.feats.len() >= self.t {
            let x: Vec<f32> = self.feats[..self.t].iter().flatten().copied().collect();
            self.feats.drain(..self.shift);
            if found.is_none() {
                found = self.chunk(x)?;
                if found.is_some() {
                    // 认到以后模型从头再来，特征接着用（sherpa-onnx 一样）。
                    self.states = self.zero.clone();
                    self.hyps = graph::empty();
                }
            }
        }
        Ok(found)
    }

    /// 一块特征：encoder 出几帧，每帧走一步 beam search。
    fn chunk(&mut self, x: Vec<f32>) -> Result<Option<String>> {
        if self.best().ntb as f32 * 0.04 > RESET_SECS {
            self.states = self.zero.clone();
            self.hyps = graph::empty();
        }
        let mut ins: TVec<TValue> = tvec!(Tensor::from_shape(&[1, self.t, DIM], &x)?.into_tvalue());
        ins.extend(self.states.iter().cloned());
        let mut outs = self.enc.run(ins)?;
        let eo = outs.remove(0).into_tensor();
        self.states = outs;
        let eo = floats(&eo)?.to_vec();
        for frame in eo.chunks_exact(self.joiner_dim) {
            if let Some(name) = self.step(frame)? {
                return Ok(Some(name));
            }
        }
        Ok(None)
    }

    fn best(&self) -> &graph::Hyp {
        self.hyps.iter().max_by(|a, b| a.lp.total_cmp(&b.lp)).expect("at least one")
    }

    /// encoder 的一帧：每条假设过 decoder 和 joiner，取全体最好的 4 个接着走。
    fn step(&mut self, frame: &[f32]) -> Result<Option<String>> {
        let v = self.vocab;
        let prev = std::mem::take(&mut self.hyps);
        let mut lsm = vec![0f32; prev.len() * v];
        for (i, h) in prev.iter().enumerate() {
            let key = (h.ys[h.ys.len() - 2], h.ys[h.ys.len() - 1]);
            if !self.cache.contains_key(&key) {
                if self.cache.len() >= CACHE {
                    self.cache.clear();
                }
                let d = self.dec.run(tvec!(Tensor::from_shape(&[1, 2], &[key.0, key.1])?.into_tvalue()))?;
                self.cache.insert(key, floats(&d[0])?.to_vec());
            }
            let d = Tensor::from_shape(&[1, self.joiner_dim], &self.cache[&key])?;
            let e = Tensor::from_shape(&[1, self.joiner_dim], frame)?;
            let logit = self.joi.run(tvec!(e.into_tvalue(), d.into_tvalue()))?;
            lsm[i * v..(i + 1) * v].copy_from_slice(&log_softmax(floats(&logit[0])?));
        }
        let total: Vec<f32> = (0..lsm.len()).map(|k| lsm[k] + prev[k / v].lp as f32).collect();
        let mut idx: Vec<usize> = (0..total.len()).collect();
        idx.sort_by(|a, b| total[*b].total_cmp(&total[*a]));
        let mut next: Vec<graph::Hyp> = Vec::new();
        for &k in idx.iter().take(BEAM) {
            let mut h = prev[k / v].clone();
            let tok = (k % v) as i64;
            let mut bonus = 0f32;
            if tok != 0 && tok != self.unk {
                h.ys.push(tok);
                h.probs.push(lsm[k].exp());
                h.ntb = 0;
                let (s, c) = self.graph.forward(h.ctx, tok);
                bonus = s;
                h.ctx = c;
                if self.graph.is_root(c) {
                    h.ys = graph::BLANKS.to_vec();
                    h.probs.clear();
                }
            } else {
                h.ntb += 1;
            }
            h.lp = total[k] as f64 + bonus as f64;
            match next.iter_mut().find(|n| n.ys == h.ys) {
                Some(n) => n.lp = graph::logadd(n.lp, h.lp),
                None => next.push(h),
            }
        }
        self.hyps = next;
        let best = self.best();
        if let Some((name, level, thr)) = self.graph.matched(best.ctx) {
            let p = best.probs[best.probs.len() - level..].iter().sum::<f32>() / level as f32;
            if best.ntb > 1 && p >= thr {
                return Ok(Some(name.to_string()));
            }
        }
        Ok(None)
    }
}

fn floats(t: &Tensor) -> Result<&[f32]> {
    t.try_as_plain_ram()?.as_slice::<f32>()
}

fn log_softmax(x: &[f32]) -> Vec<f32> {
    let m = x.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let s = x.iter().map(|v| (v - m).exp()).sum::<f32>().ln() + m;
    x.iter().map(|v| v - s).collect()
}

/// 载入一个 ONNX：先改掉 tract 认错的 `Range`，批大小定成 1，`fixed` 里的输入定成给的形状。回它的元数据。
fn load(path: &Path, fixed: &[(&str, Vec<usize>)]) -> Result<(Plan, HashMap<String, String>)> {
    let mut onnx = tract_onnx::onnx();
    onnx.ignore_value_info = true;
    let bytes = std::fs::read(path).with_context(|| path.display().to_string())?;
    let mut proto = onnx.proto_model_for_read(&mut &bytes[..]).map_err(|e| anyhow!("{}: {e:?}", path.display()))?;
    drop(bytes);
    let meta = proto.metadata_props.iter().map(|p| (p.key.clone(), p.value.clone())).collect();
    if let Some(g) = proto.graph.as_mut() {
        fix_range(g)?;
    }
    let mut m = onnx.model_for_proto_model(&proto).map_err(|e| anyhow!("{}: {e:?}", path.display()))?;
    drop(proto);
    for i in 0..m.inputs.len() {
        let name = m.node(m.inputs[i].node).name.clone();
        let f = m.input_fact(i)?.clone();
        let dt = f.datum_type.concretize().ok_or_else(|| anyhow!("the type of {name} is not fixed"))?;
        let shape: Vec<usize> = match fixed.iter().find(|(n, _)| *n == name) {
            Some((_, s)) => s.clone(),
            None => f.shape.dims().map(|d| d.concretize().and_then(|d| d.to_i64().ok()).map_or(1, |v| v as usize)).collect(),
        };
        m = m.with_input_fact(i, InferenceFact::dt_shape(dt, &shape))?;
    }
    let plan = m.into_typed()?.into_optimized()?.into_runnable()?;
    Ok((plan, meta))
}

/// tract 0.23 推步长为负的 `Range` 的长度时算错，模型载不进。改写成同样的结果：
/// `Range(s, l, -1)` 等于 `s - Range(0, s - l, 1)`。encoder 里有 6 个。
fn fix_range(g: &mut pb::GraphProto) -> Result<usize> {
    let mut consts: HashMap<String, pb::TensorProto> = g.initializer.iter().map(|t| (t.name.clone(), t.clone())).collect();
    for n in &g.node {
        if n.op_type == "Constant" {
            if let Some(t) = n.attribute.iter().find(|a| a.name == "value").and_then(|a| a.t.clone()) {
                consts.insert(n.output[0].clone(), t);
            }
        }
    }
    let scalar = |t: &pb::TensorProto| -> Option<i64> {
        match t.data_type {
            7 => t.int64_data.first().copied().or_else(|| Some(i64::from_le_bytes(t.raw_data.get(..8)?.try_into().ok()?))),
            6 => t.int32_data.first().map(|v| *v as i64).or_else(|| Some(i32::from_le_bytes(t.raw_data.get(..4)?.try_into().ok()?) as i64)),
            _ => None,
        }
    };
    let mut nodes = Vec::with_capacity(g.node.len());
    let mut k = 0;
    for n in std::mem::take(&mut g.node) {
        let step = (n.op_type == "Range").then(|| consts.get(&n.input[2])).flatten();
        let Some(step) = step.filter(|t| scalar(t).is_some_and(|v| v < 0)) else {
            nodes.push(n);
            continue;
        };
        if scalar(step) != Some(-1) {
            bail!("the step of Range is not -1: {}", n.name);
        }
        let p = format!("/qing_range{k}");
        k += 1;
        let width = if step.data_type == 7 { 8 } else { 4 };
        let num = |name: &str, v: i64| pb::TensorProto {
            name: name.into(),
            data_type: step.data_type,
            raw_data: v.to_le_bytes()[..width].to_vec(),
            ..Default::default()
        };
        g.initializer.push(num(&format!("{p}_zero"), 0));
        g.initializer.push(num(&format!("{p}_one"), 1));
        let node = |op: &str, ins: [&str; 2], out: &str, name: &str| pb::NodeProto {
            op_type: op.into(),
            input: ins.iter().map(|s| s.to_string()).collect(),
            output: vec![out.into()],
            name: name.into(),
            ..Default::default()
        };
        let (s, l) = (n.input[0].as_str(), n.input[1].as_str());
        nodes.push(node("Sub", [s, l], &format!("{p}_count"), &format!("{p}_count")));
        nodes.push(pb::NodeProto {
            op_type: "Range".into(),
            input: vec![format!("{p}_zero"), format!("{p}_count"), format!("{p}_one")],
            output: vec![format!("{p}_up")],
            name: format!("{p}_up"),
            ..Default::default()
        });
        nodes.push(node("Sub", [s, &format!("{p}_up")], &n.output[0], &n.name));
    }
    g.node = nodes;
    Ok(k)
}
