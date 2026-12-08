//! 断网时在本机把话认成字（ADR 0078）：和认唤醒词走同一条路（tract 加 fbank）。
//! 运行时连不上识别的后端时，让音频进程认这句的录音（`recognize` 命令）。
//!
//! 模型是 sherpa-onnx 的流式 zipformer transducer（试的是 `streaming-zipformer-zh-14M-2023-02-23`）。
//! 解码照 sherpa-onnx 的 `online-transducer-greedy-search-decoder.cc`：每帧取概率最大的 token，一帧最多出一个。

use super::fbank::{Fbank, DIM};
use super::{floats, load, Plan};
use anyhow::{anyhow, bail, Context, Result};
use std::collections::HashMap;
use std::path::Path;
use tract_onnx::prelude::*;

pub struct Recognizer {
    enc: Plan,
    dec: Plan,
    joi: Plan,
    zero: TVec<TValue>,
    states: TVec<TValue>,
    /// encoder 一次吃几帧、往前挪几帧。
    t: usize,
    shift: usize,
    unk: i64,
    tokens: Vec<String>,
    fbank: Fbank,
    feats: Vec<[f32; DIM]>,
    /// decoder 的上文。
    ys: Vec<i64>,
    context: usize,
    dec_out: Option<Tensor>,
}

impl Recognizer {
    /// 载入 `dir` 里的 `encoder.onnx`、`decoder.onnx`、`joiner.onnx`、`tokens.txt`。
    pub fn load(dir: &Path) -> Result<Recognizer> {
        let mut tokens = Vec::new();
        for l in std::fs::read_to_string(dir.join("tokens.txt")).context("tokens.txt")?.lines() {
            let mut it = l.split_whitespace();
            let (Some(t), Some(i)) = (it.next(), it.next().and_then(|i| i.parse::<usize>().ok())) else { continue };
            if tokens.len() <= i {
                tokens.resize(i + 1, String::new());
            }
            tokens[i] = t.to_string();
        }
        let unk = tokens.iter().position(|t| t == "<unk>").map_or(-1, |i| i as i64);
        let (dec, dmeta) = load(&dir.join("decoder.onnx"), &[("y", vec![1, 2])])?;
        let num = |m: &HashMap<String, String>, k: &str| -> Result<usize> {
            m.get(k).and_then(|v| v.parse().ok()).ok_or_else(|| anyhow!("模型的元数据里没有 {k}"))
        };
        let context = num(&dmeta, "context_size")?;
        if context != 2 {
            bail!("decoder 的 context_size 不是 2");
        }
        let (enc, meta) = load(&dir.join("encoder.onnx"), &[])?;
        let (joi, _) = load(&dir.join("joiner.onnx"), &[])?;
        let zero: TVec<TValue> = enc.model().input_outlets()?[1..]
            .iter()
            .map(|o| {
                let f = enc.model().outlet_fact(*o)?;
                let shape: Vec<usize> = f.shape.as_concrete().ok_or_else(|| anyhow!("encoder 的状态形状不定"))?.to_vec();
                Ok(Tensor::zero_dt(f.datum_type, &shape)?.into_tvalue())
            })
            .collect::<Result<_>>()?;
        Ok(Recognizer {
            enc,
            dec,
            joi,
            states: zero.clone(),
            zero,
            t: num(&meta, "T")?,
            shift: num(&meta, "decode_chunk_len")?,
            unk,
            tokens,
            fbank: Fbank::new(),
            feats: Vec::new(),
            ys: start(),
            context,
            dec_out: None,
        })
    }

    /// 从头再来。
    pub fn reset(&mut self) {
        self.fbank.reset();
        self.feats.clear();
        self.states = self.zero.clone();
        self.ys = start();
        self.dec_out = None;
    }

    /// 收一段 16 kHz 的样本（-1 到 1）。回这一段新认出的字。
    pub fn push(&mut self, samples: &[f32]) -> Result<String> {
        self.feats.extend(self.fbank.push(samples));
        let mut text = String::new();
        while self.feats.len() >= self.t {
            let x: Vec<f32> = self.feats[..self.t].iter().flatten().copied().collect();
            self.feats.drain(..self.shift);
            let mut ins: TVec<TValue> = tvec!(Tensor::from_shape(&[1, self.t, DIM], &x)?.into_tvalue());
            ins.extend(self.states.iter().cloned());
            let mut outs = self.enc.run(ins)?;
            let eo = outs.remove(0).into_tensor();
            // tract 把整数的状态（已经看过几帧）出成 TDim，输入要 i64：转回输入的类型。
            self.states = outs
                .into_iter()
                .zip(&self.zero)
                .map(|(o, z)| Ok(if o.datum_type() == z.datum_type() { o } else { o.cast_to_dt(z.datum_type())?.into_owned().into_tvalue() }))
                .collect::<Result<_>>()?;
            let dim = *eo.shape().last().ok_or_else(|| anyhow!("encoder 的输出没有形状"))?;
            for frame in floats(&eo)?.chunks_exact(dim) {
                if self.dec_out.is_none() {
                    let y = Tensor::from_shape(&[1, self.context], &self.ys[self.ys.len() - self.context..])?;
                    self.dec_out = Some(self.dec.run(tvec!(y.into_tvalue()))?.remove(0).into_tensor());
                }
                let e = Tensor::from_shape(&[1, dim], frame)?;
                let d = self.dec_out.clone().expect("刚算过");
                let logit = self.joi.run(tvec!(e.into_tvalue(), d.into_tvalue()))?;
                let logit = floats(&logit[0])?;
                let best = (0..logit.len()).max_by(|a, b| logit[*a].total_cmp(&logit[*b])).unwrap_or(0) as i64;
                if best != 0 && best != self.unk {
                    self.ys.push(best);
                    self.dec_out = None;
                    text.push_str(self.tokens.get(best as usize).map_or("", |s| s));
                }
            }
        }
        Ok(text)
    }
}

/// 认一段录音（16 kHz 的 WAV）。末尾补一段静音：最后几个字要后面的帧才出得来（sherpa-onnx 也这样）。
pub fn recognize_file(rec: &mut Recognizer, wav: &Path) -> Result<String> {
    /// 补多少秒静音。
    const TAIL_SECS: f32 = 0.66;
    let samples = crate::wav::read(wav, crate::SAMPLE_RATE)?;
    rec.reset();
    let mut text = rec.push(&samples)?;
    text.push_str(&rec.push(&crate::wav::silence(TAIL_SECS, crate::SAMPLE_RATE))?);
    Ok(text)
}

/// 开头的上文：sherpa-onnx 用 -1 和空白。decoder 把 -1 那一位算成零。
fn start() -> Vec<i64> {
    vec![-1, 0]
}
