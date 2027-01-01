//! 真的搜索后端搜一句话。走控制台加后端、绑角色的同一条路。
//! 要网、要 key，默认不跑：`cargo test -p qcore --test search_real -- --ignored --nocapture`。
//! 默认是百炼新加坡区（地址在 docs/MODEL.md），key 读 QING_DASHSCOPE_KEY；型号读 QING_SEARCH_MODEL，不写是 qwen3.7-plus。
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
async fn search_the_web() {
    let dir = std::env::temp_dir().join(format!("qing-search-real-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut cfg = Config::default();
    cfg.model.backend = "mock".into();
    cfg.model.api_key_file = dir.join("model.key").to_string_lossy().into_owned();
    let store = Arc::new(Store::in_memory().unwrap());
    let main = qcore::model::from_config(&cfg.model).unwrap();
    let svc = ModelService::new(&cfg, main, Some(store));
    svc.save_backend(BackendEdit {
        name: "web".into(),
        backend: "dashscope".into(),
        model: env_opt("QING_SEARCH_MODEL").unwrap_or_else(|| "qwen3.7-plus".into()),
        base_url: env_opt("QING_SEARCH_URL").unwrap_or_else(|| "https://dashscope-intl.aliyuncs.com".into()),
        key: Some(env_opt("QING_DASHSCOPE_KEY").expect("要设 QING_DASHSCOPE_KEY（环境变量或 .env）")),
        voice: None,
    })
    .unwrap();
    svc.bind_role("search", vec!["web".into()]).unwrap();
    let t = std::time::Instant::now();
    let found = svc.search("user:test", "杭州西湖的面积是多少平方公里").await.unwrap();
    println!("搜：{:?}，用量 {:?}\n回答：{}\n网页：{:#?}", t.elapsed(), found.usage, found.answer, found.pages);
    assert!(!found.answer.is_empty() && !found.pages.is_empty(), "要有回答，也要有网页");
    std::fs::remove_dir_all(&dir).ok();
}
