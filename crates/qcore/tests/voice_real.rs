//! 真的识别、合成后端走一个来回：合成一句，再识别回来。走控制台加后端、绑角色的同一条路。
//! 要网、要 key，默认不跑：`cargo test -p qcore --test voice_real -- --ignored --nocapture`。
//! 读 QING_AUDIO_URL、QING_AUDIO_KEY、QING_LISTEN_MODEL、QING_SPEAK_MODEL、QING_SPEAK_VOICE（可不写）：
//! 环境变量没有就读仓库根的 `.env`。地址和 key 不进仓库。

use qcore::model::{BackendEdit, ModelService};
use qcore::{Config, Store};
use std::sync::Arc;

fn env_opt(k: &str) -> Option<String> {
    std::env::var(k).ok().or_else(|| {
        let dotenv = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../.env")).ok()?;
        dotenv.lines().find_map(|l| l.strip_prefix(k)?.strip_prefix('=').map(|v| v.trim().to_string()))
    })
}

fn env(k: &str) -> String {
    env_opt(k).unwrap_or_else(|| panic!("要设 {k}（环境变量或 .env）"))
}

#[tokio::test]
#[ignore]
async fn speak_then_listen_round_trip() {
    let dir = std::env::temp_dir().join(format!("qing-voice-real-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut cfg = Config::default();
    cfg.model.backend = "mock".into();
    cfg.model.api_key_file = dir.join("model.key").to_string_lossy().into_owned();
    let store = Arc::new(Store::in_memory().unwrap());
    let main = qcore::model::from_config(&cfg.model).unwrap();
    let svc = ModelService::new(&cfg, main, Some(store));
    let (url, key) = (env("QING_AUDIO_URL"), env("QING_AUDIO_KEY"));
    let add = |name: &str, model: String, voice: Option<String>| {
        svc.save_backend(BackendEdit {
            name: name.into(),
            backend: "openai".into(),
            model,
            base_url: url.clone(),
            key: Some(key.clone()),
            voice,
        })
        .unwrap();
    };
    add("audio", env("QING_LISTEN_MODEL"), None);
    add("voice", env("QING_SPEAK_MODEL"), env_opt("QING_SPEAK_VOICE"));
    svc.bind_role("listen", vec!["audio".into()]).unwrap();
    svc.bind_role("speak", vec!["voice".into()]).unwrap();

    let said = "小黄鸭往前走三步，然后坐下。";
    let t = std::time::Instant::now();
    let mut wav = vec![];
    let mut first = None;
    svc.speak("user:test", said, &mut |b: &[u8]| {
        first.get_or_insert(t.elapsed());
        wav.extend_from_slice(b);
    })
    .await
    .unwrap();
    println!("合成：第一块 {:?}，一共 {:?}，{} 字节", first.unwrap(), t.elapsed(), wav.len());
    assert_eq!(&wav[..4], b"RIFF", "要 WAV");
    let path = dir.join("said.wav");
    std::fs::write(&path, &wav).unwrap();

    let t = std::time::Instant::now();
    let heard = svc.listen("user:test", &path).await.unwrap();
    println!("识别：{:?}，「{heard}」", t.elapsed());
    // 不查「小黄鸭」：四次里有一次识别成「小黄牙」（同音），这不是来回没走通。
    for w in ["往前走", "坐下"] {
        assert!(heard.contains(w), "识别回来的「{heard}」里没有「{w}」");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// 百炼的实时接口（ADR 0024）走一个来回：合成两句（第二句接着用第一条连接），再像人说话一样一百毫秒送一段，看说完以后多久出字。
/// 读 QING_DASHSCOPE_KEY；QING_DASHSCOPE_URL 可不写（默认北京）。
/// `cargo test -p qcore --test voice_real realtime -- --ignored --nocapture`
#[tokio::test]
#[ignore]
async fn realtime_speak_then_hear_live() {
    let dir = std::env::temp_dir().join(format!("qing-realtime-real-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut cfg = Config::default();
    cfg.model.backend = "mock".into();
    cfg.model.api_key_file = dir.join("model.key").to_string_lossy().into_owned();
    let svc = ModelService::new(&cfg, qcore::model::from_config(&cfg.model).unwrap(), Some(Arc::new(Store::in_memory().unwrap())));
    let url = env_opt("QING_DASHSCOPE_URL").unwrap_or_else(|| "wss://dashscope-intl.aliyuncs.com/api-ws/v1/realtime".into());
    let key = env("QING_DASHSCOPE_KEY");
    for (name, model) in [("hear", "qwen3-asr-flash-realtime"), ("say", "qwen3-tts-flash-realtime")] {
        svc.save_backend(BackendEdit { name: name.into(), backend: "realtime".into(), model: model.into(), base_url: url.clone(), key: Some(key.clone()), voice: None })
            .unwrap();
    }
    svc.bind_role("listen", vec!["hear".into()]).unwrap();
    svc.bind_role("speak", vec!["say".into()]).unwrap();
    assert!(svc.listen_streams());

    let mut wav = vec![];
    for said in ["小黄鸭往前走三步，", "然后坐下。"] {
        let t = std::time::Instant::now();
        let mut first = None;
        let mut part = vec![];
        svc.speak("user:test", said, &mut |b: &[u8]| {
            first.get_or_insert(t.elapsed());
            part.extend_from_slice(b);
        })
        .await
        .unwrap();
        println!("合成「{said}」：第一块 {:?}，一共 {:?}", first.unwrap(), t.elapsed());
        wav.extend_from_slice(&part[44..]);
    }
    // 24 kHz 变 16 kHz：每三个样本取两个（线性插值）。
    let s: Vec<i16> = wav.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b)).collect();
    let pcm: Vec<u8> = (0..s.len() * 2 / 3)
        .flat_map(|i| {
            let x = i as f32 * 1.5;
            let (a, f) = (x as usize, x.fract());
            let v = s[a] as f32 * (1.0 - f) + *s.get(a + 1).unwrap_or(&s[a]) as f32 * f;
            (v as i16).to_le_bytes()
        })
        .collect();
    let (tx, rx) = tokio::sync::mpsc::channel(400);
    let svc2 = svc.clone();
    let job = tokio::spawn(async move { svc2.listen_stream("user:test", rx).await });
    for chunk in pcm.chunks(3200) {
        tx.send(chunk.to_vec()).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let t = std::time::Instant::now();
    drop(tx);
    let heard = job.await.unwrap().unwrap();
    println!("边听边认：说完以后 {:?} 出字，「{heard}」", t.elapsed());
    for w in ["往前走", "坐下"] {
        assert!(heard.contains(w), "识别回来的「{heard}」里没有「{w}」");
    }
    let _ = std::fs::remove_dir_all(&dir);
}
