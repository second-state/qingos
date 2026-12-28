//! 项目页要运行时做的事（docs/adr/0063 第 6 条）：列项目、从模板新建、退回上一版。
//! 工作区的文件都在隔离的进程里动（ADR 0054 第 3 条）。退回以后照常走 `qing.build` 那条路编、装。

use qcore::said::both;
use crate::build::Build;
use crate::workspace::Workspace;
use anyhow::{anyhow, bail, Result};
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Clone)]
pub struct Projects {
    ws: Arc<Workspace>,
    /// 没有就编不了：退回只换源码。
    build: Option<Build>,
    /// agent 包里的模板目录。没有就不能新建。
    template: Option<PathBuf>,
}

/// 项目页上的一行：目录、编出来的 app、有没有上一版。
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub dir: String,
    pub app: Option<String>,
    pub prev: bool,
}

impl Projects {
    pub fn new(ws: Arc<Workspace>, build: Option<Build>, template: Option<PathBuf>) -> Self {
        Projects { ws, build, template: template.filter(|t| t.is_dir()) }
    }

    pub fn can_create(&self) -> bool {
        self.template.is_some()
    }

    pub async fn list(&self) -> Result<Vec<Row>> {
        let map = qcore::project::Map::default().all();
        Ok(self.ws.projects().await?.into_iter().map(|(dir, prev)| Row { app: map.get(&dir).cloned(), dir, prev }).collect())
    }

    /// 从模板新建，回新目录的名字。
    pub async fn create(&self) -> Result<String> {
        let t = self.template.as_ref().ok_or_else(|| anyhow!(both("the agent pack has no template", "agent 包里没有模板")))?;
        let taken: Vec<String> = self.ws.projects().await?.into_iter().map(|(d, _)| d).collect();
        let name = qcore::project::next_name(&taken);
        let tar = qcore::project::template_tar(t)?;
        self.ws.create(&name, &tar).await?;
        eprintln!("[project] created {name} from the template");
        Ok(name)
    }

    /// 退回上一版，再编、装上。编不了（没有 [build]、不是开发者模式）就只换源码。
    pub async fn restore(&self, dir: &str) -> Result<()> {
        self.ws.restore(dir).await?;
        eprintln!("[project] {dir} is back on the previous version");
        match &self.build {
            Some(b) if qcore::dev_mode() => {
                let out = b.make(dir).await?;
                if out.result["need_login"].as_bool() == Some(true) {
                    bail!(both("the source is back on the previous version. Sign in to build it: the code is on the screen", "源码退回了。要先登录才能编：屏上有码"));
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }
}
