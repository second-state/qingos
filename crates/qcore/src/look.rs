//! 看看：内核自带的能力 `qing.look`。拍一张，送给看图的模型（`vision` 角色），把回答交回去。
//!
//! 规矩（2026-11-05 dragon 定，照 Microduck 的隐私一节）：
//! - 只在人要的时候拍，一次一张，不一直拍。
//! - 远端可逆：第一次要人授权。照片送出去收不回，和识别送声音一样。外面的事件触发的，每次都问（守门人管）。
//! - 每次都说一句「拍了一张，送去看了」：鸭子上没有灯，这句话当灯。
//! - 照片不存、不进日志。守门人的日志里只有谁、什么时候、问了什么。

use crate::capability::{Capability, Effect, Outcome};
use crate::card::Card;
use crate::model::ModelService;
use crate::types::{Risk, ToolSpec};
use anyhow::{anyhow, Result};
use async_trait::async_trait;
use serde_json::{json, Value};
use std::sync::Arc;

/// 拍多大。Atom 的摄像头最大 640×480；看图的模型按图的大小收钱，这么大够看清。
const W: u32 = 640;
const H: u32 = 480;

pub struct Look {
    pub model: Arc<ModelService>,
}

#[async_trait]
impl Capability for Look {
    fn spec(&self) -> ToolSpec {
        ToolSpec::new(
            "qing.look",
            "用摄像头拍一张，送去看图，回答看到了什么",
            json!({
                "type": "object",
                "properties": {
                    "question": { "type": "string", "description": "要看什么：前面有什么、地上有没有球。不给就问看到了什么" }
                }
            }),
        )
        .risk(Risk::Remote)
        // 句式按字面多的赢：app 里可能有「看 前面」这类转头的（3 个字），「看看前面有什么」要归这里，所以带上「有什么」「有没有」。
        // 只说「看看前面」还是转头。
        .intent("看看 {place:text} 有 什么")
        .intent("看看 {place:text} 有没有 {thing:text}")
        .intent("看一下 {place:text} 有 什么")
        .intent("看一下 {place:text} 有没有 {thing:text}")
        .intent("你 看到 什么")
        .intent("看看 {question:text}")
    }

    async fn call(&self, args: Value) -> Result<Outcome> {
        let text = |k: &str| args[k].as_str().map(str::trim).filter(|q| !q.is_empty()).map(str::to_string);
        // 意图拆开的（place、thing）拼回一句问话；模型给的是 question。
        let question = match (text("place"), text("thing")) {
            (Some(p), Some(t)) => format!("{p}有没有{t}"),
            (Some(p), None) => format!("{p}有什么"),
            _ => text("question").unwrap_or_else(|| "看到了什么".into()),
        };
        let question = question.as_str();
        let by = args["_by"].as_str().unwrap_or("user:?").to_string();
        let jpeg = tokio::task::spawn_blocking(|| crate::camera::snapshot(W, H)).await.map_err(|e| anyhow!("拍照的线程没了：{e}"))??;
        if !crate::camera::looks_like_jpeg(&jpeg) {
            return Err(anyhow!("摄像头回的不是一张完整的 JPEG（{} 字节）", jpeg.len()));
        }
        // 问题里说清楚是谁在问、要短：回答要念出来。
        let ask = format!("你是一台家里设备的眼睛。用一两句中文回答，不超过 50 个字：{question}");
        let answer = self.model.see(&by, &jpeg, &ask).await?;
        Ok(Outcome::with_card(
            json!({ "question": question, "answer": answer, "bytes": jpeg.len() }),
            format!("拍了一张送去看了（{question}）"),
            Effect::Permanent,
            Card::text(answer.clone(), format!("拍了一张，送去看了。{answer}")).with_from("qing"),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn longer_sentences_beat_turning_the_head() {
        let turn = ToolSpec::new("x.turn", "转头", json!({})).risk(Risk::Local).intent("看 前面");
        let specs = [turn, Look { model: ModelService::single(Arc::new(crate::model::mock::MockModel)) }.spec()];
        let call = |t: &str| crate::intent::route_local_first(t, &specs).map(|c| (c.name, c.args));
        assert_eq!(call("看看前面有什么"), Some(("qing.look".into(), json!({ "place": "前面" }))));
        assert_eq!(call("看看地上有没有球"), Some(("qing.look".into(), json!({ "place": "地上", "thing": "球" }))));
        assert_eq!(call("你看到什么了").unwrap().0, "qing.look");
        assert_eq!(call("看看前面").unwrap().0, "x.turn", "只说看看前面还是转头");
    }

    #[tokio::test]
    async fn looks_through_the_fake_camera() {
        let look = Look { model: ModelService::single(Arc::new(crate::model::mock::MockModel)) };
        let photo = concat!(env!("CARGO_MANIFEST_DIR"), "/../../apps/family/assets/sample-couple.jpg");
        std::env::set_var(crate::camera::FAKE_ENV, photo);
        let o = look.call(json!({ "place": "地上", "thing": "球" })).await.unwrap();
        assert_eq!(o.summary, "拍了一张送去看了（地上有没有球）");
        assert!(o.result["answer"].as_str().unwrap().contains("黄色的球"));
        let spoken = o.card.unwrap().spoken;
        assert!(spoken.starts_with("拍了一张，送去看了。"), "每次都说一句：{spoken}");
        std::env::set_var(crate::camera::FAKE_ENV, "/没有这个文件.jpg");
        assert!(look.call(json!({})).await.is_err(), "拍不到就报错，不瞎答");
        std::env::remove_var(crate::camera::FAKE_ENV);
    }
}
