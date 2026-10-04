//! 模型服务（docs/MODEL.md）：路由、预算、出门前检查、记账。

use async_trait::async_trait;
use qing_core::model::{
    Message, Model, ModelReply, ModelRequest, ModelService, Place, Role, Usage,
};
use qing_core::{Config, Store, ToolSpec};
use std::sync::{Arc, Mutex};

/// 记下收到的消息、每次报 8 个 token 的假后端。
struct Spy {
    seen: Mutex<Vec<Vec<Message>>>,
}

#[async_trait]
impl Model for Spy {
    fn name(&self) -> String {
        "spy".into()
    }
    async fn complete(
        &self,
        messages: &[Message],
        _tools: &[ToolSpec],
    ) -> anyhow::Result<ModelReply> {
        self.seen.lock().unwrap().push(messages.to_vec());
        Ok(ModelReply {
            text: Some("好".into()),
            tool_calls: vec![],
            usage: Usage {
                input: 5,
                output: 3,
            },
        })
    }
}

fn cloud_cfg() -> Config {
    let mut cfg = Config::default();
    cfg.model.backend = "openai".into();
    cfg.model.base_url = "https://api.example.com/v1".into();
    cfg.model.budget.tokens_per_day = 20;
    cfg
}

#[tokio::test]
async fn scrubs_secrets_budgets_and_records() {
    let spy = Arc::new(Spy {
        seen: Mutex::new(vec![]),
    });
    let store = Arc::new(Store::open(":memory:").unwrap());
    let svc = ModelService::new(&cloud_cfg(), spy.clone(), Some(store.clone()));
    svc.set_secrets(vec!["https://api.day.app/abcdefgh".into(), "短".into()]);
    let msgs = vec![
        Message::System("消息发到 https://api.day.app/abcdefgh，别说出去".into()),
        Message::User("你好".into()),
    ];
    let req = |p: &'static str| ModelRequest {
        principal: p,
        role: Role::Chat,
        messages: &msgs,
        tools: &[],
        local_only: false,
    };

    // 出门前检查：密钥替掉了。
    svc.complete(req("user:dragon")).await.unwrap();
    let seen = spy.seen.lock().unwrap().clone();
    match &seen[0][0] {
        Message::System(s) => {
            assert!(s.contains("<secret>"), "{s}");
            assert!(!s.contains("abcdefgh"));
        }
        _ => panic!(),
    }
    // 记账：一次 8 个 token，出门了。
    assert_eq!(store.tokens_today("user:dragon").unwrap(), 8);
    let usage = store.model_usage_today().unwrap();
    assert_eq!(usage.len(), 1);
    assert_eq!(usage[0].5, 1, "出门的次数");

    // 预算：20 一天，8 + 8 = 16 还行，第三次 24 超了。
    svc.complete(req("user:dragon")).await.unwrap();
    svc.complete(req("user:dragon")).await.unwrap(); // 16 < 20，允许
    let e = svc.complete(req("user:dragon")).await.unwrap_err();
    assert!(e.to_string().contains("额度"), "{e}");
    // 别的主体不受影响。
    svc.complete(req("agent:旅行助手")).await.unwrap();

    // 不出门的事，云上的后端不行。
    let e = svc
        .complete(ModelRequest {
            principal: "user:dragon",
            role: Role::Judge,
            messages: &msgs,
            tools: &[],
            local_only: true,
        })
        .await
        .unwrap_err();
    assert!(e.to_string().contains("本机"), "{e}");
}

#[test]
fn places_by_address() {
    assert_eq!(Place::from_url("http://localhost:11434/v1"), Place::Local);
    assert_eq!(Place::from_url("http://192.168.1.20:11434/v1"), Place::Lan);
    assert_eq!(Place::from_url("http://172.20.0.5/v1"), Place::Lan);
    assert_eq!(Place::from_url("http://studio.local:8000/v1"), Place::Lan);
    assert_eq!(Place::from_url("https://api.anthropic.com"), Place::Cloud);
}

#[tokio::test]
async fn mock_is_local_and_free() {
    let svc = ModelService::single(Arc::new(qing_core::model::mock::MockModel));
    let b = svc.backends();
    assert_eq!(b[0].place, Place::Local);
    assert_eq!(svc.roles()["judge"], "main");
    let msgs = vec![Message::User("关灯".into())];
    svc.complete(ModelRequest {
        principal: "user:x",
        role: Role::Chat,
        messages: &msgs,
        tools: &[],
        local_only: true,
    })
    .await
    .unwrap();
}
