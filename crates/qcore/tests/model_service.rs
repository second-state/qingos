//! 模型服务（docs/MODEL.md）：路由、预算、出门前检查、记账。

use async_trait::async_trait;
use qcore::model::{
    Message, Model, ModelReply, ModelRequest, ModelService, Place, Role, Usage,
};
use qcore::{Config, Store, ToolSpec};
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
                cached: 0,
            },
            ..Default::default()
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
    assert!(e.to_string().contains("quota"), "{e}");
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
    assert!(e.to_string().contains("no local model"), "{e}");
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
    let svc = ModelService::single(Arc::new(qcore::model::mock::MockModel));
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

/// 调不通的后端：云断了。
struct Down;

#[async_trait]
impl Model for Down {
    fn name(&self) -> String {
        "down".into()
    }
    async fn complete(&self, _: &[Message], _: &[ToolSpec]) -> anyhow::Result<ModelReply> {
        anyhow::bail!("连不上")
    }
}

fn chained(roles: &str) -> Config {
    let mut cfg: Config = toml::from_str(&format!(
        "[model]\nbackend = \"openai\"\nbase_url = \"https://api.example.com/v1\"\n\
         [[model.backends]]\nname = \"home\"\nbackend = \"mock\"\n\
         [model.roles]\n{roles}\n"
    ))
    .unwrap();
    cfg.storage.path = ":memory:".into();
    cfg
}

/// chat = ["main", "home"]：main 断了换 home，`model_calls` 记的是 home。
#[tokio::test]
async fn falls_back_along_the_chain() {
    let store = Arc::new(Store::open(":memory:").unwrap());
    let svc = ModelService::new(&chained("chat = [\"main\", \"home\"]"), Arc::new(Down), Some(store.clone()));
    assert_eq!(svc.roles()["chat"], "main → home");
    let msgs = vec![Message::User("你好".into())];
    svc.complete(ModelRequest { principal: "user:x", role: Role::Chat, messages: &msgs, tools: &[], local_only: false })
        .await
        .unwrap();
    let usage = store.model_usage_today().unwrap();
    assert_eq!(usage[0].1, "home");
}

/// 只绑了 main，main 断了就报错，不去用没绑的 home。
#[tokio::test]
async fn does_not_use_a_backend_the_role_did_not_name() {
    let svc = ModelService::new(&chained("chat = \"main\""), Arc::new(Down), None);
    let msgs = vec![Message::User("你好".into())];
    let e = svc
        .complete(ModelRequest { principal: "user:x", role: Role::Chat, messages: &msgs, tools: &[], local_only: false })
        .await
        .unwrap_err();
    assert!(e.to_string().contains("连不上"), "{e}");
}

/// 名字写错了：报错，不悄悄换成第一个后端（原来会换到云上的 main）。
#[tokio::test]
async fn a_misnamed_backend_is_an_error() {
    let svc = ModelService::new(&chained("judge = \"hoem\""), Arc::new(qcore::model::mock::MockModel), None);
    let msgs = vec![Message::User("你好".into())];
    let e = svc
        .complete(ModelRequest { principal: "user:x", role: Role::Judge, messages: &msgs, tools: &[], local_only: false })
        .await
        .unwrap_err();
    assert!(e.to_string().contains("hoem"), "{e}");
}

/// [model.reach]：judge 不能出家里。绑的 main 在云上，换成近的 home；一个近的都没有就拒绝，不偷偷发出去。
#[tokio::test]
async fn reach_keeps_a_role_near() {
    let store = Arc::new(Store::open(":memory:").unwrap());
    let cfg = chained("judge = \"main\"\n[model.reach]\njudge = \"lan\"");
    let svc = ModelService::new(&cfg, Arc::new(Down), Some(store.clone()));
    let msgs = vec![Message::User("这句话归谁".into())];
    let req = || ModelRequest { principal: "user:x", role: Role::Judge, messages: &msgs, tools: &[], local_only: false };
    svc.complete(req()).await.unwrap();
    assert_eq!(store.model_usage_today().unwrap()[0].1, "home");

    let mut only_cloud = cloud_cfg();
    only_cloud.model.reach.insert("judge".into(), "lan".into());
    let svc = ModelService::new(&only_cloud, Arc::new(Down), None);
    let e = svc.complete(req()).await.unwrap_err();
    assert!(e.to_string().contains("must not leave Lan"), "{e}");
}

/// app 标的私事：发去云上的替成 <私事>；本机的后端看得到原文。太短的不收。
#[tokio::test]
async fn private_values_do_not_leave_the_device() {
    let msgs = vec![Message::Tool { call_id: "c".into(), content: "{\"location\":\"杭州市西湖区文三路 90 号\",\"who\":\"妈妈\"}".into() }];
    let req = |m| ModelRequest { principal: "user:x", role: Role::Chat, messages: m, tools: &[], local_only: false };
    let spy = Arc::new(Spy { seen: Mutex::new(vec![]) });
    let svc = ModelService::new(&cloud_cfg(), spy.clone(), None);
    svc.mark_private(vec!["杭州市西湖区文三路 90 号".to_string(), "妈妈".to_string()]);
    svc.complete(req(&msgs)).await.unwrap();
    let sent = format!("{:?}", spy.seen.lock().unwrap()[0]);
    assert!(sent.contains("<私事>") && !sent.contains("文三路"), "{sent}");
    assert!(sent.contains("妈妈"), "两个字的不替");

    let local = Arc::new(Spy { seen: Mutex::new(vec![]) });
    let mut cfg = cloud_cfg();
    cfg.model.base_url = "http://localhost:11434/v1".into();
    let svc = ModelService::new(&cfg, local.clone(), None);
    svc.mark_private(vec!["杭州市西湖区文三路 90 号".to_string()]);
    svc.complete(req(&msgs)).await.unwrap();
    assert!(format!("{:?}", local.seen.lock().unwrap()[0]).contains("文三路"), "本机的看得到");
}
