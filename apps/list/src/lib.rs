//! 清单：擎的第二个 app。本地、可撤、有自己的数据。能力：`list.add`、`list.remove`、`list.show`，都是本地可逆。
//! 数据：`host::data_write("list", json)`，运行时存在这个 app 的数据目录里。

use qapp::prelude::*;
use std::sync::Mutex;

#[derive(Default, serde::Serialize, serde::Deserialize, Clone)]
struct Items {
    items: Vec<String>,
}

static ITEMS: Mutex<Option<Items>> = Mutex::new(None);

fn load() -> Items {
    let mut g = ITEMS.lock().unwrap();
    if g.is_none() {
        *g = Some(host::data_read("list").and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default());
    }
    g.clone().unwrap_or_default()
}

fn save(items: &Items) -> Result<()> {
    host::data_write("list", &serde_json::to_vec(items)?)?;
    *ITEMS.lock().unwrap() = Some(items.clone());
    Ok(())
}

fn card(items: &Items, spoken: String) -> Card {
    let rows: Vec<ListItem> = items.items.iter().map(|i| ListItem::new(i.clone()).key(i.clone())).collect();
    Card::list("list", format!("清单（{}）", items.items.len()), rows, spoken).with_actions(&[("clear", "清空")])
}

fn cn_num(n: u64) -> String {
    const D: [&str; 10] = ["零", "一", "二", "三", "四", "五", "六", "七", "八", "九"];
    match n {
        0..=9 => D[n as usize].to_string(),
        10 => "十".into(),
        11..=19 => format!("十{}", D[(n % 10) as usize]),
        20..=99 if n.is_multiple_of(10) => format!("{}十", D[(n / 10) as usize]),
        20..=99 => format!("{}十{}", D[(n / 10) as usize], D[(n % 10) as usize]),
        _ => n.to_string(),
    }
}

fn spoken_items(items: &Items) -> String {
    if items.items.is_empty() {
        "清单是空的。".into()
    } else {
        let n = if items.items.len() == 2 { "两".to_string() } else { cn_num(items.items.len() as u64) };
        format!("清单上{n}样：{}。", items.items.join("、"))
    }
}

fn clean(s: &str) -> String {
    let s = s.trim().trim_end_matches(['。', '，', '吧', '了']).trim();
    ["一个", "一些", "一份", "个", "些"]
        .iter()
        .find_map(|w| s.strip_prefix(w).filter(|r| !r.is_empty()))
        .unwrap_or(s)
        .trim()
        .to_string()
}

struct Add;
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
        // 「帮我记一下：买牛奶」：内核记忆有「记一下 {话}」，字面三个字；这两条更长，才抢得过它。
        .intent("记一下 买 {item:word}")
        .intent("记住 买 {item:word}")
        .intent("买 {item:word}")
    }
    fn call(&self, args: Value) -> Result<Outcome> {
        let item = args["item"].as_str().map(clean).filter(|s| !s.is_empty()).ok_or_else(|| anyhow!("加什么"))?;
        let mut items = load();
        let already = items.items.contains(&item);
        if !already {
            items.items.push(item.clone());
            save(&items)?;
        }
        let spoken = if already { format!("{item}已经在清单上了。") } else { format!("加了{item}。") };
        Ok(Outcome::with_card(
            json!({ "item": item, "added": !already, "count": items.items.len() }),
            format!("清单加了{item}"),
            if already { Effect::None } else { Effect::Reversible },
            card(&items, spoken),
        ))
    }
    fn undo(&self, _args: &Value, result: &Value) -> Result<String> {
        let item = result["item"].as_str().ok_or_else(|| anyhow!("没记下加了什么"))?;
        let mut items = load();
        items.items.retain(|i| i != item);
        save(&items)?;
        Ok(format!("清单去掉了{item}"))
    }
}

struct Remove;
impl Capability for Remove {
    fn spec(&self) -> ToolSpec {
        ToolSpec::new("list.remove", "从清单上去掉一样", json!({ "type": "object", "properties": { "item": { "type": "string" } }, "required": ["item"] }))
            .risk(Risk::Local)
            .preview("清单去掉{item}")
            .intent("清单 去掉 {item:word}")
            .intent("{item:word} 买到 了")
            .intent("不用 买 {item:word}")
    }
    fn call(&self, args: Value) -> Result<Outcome> {
        let item = args["item"].as_str().map(clean).filter(|s| !s.is_empty()).ok_or_else(|| anyhow!("去掉什么"))?;
        let mut items = load();
        let had = items.items.iter().position(|i| *i == item);
        if let Some(pos) = had {
            items.items.remove(pos);
            save(&items)?;
        }
        let spoken = if had.is_some() { format!("去掉了{item}。") } else { format!("清单上没有{item}。") };
        Ok(Outcome::with_card(
            json!({ "item": item, "removed": had.is_some(), "pos": had }),
            format!("清单去掉了{item}"),
            if had.is_some() { Effect::Reversible } else { Effect::None },
            card(&items, spoken),
        ))
    }
    fn undo(&self, _args: &Value, result: &Value) -> Result<String> {
        let item = result["item"].as_str().ok_or_else(|| anyhow!("没记下去掉了什么"))?;
        let pos = result["pos"].as_u64().unwrap_or(u64::MAX) as usize;
        let mut items = load();
        if !items.items.contains(&item.to_string()) {
            let at = pos.min(items.items.len());
            items.items.insert(at, item.to_string());
            save(&items)?;
        }
        Ok(format!("{item}加回清单了"))
    }
}

struct Show;
impl Capability for Show {
    fn spec(&self) -> ToolSpec {
        ToolSpec::new("list.show", "念一遍清单", json!({ "type": "object", "properties": {} }))
            .risk(Risk::Local)
            .intent("清单 上 有什么")
            .intent("念 清单")
            .intent("清单")
            .intent("要 买 什么")
    }
    fn call(&self, _args: Value) -> Result<Outcome> {
        let items = load();
        Ok(Outcome::with_card(json!({ "items": items.items }), format!("念了清单：{} 样", items.items.len()), Effect::None, card(&items, spoken_items(&items))))
    }
}

/// 卡上的动作：点了一条就划掉；「清空」清空。
fn on_event(ev: &Value) {
    if ev["kind"] != "action" {
        return;
    }
    let key = ev["key"].as_str().unwrap_or("");
    if key == "item" {
        if let Some(name) = ev["item"].as_str() {
            let mut items = load();
            let before = items.items.len();
            items.items.retain(|i| i != name);
            if items.items.len() < before && save(&items).is_ok() {
                let spoken = spoken_items(&items);
                host::push(card(&items, format!("划掉了{name}。{spoken}")));
            }
        }
    } else if key == "clear" && save(&Items::default()).is_ok() {
        host::push(Card::notice("list", "清单清空了"));
    }
}

qapp::main!(|app| {
    app.add(Add);
    app.add(Remove);
    app.add(Show);
    app.on_event(on_event);
});

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_remove_undo() {
        super::qinit();
        let o = Add.call(json!({ "item": "牛奶" })).unwrap();
        assert_eq!(o.effect, Effect::Reversible);
        Add.call(json!({ "item": "个鸡蛋" })).unwrap();
        assert_eq!(spoken_items(&load()), "清单上两样：牛奶、鸡蛋。");
        let r = Remove.call(json!({ "item": "牛奶" })).unwrap();
        Remove.undo(&json!({}), &r.result).unwrap();
        assert_eq!(load().items, vec!["牛奶", "鸡蛋"]);
        // 走一遍 ABI 那层的分发。
        let out = qapp::__call(br#"{"method":"tools/list"}"#);
        let v: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(v["result"]["tools"].as_array().unwrap().len(), 3);
    }
}
