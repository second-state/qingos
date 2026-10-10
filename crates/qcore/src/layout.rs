//! 版面：家的一种布局（docs/adr/0008）。版式加几个槽。
//! 槽指向一个 app 的某张 ref 常驻卡，或一个系统块。版式的名单归这里，app 只能选。

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};

use crate::store::Store;

/// 设置里存版面的键。值是 `Layout` 的 JSON。
pub const SETTING: &str = "screen.layout";

/// 版式：槽怎么摆。横屏竖屏各自有画法，屏自己换。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Style {
    /// 一列，从上到下。
    Stack,
    /// 第一个槽大，占一边；其余叠在另一边。竖屏时退成一列。
    Side,
    /// 第一个槽（照片）占上面一大块，其余排成一行在下面。竖屏时退成一列。
    Photo,
}

/// 槽里放什么。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Slot {
    /// 某个 app 的某张 ref 常驻卡。
    Card { app: String, ref_: String },
    /// 系统块：系统填内容，app 只写名字。
    Sys(SysBlock),
}

/// 系统块的名单。先只有两个。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SysBlock {
    Clock,
    Date,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Layout {
    pub style: Style,
    /// 清单里写 `"photo"`（自家的 ref）、`"sys:clock"`；设置里存的是 `"family:photo"`。
    pub slots: Vec<String>,
}

impl Layout {
    /// 清单里的槽没带 app 名：装的时候补上。
    pub fn for_app(&self, app: &str) -> Layout {
        Layout {
            style: self.style,
            slots: self.slots.iter().map(|s| if s.contains(':') { s.clone() } else { format!("{app}:{s}") }).collect(),
        }
    }

    pub fn check(&self) -> Result<()> {
        if self.slots.is_empty() || self.slots.len() > 6 {
            bail!("槽要一到六个");
        }
        for s in &self.slots {
            if let Some(name) = s.strip_prefix("sys:") {
                if sys_block(name).is_none() {
                    bail!("没有系统块 {name}（只有 clock / date）");
                }
            } else if s.is_empty() {
                bail!("槽不能空");
            }
        }
        Ok(())
    }

    pub fn slot(&self, i: usize) -> Option<Slot> {
        let s = self.slots.get(i)?;
        if let Some(name) = s.strip_prefix("sys:") {
            return sys_block(name).map(Slot::Sys);
        }
        let (app, ref_) = s.split_once(':')?;
        Some(Slot::Card { app: app.to_string(), ref_: ref_.to_string() })
    }

    pub fn parsed(&self) -> Vec<Slot> {
        (0..self.slots.len()).filter_map(|i| self.slot(i)).collect()
    }

    /// 现在该用哪个版面：设置里有就用设置的；没有就用第一个带建议版面的 app 的。都没有就是通用家。
    pub fn current(store: Option<&Store>, dirs: &crate::apps::AppDirs) -> Option<Layout> {
        if let Some(st) = store {
            if let Ok(Some(v)) = st.setting(SETTING) {
                if v.is_empty() {
                    return None;
                }
                if let Ok(l) = serde_json::from_str::<Layout>(&v) {
                    return Some(l);
                }
            }
        }
        crate::apps::installed(dirs).into_iter().find_map(|a| a.layout.map(|l| l.for_app(&a.name)))
    }

    pub fn save(&self, store: &Store) -> Result<()> {
        store.set_setting(SETTING, &serde_json::to_string(self)?)
    }
}

fn sys_block(name: &str) -> Option<SysBlock> {
    match name {
        "clock" => Some(SysBlock::Clock),
        "date" => Some(SysBlock::Date),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_slots_get_app_name() {
        let l: Layout = toml::from_str("style = \"side\"\nslots = [\"photo\", \"today\", \"sys:clock\"]").unwrap();
        assert_eq!(toml::from_str::<Layout>("style = \"photo\"\nslots = [\"a\"]").unwrap().style, Style::Photo);
        l.check().unwrap();
        let l = l.for_app("family");
        assert_eq!(l.slots, ["family:photo", "family:today", "sys:clock"]);
        assert_eq!(l.slot(0), Some(Slot::Card { app: "family".into(), ref_: "photo".into() }));
        assert_eq!(l.slot(2), Some(Slot::Sys(SysBlock::Clock)));
    }

    #[test]
    fn unknown_sys_block_is_refused() {
        let l = Layout { style: Style::Stack, slots: vec!["sys:weather".into()] };
        assert!(l.check().is_err());
        assert!(Layout { style: Style::Stack, slots: vec![] }.check().is_err());
    }

    #[test]
    fn setting_wins_over_manifest() {
        let dir = std::env::temp_dir().join(format!("qlayout-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let st = Store::open(dir.join("t.db").to_str().unwrap()).unwrap();
        let dirs = crate::apps::AppDirs { factory: dir.join("f"), user: dir.join("u") };
        assert_eq!(Layout::current(Some(&st), &dirs), None);
        let l = Layout { style: Style::Stack, slots: vec!["sys:clock".into()] };
        l.save(&st).unwrap();
        assert_eq!(Layout::current(Some(&st), &dirs), Some(l));
        st.set_setting(SETTING, "").unwrap();
        assert_eq!(Layout::current(Some(&st), &dirs), None);
    }
}
