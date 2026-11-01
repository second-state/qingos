//! 真的识别、合成后端走一个来回：合成一句，再识别回来。走控制台加后端、绑角色的同一条路。
//! 要网、要 key，默认不跑：
//!   QING_AUDIO_URL=https://…/v1 QING_AUDIO_KEY=… QING_LISTEN_MODEL=… QING_SPEAK_MODEL=… [QING_SPEAK_VOICE=…] \
//!   cargo test -p qcore --test voice_real -- --ignored --nocapture
//! 地址和 key 只在环境变量里，不进仓库。

use qcore::model::{BackendEdit, ModelService};
use qcore::{Config, Store};
use std::sync::Arc;

fn env(k: &str) -> String {
    std::env::var(k).unwrap_or_else(|_| panic!("要设 {k}"))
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
    add("voice", env("QING_SPEAK_MODEL"), std::env::var("QING_SPEAK_VOICE").ok());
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
    for w in ["小黄鸭", "坐下"] {
        assert!(heard.contains(w), "识别回来的「{heard}」里没有「{w}」");
    }
    let _ = std::fs::remove_dir_all(&dir);
}
