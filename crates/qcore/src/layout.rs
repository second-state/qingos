//! 版面：家的一种布局（docs/adr/0008）。几个槽加怎么摆：格子（grid）或坐标（coords）。
//! 槽指向一个 app 的某张 ref 常驻卡，或一个系统块。系统现成的几种格子的名单归这里，app 只能选。

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};

use crate::store::Store;

/// 设置里存版面的键。值有三种：空串是明确要通用家；`{"app":"family","name":"时间优先"}` 是指着某个 app 清单里的版面
/// （画的时候再去清单取，app 更新了跟着变）；别的是一份完整的 `Layout` JSON。
pub const SETTING: &str = "screen.layout";

/// 设置里指着的那个版面：哪个 app 的哪个名字。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayoutRef {
    pub app: String,
    pub name: String,
}

impl LayoutRef {
    pub fn save(&self, store: &Store) -> Result<()> {
        store.set_setting(SETTING, &serde_json::to_string(self)?)
    }

    /// 到装着的 app 里找：清单里同名的那份，槽补上 app 名。
    pub fn resolve(&self, dirs: &crate::apps::AppDirs) -> Option<Layout> {
        crate::apps::installed(dirs)
            .into_iter()
            .find(|a| a.name == self.app)
            .and_then(|a| a.layouts.iter().find(|l| l.name.as_deref() == Some(self.name.as_str())).map(|l| l.for_app(&a.name)))
    }
}

/// 格子：槽怎么摆。一小段数据，不是代码。系统现成的三种（`BUILTIN`，写 `grid = "side"`），镜像的 qing.toml 和 app 清单也能自己写。
/// 一个节点是下面五种之一（TOML 里写字段名就行，`w` 是在一行里占几分，默认 1）：
/// - `row = [...]` 一行，从左到右；竖屏时画成一列
/// - `col = [...]` 一列，从上到下
/// - `slot = 1` 第几个槽（从 1 数）；`big = true` 画大的；`look` 是画法：card（带框，默认）、plain（裸字，没框）、
///   hero（kv 卡：键大字，值在下面）、button（一个大按钮，点了把那张卡弹出来看）；`scale` 字放大几倍（裸字和图）；
///   `tint` 底色（主题色的名字、"#rrggbb" 或 "none"，给 card / hero / button）；`color` 字的颜色（plain / hero 的大字、button 的字）；`label` 按钮上的字；
///   `icon` 图标的名字（button 画在左边，hero 画在小标题那一行：pill / bell / clock / person / list / image / home / settings / apps / wifi / shield）；`rows` 清单卡最多画几条，多的点开看
/// - `text = "……"` 一行静态字（产品自己的话）；`scale` 字放大几倍
/// - `line = true` 一条细线
/// - `photo = 1` 第几个槽的图铺满，`over = [...]` 叠在图上，字用亮色：`shade = "bottom"`（默认）是一行叠在下半截，
///   `shade = "left"` 是一列叠在左边，`shade = "none"` 是图当底图、整棵树叠在上面（字不变亮，图上蒙一层纸色）；槽里没图就退成一列
/// - `rest = "col"` 或 `"row"` 还没摆的槽，按列或按行
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Node {
    Row {
        row: Vec<Node>,
        #[serde(default = "one", skip_serializing_if = "is_one")]
        w: f32,
    },
    Col {
        col: Vec<Node>,
        #[serde(default = "one", skip_serializing_if = "is_one")]
        w: f32,
    },
    Photo {
        photo: usize,
        #[serde(default)]
        over: Vec<Node>,
        #[serde(default, skip_serializing_if = "Shade::is_bottom")]
        shade: Shade,
        #[serde(default = "one", skip_serializing_if = "is_one")]
        w: f32,
    },
    Slot {
        slot: usize,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        big: bool,
        #[serde(default, skip_serializing_if = "Look::is_card")]
        look: Look,
        #[serde(default = "one", skip_serializing_if = "is_one")]
        scale: f32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tint: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        color: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        icon: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rows: Option<usize>,
        /// 点了去 app 的一页：`go = "wardmend/scan"`（app 名/页的地址）。按钮（`look = "button"`）写了不弹卡；hero 写了才能点。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        go: Option<String>,
        #[serde(default = "one", skip_serializing_if = "is_one")]
        w: f32,
    },
    Text {
        text: String,
        #[serde(default = "one", skip_serializing_if = "is_one")]
        scale: f32,
        #[serde(default = "one", skip_serializing_if = "is_one")]
        w: f32,
    },
    Line {
        line: bool,
        #[serde(default = "one", skip_serializing_if = "is_one")]
        w: f32,
    },
    Rest {
        rest: Rest,
        #[serde(default = "one", skip_serializing_if = "is_one")]
        w: f32,
    },
}

/// 照片上的遮罩和叠层在哪边。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Shade {
    #[default]
    Bottom,
    Left,
    None,
}

impl Shade {
    fn is_bottom(&self) -> bool {
        *self == Shade::Bottom
    }
}

/// 一个槽的画法。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Look {
    #[default]
    Card,
    Plain,
    Hero,
    Button,
}

impl Look {
    fn is_card(&self) -> bool {
        *self == Look::Card
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Rest {
    Col,
    Row,
}

fn one() -> f32 {
    1.0
}
fn is_one(w: &f32) -> bool {
    *w == 1.0
}

impl Node {
    pub fn w(&self) -> f32 {
        match self {
            Node::Row { w, .. } | Node::Col { w, .. } | Node::Photo { w, .. } | Node::Slot { w, .. } | Node::Rest { w, .. } | Node::Text { w, .. } | Node::Line { w, .. } => *w,
        }
    }

    /// 这棵树里直接点名的槽号（从 1 数）。
    pub fn named(&self, out: &mut Vec<usize>) {
        match self {
            Node::Row { row: kids, .. } | Node::Col { col: kids, .. } => kids.iter().for_each(|k| k.named(out)),
            Node::Photo { photo, over, .. } => {
                out.push(*photo);
                over.iter().for_each(|k| k.named(out));
            }
            Node::Slot { slot, .. } => out.push(*slot),
            Node::Rest { .. } | Node::Text { .. } | Node::Line { .. } => {}
        }
    }

    fn check(&self, n: usize) -> Result<()> {
        let mut named = Vec::new();
        self.named(&mut named);
        for i in &named {
            if *i == 0 || *i > n {
                bail!("the grid names slot {i}, but there are only {n}");
            }
        }
        Ok(())
    }
}

/// 系统现成的三种格子。名字写在 `grid = "side"`。
pub const BUILTIN: [(&str, &str); 3] = [
    // 一列，从上到下。
    ("stack", r#"rest = "col""#),
    // 第一个槽大，占 3/5；其余叠在另一边。
    ("side", r#"row = [{ slot = 1, big = true, w = 3 }, { rest = "col", w = 2 }]"#),
    // 第一个槽的图铺满，其余一行叠在图下半截。
    ("photo", r#"photo = 1
over = [{ rest = "row" }]"#),
];

pub fn builtin(name: &str) -> Option<Node> {
    BUILTIN.iter().find(|(n, _)| *n == name).and_then(|(_, t)| toml::from_str(t).ok())
}

/// 版面的 `grid`：现成的名字，或自己写的树。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Grid {
    Named(String),
    Own(Node),
}

/// 槽里放什么。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Slot {
    /// 某个 app 的某张 ref 常驻卡。
    Card { app: String, ref_: String },
    /// 系统块：系统填内容，app 只写名字。
    Sys(SysBlock),
}

/// 系统块的名单。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SysBlock {
    Clock,
    /// 「10 月 11 日 · 周日」。
    Date,
    /// 「2026年10月11日 星期日」。
    DateFull,
    /// 跑着的整屏 app，一格一个，有封面画封面（ADR 0033）。只在家只列整屏 app 时画（`[screen] home = "full"`）。
    Full,
    /// 设置的入口：齿轮和「设置」，点了进系统设置。字跟着系统的语言。唯一能点的系统块（ADR 0008 的补）。
    Settings,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Layout {
    /// 给人看的名字：清单里带几个版面时，设置里按名字选。比如「时间优先」。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// 坐标：一个一个元素按坐标摆（`Design`）。写文件名（app 目录或产品目录下的 TOML），读配置时读进来。
    /// 和 `grid` 二选一。按坐标摆的版面占满整屏，系统栏收起。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coords: Option<DesignRef>,
    /// 格子：现成的名字（`grid = "side"`），或自己写的行、列、槽（`grid = { row = [...] }`）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grid: Option<Grid>,
    /// 家占整屏时顶上那行小字开头的名字。没写是「擎」；写 `head = ""` 就不写名字（产品不想露系统的名字）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
    /// 不在家时多久没人碰屏就回家（秒）。没写照 `[screen] idle_home_secs`（默认 60）；写 0 是不回。
    /// 产品自己定：桌屏要回家（爸妈误触），查东西的盒子不要（人在看结果）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idle_home_secs: Option<u64>,
    /// 清单里写 `"photo"`（自家的 ref）、`"sys:clock"`；设置里存的是 `"family:photo"`。
    pub slots: Vec<String>,
}

impl Layout {
    /// 清单里的槽没带 app 名：装的时候补上。
    pub fn for_app(&self, app: &str) -> Layout {
        Layout {
            name: self.name.clone(),
            head: self.head.clone(),
            idle_home_secs: self.idle_home_secs,
            coords: self.coords.clone(),
            grid: self.grid.clone(),
            slots: self.slots.iter().map(|s| if s.contains(':') { s.clone() } else { format!("{app}:{s}") }).collect(),
        }
    }

    pub fn check(&self) -> Result<()> {
        if self.slots.is_empty() || self.slots.len() > 8 {
            bail!("a layout must have one to eight slots");
        }
        if let Some(d) = &self.coords {
            if self.grid.is_some() {
                bail!("write coords or grid, not both");
            }
            if let DesignRef::Loaded(d) = d {
                d.check()?;
            }
            return self.check_slots();
        }
        match &self.grid {
            None => bail!("grid or coords is necessary (the old names template, style, design, preset are not valid since 11-27, ADR 0057)"),
            Some(Grid::Named(name)) => {
                if builtin(name).is_none() {
                    bail!("there is no grid {name} (only stack / side / photo)");
                }
            }
            Some(Grid::Own(t)) => t.check(self.slots.len())?,
        }
        self.check_slots()
    }

    fn check_slots(&self) -> Result<()> {
        for s in &self.slots {
            if let Some(name) = s.strip_prefix("sys:") {
                if sys_block(name).is_none() {
                    bail!("there is no system block {name} (only clock / date / date-full / full / settings)");
                }
            } else if s.is_empty() {
                bail!("a slot cannot be empty");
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

    /// 从 TOML 读一份版面并检查。清单和 qing.toml 之外，测试也用。
    pub fn from_toml(text: &str) -> Result<Layout> {
        let l: Layout = toml::from_str(text)?;
        l.check()?;
        Ok(l)
    }

    /// 格子的树：自己写的，或现成的那份。
    pub fn tree(&self) -> Node {
        match &self.grid {
            Some(Grid::Own(t)) => Some(t.clone()),
            Some(Grid::Named(n)) => builtin(n),
            None => None,
        }
        .unwrap_or_else(|| builtin("stack").unwrap())
    }

    pub fn parsed(&self) -> Vec<Slot> {
        (0..self.slots.len()).filter_map(|i| self.slot(i)).collect()
    }

    /// 现在该用哪个版面：设置里有就用设置的；没有用镜像 qing.toml 写的；再没有用第一个带建议版面的 app 的。都没有就是通用家。
    pub fn current(store: Option<&Store>, product: Option<&Layout>, dirs: &crate::apps::AppDirs) -> Option<Layout> {
        if let Some(st) = store {
            if let Ok(Some(v)) = st.setting(SETTING) {
                if v.is_empty() {
                    return None;
                }
                if let Ok(r) = serde_json::from_str::<LayoutRef>(&v) {
                    // 指着的 app 卸了、版面改名了：当没设，往下退。
                    if let Some(l) = r.resolve(dirs) {
                        return Some(l);
                    }
                } else if let Ok(l) = serde_json::from_str::<Layout>(&v) {
                    // 键是改名前的（style、template、design）：读出来什么摆法都没有，当没设，往下退。
                    if l.check().is_ok() {
                        return Some(l);
                    }
                }
            }
        }
        if let Some(p) = product {
            return Some(p.clone());
        }
        crate::apps::installed(dirs).into_iter().find_map(|a| a.layouts.first().map(|l| l.for_app(&a.name)))
    }

    pub fn save(&self, store: &Store) -> Result<()> {
        store.set_setting(SETTING, &serde_json::to_string(self)?)
    }

    /// 装了一个带版面的 app 之后（ADR 0008 补记）。`first`：它清单里的第一个版面；`before`：装之前在用的家（None 是通用家）。
    /// 用它：存它的第一个版面。不用：设置里还没有的话，把装之前的家存下来定住，后装的 app 换不掉它。
    pub fn after_install(store: &Store, app: &str, first: &Layout, use_it: bool, before: Option<&Layout>) -> Result<()> {
        if use_it {
            return match &first.name {
                Some(n) => LayoutRef { app: app.to_string(), name: n.clone() }.save(store),
                None => first.for_app(app).save(store),
            };
        }
        if store.setting(SETTING)?.is_some() {
            return Ok(());
        }
        match before {
            Some(l) => l.save(store),
            None => store.set_setting(SETTING, ""),
        }
    }
}

/// 版面的坐标：写的是文件名，读配置时读成 `Design`。设置里存的是读好的。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum DesignRef {
    Loaded(Box<Design>),
    File(String),
}

impl DesignRef {
    pub fn get(&self) -> Option<&Design> {
        match self {
            DesignRef::Loaded(d) => Some(d),
            DesignRef::File(_) => None,
        }
    }

    /// app 清单里的：文件相对 app 目录，图片从 app 目录的 assets/ 里找。
    pub fn load(&self, app_dir: &std::path::Path) -> Result<DesignRef> {
        self.load_in(app_dir, &app_dir.join("assets"))
    }

    /// 镜像 qing.toml 的 `[screen.layout]` 里的：文件相对 qing.toml 所在的目录，图片在坐标文件旁边的 assets/ 里
    /// （产品目录写 `coords = "home/home.toml"`，图放 `home/assets/`）。
    pub fn load_beside(&self, base: &std::path::Path) -> Result<DesignRef> {
        let DesignRef::File(name) = self else { return Ok(self.clone()) };
        let assets = base.join(name).parent().map(|p| p.join("assets")).unwrap_or_else(|| base.join("assets"));
        self.load_in(base, &assets)
    }

    /// 读文件：`name` 和夜里的那份（`night`）都相对 `base`；图片从 `assets` 里找。
    fn load_in(&self, base: &std::path::Path, assets: &std::path::Path) -> Result<DesignRef> {
        let DesignRef::File(name) = self else { return Ok(self.clone()) };
        let read = |n: &str| -> Result<Design> {
            let p = base.join(n);
            let text = std::fs::read_to_string(&p).map_err(|e| anyhow::anyhow!("cannot read the coordinate file {}: {e}", p.display()))?;
            let mut d: Design = toml::from_str(&text).map_err(|e| anyhow::anyhow!("bad format in the coordinate file {}: {e}", p.display()))?;
            d.assets = Some(assets.to_string_lossy().into_owned());
            Ok(d)
        };
        let mut d = read(name)?;
        if let Some(n) = d.night_file.take() {
            d.night = Some(Box::new(read(&n)?));
        }
        d.check()?;
        Ok(DesignRef::Loaded(Box::new(d)))
    }
}

/// 坐标：一个元素一个元素按坐标摆。坐标、尺寸、字号都是设计单位（1280 × 800，系统按屏缩放），
/// 后写的盖在先写的上面。动态的字从卡里取：`{next.time}` 是 ref 为 next 的那张卡的字段 time
/// （kv 卡自带 k1、v1、k2…，文字卡有 body，图卡有 caption），`{sys.clock}` 是系统块
/// （clock、date、date-full、weekday、ymd、md）。这是数据：画还是系统画（docs/adr/0008）。
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Design {
    /// 底色（"#rrggbb"）或底图（"asset:名字.png"）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<String>,
    /// 这份坐标照多大的地方画的：[宽, 高]。写了就按实际的宽缩放（产品照自己的屏写，758 点宽的屏写 758）。
    /// 不写是老的写法：设计单位（1280 × 800）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<[f32; 2]>,
    #[serde(default, rename = "item", skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<Item>,
    /// 夜里（免打扰时段）换的那份：文件名。读进来放在 `night`。
    #[serde(default, rename = "night", skip_serializing)]
    pub night_file: Option<String>,
    #[serde(default, rename = "night_coords", skip_serializing_if = "Option::is_none")]
    pub night: Option<Box<Design>>,
    /// app 的 assets/ 目录：读文件时填。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assets: Option<String>,
    /// 要人的卡（到点提醒、捎话）盖在版面上的样子。不写用系统的。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overlay: Option<Overlay>,
}

/// 浮层的样子：卡多宽、多圆、字多大、按钮什么色。画还是系统画，这里只是数。颜色写 "#rrggbb(aa)"。
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Overlay {
    /// 卡宽（设计单位）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub radius: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pad: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card: Option<String>,
    /// [字号, 颜色]：上面一行（给谁、几点）、大字、说明。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<(f32, String)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<(f32, String)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<(f32, String)>,
    /// 按钮：高、圆角、字号。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub button: Option<(f32, f32, f32)>,
    /// [底色, 字色]：第一个按钮（已完成）、别的按钮。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub primary: Option<(String, String)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secondary: Option<(String, String)>,
    /// 别的按钮的描边。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secondary_border: Option<String>,
    /// 底下版面压一层什么色、虚多少。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dim: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blur: Option<f32>,
    /// 卡是玻璃：底下的虚掉，`card` 写半透明的色，加亮边和高光。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub glass: bool,
}

impl Design {
    pub fn check(&self) -> Result<()> {
        if self.items.is_empty() {
            bail!("the coordinates have no elements");
        }
        for (i, it) in self.items.iter().enumerate() {
            let kinds = [it.text.is_some(), it.image.is_some(), !it.spans.is_empty(), it.canvas.is_some(), it.icon.is_some()].iter().filter(|b| **b).count();
            if kinds > 1 {
                bail!("element {}: write only one of text, image, spans, canvas, icon", i + 1);
            }
            if let Some(f) = &it.font {
                if !FONTS.contains(&f.as_str()) {
                    bail!("element {}: there is no font {f} (only {})", i + 1, FONTS.join(" / "));
                }
            }
            if !it.frames.is_empty() {
                let n = i + 1;
                if it.image.is_none() {
                    bail!("element {n}: frames also needs image (the picture when nothing moves)");
                }
                if it.frames.len() > MAX_FRAMES {
                    bail!("element {n}: at most {MAX_FRAMES} frames");
                }
                for (img, s) in &it.frames {
                    if !img.starts_with("asset:") {
                        bail!("element {n}: frames can have only pictures of the app (asset:name.png), not {img}");
                    }
                    if !(MIN_FRAME_SECS..=60.0).contains(s) {
                        bail!("element {n}: a frame lasts {MIN_FRAME_SECS} to 60 s, not {s}");
                    }
                }
            }
        }
        if let Some(n) = &self.night {
            n.check()?;
        }
        Ok(())
    }

    /// 有没有写了帧的元素：有才要定时重画。
    pub fn animated(&self) -> bool {
        self.items.iter().any(|it| !it.frames.is_empty())
    }
}

/// 一个元素最多几帧。
pub const MAX_FRAMES: usize = 16;
/// 一帧最短放多久（秒）。屏是每 60 毫秒看一次要不要重画，再短也换不过来。
pub const MIN_FRAME_SECS: f32 = 0.06;

impl Item {
    /// `ms`（从哪天起数的毫秒都行，比如 Unix 时间）这一刻该放第几帧、哪张图。没写 frames 是 None。
    pub fn frame_at(&self, ms: u64) -> Option<(usize, &str)> {
        let total: u64 = self.frames.iter().map(|(_, s)| (s * 1000.0) as u64).sum();
        if total == 0 {
            return None;
        }
        let mut t = ms % total;
        for (i, (img, s)) in self.frames.iter().enumerate() {
            let d = (s * 1000.0) as u64;
            if t < d {
                return Some((i, img));
            }
            t -= d;
        }
        None
    }
}

/// 坐标里能用的字体：都是能随设备发的开源字体，数据盘里带着。
pub const FONTS: [&str; 6] = ["sans", "serif", "kai", "hand", "display", "mono"];

/// 坐标里的一个元素。`at` 是位置和大小；内容是字（`text`）、图（`image`）、一行几段（`spans`）、画布（`canvas`）四选一，
/// 都不写就是一个框（`fill`、`border`、`drop` 画框）。
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Item {
    /// [x, y, 宽, 高]，设计单位。spans 里的一段不用写。
    #[serde(default)]
    pub at: [f32; 4],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// "asset:名字.png"（app 自带），或 "{ref}"：那张图卡的图。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    /// 画布（ADR 0058）：这个框里由哪个 app 画（清单写了 canvas 的）。框的位置照 `at`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub canvas: Option<String>,
    /// 一行里的几段：字、图、竖线，从左往右排，各占各的宽。
    #[serde(default, rename = "span", skip_serializing_if = "Vec::is_empty")]
    pub spans: Vec<Item>,
    /// spans 里每段之间空多少。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gap: Option<f32>,
    // —— 字 ——
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<f32>,
    /// 100 到 900。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weight: Option<u16>,
    /// "#rrggbb"、"#rrggbbaa"，或主题色的名字；可以写 `{绑定}`，值在 `colors` 里查。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// left / center / right。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub align: Option<String>,
    /// top / middle / bottom。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub valign: Option<String>,
    /// 字距，em。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tracking: Option<f32>,
    /// 行高倍数。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub leading: Option<f32>,
    /// 宽度放不下就缩字号。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shrink: bool,
    /// 撑满 `at` 的宽：字是字号按宽算，一行正好撑满（几行一样宽）；spans 是几段两端对齐。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub justify: bool,
    /// 图没有（照片还没同步来）时画什么：底色，或一句话写在框中间。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    /// 竖排：一个字一行。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub vertical: bool,
    /// 转多少度（顺时针）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotate: Option<f32>,
    /// 字后面一圈柔光：[颜色, 散开多少]。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub glow: Option<(String, f32)>,
    /// 字的影子：[颜色, x, y, 散开多少]。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shadow: Option<(String, f32, f32, f32)>,
    // —— 框 ——
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub radius: Option<f32>,
    /// "#rrggbb(aa)"，或 "linear(角度, 颜色 位置, 颜色 位置…)"、"radial(cx, cy, r, 颜色 位置…)"（cx、cy、r 按框的比例）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill: Option<String>,
    /// 描边：[颜色, 粗细]。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub border: Option<(String, f32)>,
    /// 框的影子：[颜色, x, y, 散开多少]。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drop: Option<(String, f32, f32, f32)>,
    /// 毛玻璃：先把框底下已经画好的虚掉多少，再填 `fill`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frost: Option<f32>,
    /// 玻璃（照 iOS）：毛玻璃之上加一圈亮边和上半截的高光。没写 frost 就虚 20。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub glass: bool,
    // —— 图 ——
    /// cover（盖满裁掉，默认）/ contain（全放下）/ fill（拉伸）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opacity: Option<f32>,
    /// 盖在图上的渐变：[[边, 占几成, 颜色, 起点透明度, 终点透明度], …]，边是 left / right / top / bottom。
    #[serde(default, rename = "veil", skip_serializing_if = "Vec::is_empty")]
    pub veils: Vec<(String, f32, String, f32, f32)>,
    /// 越往边上越虚：[[边, 占几成, 最虚多少], …]。
    #[serde(default, rename = "soften", skip_serializing_if = "Vec::is_empty")]
    pub softens: Vec<(String, f32, f32)>,
    /// 帧：几张 app 自带的图轮着放，[[图, 秒], …]，放完从头来（眨眼）。`image` 还要写：不动的时候画它。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub frames: Vec<(String, f32)>,
    // —— 行为 ——
    /// 点了做什么：打开一张卡（槽的 ref，或 "app:ref"）；或去一页（"go:地址"，地址能写绑定：`go:{now.go}`，ADR 0062）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tap: Option<String>,
    /// 系统的线条图标的名字（home、settings、forward、back、wifi……）。大小照 `at`，颜色照 `color`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// 框只填满左边的几成：0 到 100 的数，能写绑定（进度条：`value = "{now.pct}"`）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    /// 字能折行，最多几行。不写是一行。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lines: Option<usize>,
    /// 这个绑定是空的就不画（"{next.time}"）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when: Option<String>,
    /// `color` / `fill` 写了绑定时，按值查颜色：{ "妈妈" = "#F3DCD6" }。
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub colors: std::collections::BTreeMap<String, String>,
}

fn sys_block(name: &str) -> Option<SysBlock> {
    match name {
        "clock" => Some(SysBlock::Clock),
        "date" => Some(SysBlock::Date),
        "date-full" => Some(SysBlock::DateFull),
        "full" => Some(SysBlock::Full),
        "settings" => Some(SysBlock::Settings),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_parse_check_and_pick() {
        let d: Design = toml::from_str(
            r#"
[[item]]
at = [0, 0, 100, 100]
image = "asset:open.png"
frames = [["asset:open.png", 2.0], ["asset:half.png", 0.1], ["asset:shut.png", 0.1]]
"#,
        )
        .unwrap();
        d.check().unwrap();
        assert!(d.animated());
        let it = &d.items[0];
        assert_eq!(it.frame_at(0), Some((0, "asset:open.png")));
        assert_eq!(it.frame_at(1999), Some((0, "asset:open.png")));
        assert_eq!(it.frame_at(2000), Some((1, "asset:half.png")));
        assert_eq!(it.frame_at(2150), Some((2, "asset:shut.png")));
        // 一轮 2.2 秒，放完从头来
        assert_eq!(it.frame_at(2200), Some((0, "asset:open.png")));
        assert_eq!(it.frame_at(22_000 + 2050), Some((1, "asset:half.png")));
        assert_eq!(Item::default().frame_at(5), None);

        let bad = |frames: &str, image: bool| {
            let src = format!("[[item]]\n{}frames = {frames}\n", if image { "image = \"asset:a.png\"\n" } else { "" });
            toml::from_str::<Design>(&src).unwrap().check().unwrap_err().to_string()
        };
        assert!(bad(r#"[["asset:a.png", 1.0]]"#, false).contains("also needs image"));
        assert!(bad(r#"[["{photo}", 1.0]]"#, true).contains("only pictures of the app"));
        assert!(bad(r#"[["asset:a.png", 0.01]]"#, true).contains("to 60 s"));
    }

    #[test]
    fn manifest_slots_get_app_name() {
        let l: Layout = toml::from_str("grid = \"side\"\nslots = [\"photo\", \"today\", \"sys:clock\"]").unwrap();
        assert_eq!(toml::from_str::<Layout>("grid = \"photo\"\nslots = [\"a\"]").unwrap().tree(), builtin("photo").unwrap());
        l.check().unwrap();
        let l = l.for_app("family");
        assert_eq!(l.slots, ["family:photo", "family:today", "sys:clock"]);
        assert_eq!(l.slot(0), Some(Slot::Card { app: "family".into(), ref_: "photo".into() }));
        assert_eq!(l.slot(2), Some(Slot::Sys(SysBlock::Clock)));
    }

    #[test]
    fn unknown_sys_block_is_refused() {
        let l = Layout { head: None, idle_home_secs: None, name: None, coords: None, grid: Some(Grid::Named("stack".into())), slots: vec!["sys:weather".into()] };
        assert!(l.check().is_err());
        assert!(Layout { head: None, idle_home_secs: None, name: None, coords: None, grid: Some(Grid::Named("stack".into())), slots: vec![] }.check().is_err());
        assert!(Layout { head: None, idle_home_secs: None, name: None, coords: None, grid: Some(Grid::Named("big".into())), slots: vec!["sys:clock".into()] }.check().is_err());
    }

    /// 系统块「整屏 app」（ADR 0033）：产品的版面能放它。
    #[test]
    fn full_apps_is_a_sys_block() {
        let l = Layout::from_toml("slots = [\"sys:full\"]\ngrid = { col = [{ slot = 1 }] }").unwrap();
        assert_eq!(l.parsed(), [Slot::Sys(SysBlock::Full)]);
    }

    #[test]
    fn builtin_grids_parse() {
        for (name, _) in BUILTIN {
            assert!(builtin(name).is_some(), "{name}");
        }
        assert_eq!(builtin("side").unwrap().w(), 1.0);
    }

    #[test]
    fn own_grid_is_checked_and_round_trips() {
        let t = "slots = [\"sys:clock\", \"lunar\", \"photo\"]\n[grid]\nrow = [{ col = [{ slot = 1, big = true }, { slot = 2 }], w = 3 }, { slot = 3, w = 2 }]";
        let l: Layout = toml::from_str(t).unwrap();
        l.check().unwrap();
        assert_eq!(l.tree().w(), 1.0);
        let json = serde_json::to_string(&l).unwrap();
        assert_eq!(serde_json::from_str::<Layout>(&json).unwrap(), l);
        assert!(!json.contains("\"big\":false"));
        let fancy = Layout::from_toml("slots = [\"sys:clock\", \"today\"]\n[grid]\ncol = [{ text = \"家在\" }, { slot = 1, look = \"plain\", scale = 2.0, color = \"accent\" }, { line = true }, { slot = 2, look = \"button\", tint = \"#E4EBDD\", label = \"今天的事情\" }]").unwrap();
        let on_photo = Layout::from_toml("slots = [\"photo\", \"sys:clock\"]\n[grid]\nphoto = 1\nshade = \"left\"\nover = [{ slot = 2, look = \"plain\" }]").unwrap();
        assert!(serde_json::to_string(&on_photo).unwrap().contains("\"shade\":\"left\""));
        let json = serde_json::to_string(&fancy).unwrap();
        assert!(json.contains("\"look\":\"button\"") && !json.contains("\"look\":\"card\""));
        assert_eq!(serde_json::from_str::<Layout>(&json).unwrap(), fancy);
        let bad: Layout = toml::from_str("slots = [\"a\"]\n[grid]\nslot = 2").unwrap();
        assert!(bad.check().is_err());
        let named: Layout = toml::from_str("grid = \"side\"\nslots = [\"a\", \"b\"]").unwrap();
        assert_eq!(named.grid, Some(Grid::Named("side".into())));
        assert_eq!(serde_json::from_str::<Layout>(&serde_json::to_string(&named).unwrap()).unwrap(), named);
        // 改名前的键（preset、style）不认：没写 grid。
        assert!(Layout::from_toml("preset = \"side\"\nslots = [\"a\"]").unwrap_err().to_string().contains("grid or coords is necessary"));
    }

    /// 装带版面的 app（ADR 0008 补记）：勾了用它的；没勾就把装之前的家定住；人选过的不改。
    #[test]
    fn install_asks_and_freezes_the_home() {
        let st = Store::in_memory().unwrap();
        let theirs = Layout { head: None, idle_home_secs: None, name: Some("时间优先".into()), grid: Some(Grid::Named("stack".into())), slots: vec!["today".into()], coords: None };
        // 通用家，没勾：存成空串（明确是通用家），后装的 app 不会接管。
        Layout::after_install(&st, "family", &theirs, false, None).unwrap();
        assert_eq!(st.setting(SETTING).unwrap().as_deref(), Some(""));
        // 勾了：指向它的版面（清单改了跟着变）。
        Layout::after_install(&st, "family", &theirs, true, None).unwrap();
        assert_eq!(st.setting(SETTING).unwrap().unwrap(), r#"{"app":"family","name":"时间优先"}"#);
        // 人选过了，再装一个不勾：不动。
        let other = Layout { head: None, idle_home_secs: None, name: None, grid: Some(Grid::Named("side".into())), slots: vec!["x".into()], coords: None };
        Layout::after_install(&st, "other", &other, false, None).unwrap();
        assert_eq!(st.setting(SETTING).unwrap().unwrap(), r#"{"app":"family","name":"时间优先"}"#);
    }

    #[test]
    fn setting_wins_over_manifest() {
        let dir = std::env::temp_dir().join(format!("qlayout-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let st = Store::open(dir.join("t.db").to_str().unwrap()).unwrap();
        let dirs = crate::apps::AppDirs { factory: dir.join("f"), user: dir.join("u") };
        assert_eq!(Layout::current(Some(&st), None, &dirs), None);
        let l = Layout { head: None, idle_home_secs: None, name: None, coords: None, grid: Some(Grid::Named("stack".into())), slots: vec!["sys:clock".into()] };
        let product = Layout { head: None, idle_home_secs: None, name: None, coords: None, grid: Some(Grid::Named("side".into())), slots: vec!["sys:date".into()] };
        assert_eq!(Layout::current(Some(&st), Some(&product), &dirs), Some(product.clone()));
        l.save(&st).unwrap();
        assert_eq!(Layout::current(Some(&st), Some(&product), &dirs), Some(l));
        st.set_setting(SETTING, "").unwrap();
        assert_eq!(Layout::current(Some(&st), None, &dirs), None);
        // 指着一个不存在的 app：当没设，退到镜像的。
        LayoutRef { app: "nobody".into(), name: "x".into() }.save(&st).unwrap();
        assert_eq!(Layout::current(Some(&st), Some(&product), &dirs), Some(product.clone()));
        // 改名前存的完整版面（键是 style）：当没设，退到镜像的。
        st.set_setting(SETTING, r#"{"style":"side","slots":["sys:clock"]}"#).unwrap();
        assert_eq!(Layout::current(Some(&st), Some(&product), &dirs), Some(product.clone()));
        // 指着装着的 app 清单里的版面：取到清单那份。
        let app = dir.join("f").join("demo");
        std::fs::create_dir_all(&app).unwrap();
        std::fs::write(app.join("app.toml"), "[app]\nname = \"demo\"\ncommand = \"bin/demo\"\n[[layout]]\nname = \"甲\"\ngrid = \"stack\"\nslots = [\"a\"]\n[[layout]]\nname = \"乙\"\ngrid = \"side\"\nslots = [\"b\", \"sys:clock\"]\n").unwrap();
        LayoutRef { app: "demo".into(), name: "乙".into() }.save(&st).unwrap();
        let got = Layout::current(Some(&st), Some(&product), &dirs).unwrap();
        assert_eq!((got.name.as_deref(), got.slots.as_slice()), (Some("乙"), &["demo:b".to_string(), "sys:clock".to_string()][..]));
    }
}
