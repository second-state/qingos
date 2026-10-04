//! 嘴：文字变声音。直接用 sherpa 的 C 接口（sherpa-rs 0.6.8 的 VITS 封装会把规则文件的
//! 字符串提前释放，所以这里自己拿着这些字符串的所有权）。

use crate::Models;
use anyhow::{bail, Result};
use std::ffi::CString;

pub struct Mouth {
    tts: *const sherpa_rs_sys::SherpaOnnxOfflineTts,
    /// 说话人。aishell3 是多说话人模型，换个号就换个声音。
    pub speaker: i32,
    pub speed: f32,
    // 配置里的字符串要活得比 tts 久。
    _strings: Vec<CString>,
}

pub struct Speech {
    pub samples: Vec<f32>,
    pub sample_rate: u32,
}

impl Mouth {
    pub fn new(models: &Models) -> Result<Self> {
        let dir = models.tts();
        let melo = dir.join("dict").is_dir();
        let c = |f: &str| CString::new(dir.join(f).to_string_lossy().as_bytes()).unwrap();
        let model = c("model.onnx");
        let lexicon = c("lexicon.txt");
        let tokens = c("tokens.txt");
        let empty = CString::new("").unwrap();
        // MeloTTS 要 jieba 的词典目录；aishell3 不要。
        let dict_dir = if melo { c("dict") } else { empty.clone() };
        let provider = CString::new("cpu").unwrap();
        let rule_fsts = CString::new(
            ["phone.fst", "date.fst", "number.fst", "new_heteronym.fst"]
                .iter()
                .filter(|f| dir.join(f).exists())
                .map(|f| dir.join(f).to_string_lossy().to_string())
                .collect::<Vec<_>>()
                .join(","),
        )
        .unwrap();
        let rule_fars = if dir.join("rule.far").exists() {
            c("rule.far")
        } else {
            empty.clone()
        };

        // SAFETY: 全零的配置是合法起点；所有指针指向下面 _strings 里保存的 CString，
        // 它们和 tts 一样长寿。
        let tts = unsafe {
            let mut cfg: sherpa_rs_sys::SherpaOnnxOfflineTtsConfig = std::mem::zeroed();
            cfg.model.vits.model = model.as_ptr();
            cfg.model.vits.lexicon = lexicon.as_ptr();
            cfg.model.vits.tokens = tokens.as_ptr();
            cfg.model.vits.data_dir = empty.as_ptr();
            cfg.model.vits.dict_dir = dict_dir.as_ptr();
            cfg.model.vits.noise_scale = 0.667;
            cfg.model.vits.noise_scale_w = 0.8;
            cfg.model.vits.length_scale = 1.0;
            cfg.model.num_threads = 2;
            cfg.model.provider = provider.as_ptr();
            cfg.model.debug = std::env::var_os("QING_SENSE_DEBUG").is_some() as i32;
            cfg.rule_fsts = rule_fsts.as_ptr();
            cfg.rule_fars = rule_fars.as_ptr();
            cfg.max_num_sentences = 1;
            cfg.silence_scale = 0.2;
            sherpa_rs_sys::SherpaOnnxCreateOfflineTts(&cfg)
        };
        if tts.is_null() {
            bail!("合成模型起不来（看上面 sherpa 的提示）");
        }
        Ok(Mouth {
            tts,
            speaker: if melo { 0 } else { 66 },
            speed: 1.0,
            _strings: vec![
                model, lexicon, tokens, empty, dict_dir, provider, rule_fsts, rule_fars,
            ],
        })
    }

    pub fn say(&mut self, text: &str) -> Result<Speech> {
        let text = CString::new(text)?;
        // SAFETY: tts 由 new 创建、drop 释放；返回的音频用完立刻释放。
        unsafe {
            let audio = sherpa_rs_sys::SherpaOnnxOfflineTtsGenerate(
                self.tts,
                text.as_ptr(),
                self.speaker,
                self.speed,
            );
            if audio.is_null() {
                bail!("合成失败");
            }
            let n = (*audio).n.max(0) as usize;
            let samples = std::slice::from_raw_parts((*audio).samples, n).to_vec();
            let sample_rate = (*audio).sample_rate as u32;
            sherpa_rs_sys::SherpaOnnxDestroyOfflineTtsGeneratedAudio(audio);
            Ok(Speech {
                samples,
                sample_rate,
            })
        }
    }
}

impl Drop for Mouth {
    fn drop(&mut self) {
        // SAFETY: 只释放一次。
        unsafe { sherpa_rs_sys::SherpaOnnxDestroyOfflineTts(self.tts) }
    }
}

// SAFETY: 只在一个线程里用。
unsafe impl Send for Mouth {}
