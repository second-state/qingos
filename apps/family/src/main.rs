//! family：一个 app。能力在这里声明，系统替你画、替你念、替你问人。

use qing_app::prelude::*;

struct Hello;

#[async_trait]
impl Capability for Hello {
    fn spec(&self) -> ToolSpec {
        ToolSpec::new("family.hello", "打个招呼", json!({ "type": "object", "properties": {} }))
            .risk(Risk::Local)            // local / remote / irreversible：往高了报
            .intent("打个招呼")           // 哪些话是找我的
    }

    async fn call(&self, _args: Value) -> Result<Outcome> {
        Ok(Outcome::with_card(
            json!({}),
            "打了个招呼",                 // 记进账本的一行
            Effect::None,
            Card::text("family", "你好", "你好。"),   // 屏上画的、念出来的
        ))
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    qing_app::run(|app| {
        app.add(Hello);
        // 订阅的事件在 app.events() 上；主动推卡用 app.push(card)；数据放 qing_app::data_dir("family")
    })
    .await
}
