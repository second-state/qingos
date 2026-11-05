//! 真的看图后端看一张图。走控制台加后端、绑角色的同一条路。
//! 要网、要 key，默认不跑：`cargo test -p qcore --test vision_real -- --ignored --nocapture`。
//! 默认是百炼新加坡区（地址在 docs/MODEL.md），key 读 QING_DASHSCOPE_KEY；型号读 QING_VISION_MODEL，不写是 qwen3-vl-plus。
//! 环境变量没有就读仓库根的 `.env`。key 不进仓库。

use qcore::model::{BackendEdit, ModelService};
use qcore::{Config, Store};
use std::sync::Arc;

fn env_opt(k: &str) -> Option<String> {
    std::env::var(k).ok().or_else(|| {
        let dotenv = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../.env")).ok()?;
        dotenv.lines().find_map(|l| l.strip_prefix(k)?.strip_prefix('=').map(|v| v.trim().to_string()))
    })
}

#[tokio::test]
#[ignore]
async fn see_a_photo() {
    let dir = std::env::temp_dir().join(format!("qing-vision-real-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut cfg = Config::default();
    cfg.model.backend = "mock".into();
    cfg.model.api_key_file = dir.join("model.key").to_string_lossy().into_owned();
    let store = Arc::new(Store::in_memory().unwrap());
    let main = qcore::model::from_config(&cfg.model).unwrap();
    let svc = ModelService::new(&cfg, main, Some(store));
    svc.save_backend(BackendEdit {
        name: "eyes".into(),
        backend: "openai".into(),
        model: env_opt("QING_VISION_MODEL").unwrap_or_else(|| "qwen3-vl-plus".into()),
        base_url: env_opt("QING_VISION_URL").unwrap_or_else(|| "https://dashscope-intl.aliyuncs.com/compatible-mode/v1".into()),
        key: Some(env_opt("QING_DASHSCOPE_KEY").expect("要设 QING_DASHSCOPE_KEY（环境变量或 .env）")),
        voice: None,
    })
    .unwrap();
    svc.bind_role("vision", vec!["eyes".into()]).unwrap();
    let jpeg = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../../apps/family/assets/sample-couple.jpg")).unwrap();
    let t = std::time::Instant::now();
    let answer = svc.see("user:test", &jpeg, "用一两句中文回答，不超过 50 个字：看到了什么").await.unwrap();
    println!("看图：{:?}，{} 字节的图，回答：{answer}", t.elapsed(), jpeg.len());
    assert!(!answer.is_empty());
    std::fs::remove_dir_all(&dir).ok();
}
