//! 清单：擎的第二个 app。本地、可撤、有自己的数据。
//!
//! | 能力 | 档 | 干什么 |
//! |---|---|---|
//! | `list.add` | 本地可逆 | 加一样（撤销 = 去掉） |
//! | `list.remove` | 本地可逆 | 去掉一样（撤销 = 加回来） |
//! | `list.show` | 本地可逆 | 念一遍，给一张卡；卡上一个动作：清空 |
//!
//! 数据：`qing_app::data_dir("list")/list.json`——系统给的目录，设备上在状态盘，只有这个 app 的用户能写。

use qing_app::prelude::*;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

#[derive(Default, serde::Serialize, serde::Deserialize, Clone)]
struct Items {
    items: Vec<String>,
}

struct Shared {
    path: PathBuf,
    items: Mutex<Items>,
}

impl Shared {
    fn load() -> Arc<Shared> {
        let path = qing_app::data_dir("list").join("list.json");
        let items = std::fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        Arc::new(Shared {
            path,
            items: Mutex::new(items),
        })
    }
    fn save(&self, items: &Items) -> Result<()> {
        std::fs::write(&self.path, serde_json::to_string_pretty(items)?)?;
        Ok(())
    }
    fn card(&self, items: &Items, spoken: String) -> Card {
        let rows: Vec<ListItem> = items
            .items
            .iter()
            .map(|i| ListItem::new(i.clone()).key(i.clone()))
            .collect();
        Card::list(
            "list",
            format!("清单（{}）", items.items.len()),
            rows,
            spoken,
        )
        .with_actions(&[("clear", "清空")])
    }
}

fn spoken_items(items: &Items) -> String {
    if items.items.is_empty() {
        "清单是空的。".into()
    } else {
        let n = if items.items.len() == 2 {
            "两".to_string()
        } else {
            spoken::cn_num(items.items.len() as u64)
        };
        format!("清单上{n}样：{}。", items.items.join("、"))
    }
}

fn clean(s: &str) -> String {
    let s = s.trim().trim_end_matches(['。', '，', '吧', '了']).trim();
    // “清单加个面包”：量词不是东西的名字。
    ["一个", "一些", "一份", "个", "些"]
        .iter()
        .find_map(|w| s.strip_prefix(w).filter(|r| !r.is_empty()))
        .unwrap_or(s)
        .trim()
        .to_string()
}

// ---- 加 ----

struct Add(Arc<Shared>);

#[async_trait]
impl Capability for Add {
    fn spec(&self) -> ToolSpec {
        ToolSpec::new(
            "list.add",
            "往清单上加一样",
            json!({ "type": "object", "properties": { "item": { "type": "string", "description": "加什么" } }, "required": ["item"] }),
        )
        .risk(Risk::Local)
        .preview("清单加{item}")
        .intent("清单 加 {item:word}")
        .intent("加 {item:word} 到 清单")
        .intent("记得 买 {item:word}")
        .intent("买 {item:word}")
    }

    async fn call(&self, args: Value) -> Result<Outcome> {
        let item = args["item"]
            .as_str()
            .map(clean)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| anyhow!("加什么"))?;
        let mut items = self.0.items.lock().unwrap().clone();
        let already = items.items.contains(&item);
        if !already {
            items.items.push(item.clone());
            self.0.save(&items)?;
            *self.0.items.lock().unwrap() = items.clone();
        }
        let spoken = if already {
            format!("{item}已经在清单上了。")
        } else {
            format!("加了{item}。")
        };
        Ok(Outcome::with_card(
            json!({ "item": item, "added": !already, "count": items.items.len() }),
            format!("清单加了{item}"),
            if already {
                Effect::None
            } else {
                Effect::Reversible
            },
            self.0.card(&items, spoken),
        ))
    }

    async fn undo(&self, _args: &Value, result: &Value) -> Result<String> {
        let item = result["item"]
            .as_str()
            .ok_or_else(|| anyhow!("没记下加了什么"))?;
        let mut items = self.0.items.lock().unwrap().clone();
        items.items.retain(|i| i != item);
        self.0.save(&items)?;
        *self.0.items.lock().unwrap() = items;
        Ok(format!("清单去掉了{item}"))
    }
}

// ---- 去掉 ----

struct Remove(Arc<Shared>);

#[async_trait]
impl Capability for Remove {
    fn spec(&self) -> ToolSpec {
        ToolSpec::new(
            "list.remove",
            "从清单上去掉一样",
            json!({ "type": "object", "properties": { "item": { "type": "string" } }, "required": ["item"] }),
        )
        .risk(Risk::Local)
        .preview("清单去掉{item}")
        .intent("清单 去掉 {item:word}")
        .intent("{item:word} 买到 了")
        .intent("不用 买 {item:word}")
    }

    async fn call(&self, args: Value) -> Result<Outcome> {
        let item = args["item"]
            .as_str()
            .map(clean)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| anyhow!("去掉什么"))?;
        let mut items = self.0.items.lock().unwrap().clone();
        let had = items.items.iter().position(|i| *i == item);
        if let Some(pos) = had {
            items.items.remove(pos);
            self.0.save(&items)?;
            *self.0.items.lock().unwrap() = items.clone();
        }
        let spoken = if had.is_some() {
            format!("去掉了{item}。")
        } else {
            format!("清单上没有{item}。")
        };
        Ok(Outcome::with_card(
            json!({ "item": item, "removed": had.is_some(), "pos": had }),
            format!("清单去掉了{item}"),
            if had.is_some() {
                Effect::Reversible
            } else {
                Effect::None
            },
            self.0.card(&items, spoken),
        ))
    }

    async fn undo(&self, _args: &Value, result: &Value) -> Result<String> {
        let item = result["item"]
            .as_str()
            .ok_or_else(|| anyhow!("没记下去掉了什么"))?;
        let pos = result["pos"].as_u64().unwrap_or(u64::MAX) as usize;
        let mut items = self.0.items.lock().unwrap().clone();
        if !items.items.contains(&item.to_string()) {
            let at = pos.min(items.items.len());
            items.items.insert(at, item.to_string());
            self.0.save(&items)?;
            *self.0.items.lock().unwrap() = items;
        }
        Ok(format!("{item}加回清单了"))
    }
}

// ---- 念一遍 ----

struct Show(Arc<Shared>);

#[async_trait]
impl Capability for Show {
    fn spec(&self) -> ToolSpec {
        ToolSpec::new(
            "list.show",
            "念一遍清单",
            json!({ "type": "object", "properties": {} }),
        )
        .risk(Risk::Local)
        .intent("清单 上 有什么")
        .intent("念 清单")
        .intent("清单")
        .intent("要 买 什么")
    }

    async fn call(&self, _args: Value) -> Result<Outcome> {
        let items = self.0.items.lock().unwrap().clone();
        Ok(Outcome::with_card(
            json!({ "items": items.items }),
            format!("念了清单：{} 样", items.items.len()),
            Effect::None,
            self.0.card(&items, spoken_items(&items)),
        ))
    }
}

/// 卡上的动作"清空"。
async fn actions(app_bus: Bus, shared: Arc<Shared>) {
    let mut rx = app_bus.subscribe();
    loop {
        let ev = match rx.recv().await {
            Ok(ev) => ev,
            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
            Err(_) => break,
        };
        let Event::Action { key, item, .. } = ev else {
            continue;
        };
        // 点了一条（屏上点、手机上点、嘴上念）：这件做完了，划掉。
        if key == "item" {
            if let Some(name) = item {
                let mut items = shared.items.lock().unwrap().clone();
                let before = items.items.len();
                items.items.retain(|i| *i != name);
                if items.items.len() < before {
                    let _ = shared.save(&items);
                    let spoken = spoken_items(&items);
                    *shared.items.lock().unwrap() = items.clone();
                    app_bus.emit(Event::Pushed(shared.card(&items, format!("划掉了{name}。{spoken}"))));
                }
            }
            continue;
        }
        if key == "clear" {
            let items = Items::default();
            let _ = shared.save(&items);
            *shared.items.lock().unwrap() = items;
            app_bus.emit(Event::Pushed(Card::notice("list", "清单清空了")));
        }
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    let shared = Shared::load();
    qing_app::run(|app| {
        app.add(Add(shared.clone()));
        app.add(Remove(shared.clone()));
        app.add(Show(shared.clone()));
        tokio::spawn(actions(app.bus(), shared.clone()));
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measure_words_dropped() {
        assert_eq!(clean("个面包"), "面包");
        assert_eq!(clean("一些鸡蛋。"), "鸡蛋");
        assert_eq!(clean("个"), "个");
        assert_eq!(clean("牛奶"), "牛奶");
    }

    #[tokio::test]
    async fn add_remove_undo_persist() {
        let dir = std::env::temp_dir().join(format!("qing-list-test-{}", std::process::id()));
        std::env::set_var("QING_DATA_DIR", &dir);
        let s = Shared::load();
        let o = Add(s.clone())
            .call(json!({ "item": "牛奶" }))
            .await
            .unwrap();
        assert_eq!(o.effect, Effect::Reversible);
        Add(s.clone())
            .call(json!({ "item": "鸡蛋" }))
            .await
            .unwrap();
        assert_eq!(
            spoken_items(&s.items.lock().unwrap()),
            "清单上两样：牛奶、鸡蛋。"
        );
        let r = Remove(s.clone())
            .call(json!({ "item": "牛奶" }))
            .await
            .unwrap();
        Remove(s.clone()).undo(&json!({}), &r.result).await.unwrap();
        assert_eq!(s.items.lock().unwrap().items, vec!["牛奶", "鸡蛋"]);
        // 重新打开：数据还在。
        let s2 = Shared::load();
        assert_eq!(s2.items.lock().unwrap().items.len(), 2);
        let _ = std::fs::remove_dir_all(dir);
    }
}
