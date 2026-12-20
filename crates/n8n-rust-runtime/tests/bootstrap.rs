use n8n_rust_runtime::{
    EmbeddedPrompts, PromptStore,
    llm::*,
    nodes::{boolean_parse::boolean_parse_item, coerce::*, filter::*, parser},
    offline::Offline,
    run::Run,
};
use serde_json::json;

#[test]
fn matches_array_empty_predicates() {
    let options = FilterOptions {
        combinator: "and".into(),
        case_sensitive: true,
        loose_type_validation: false,
    };
    for (left, operation, expected) in [
        (json!([]), "empty", true),
        (json!(["previous message"]), "empty", false),
        (json!([]), "notEmpty", false),
        (json!(["previous message"]), "notEmpty", true),
    ] {
        assert_eq!(
            if_filter(
                &options,
                &[FilterCondition {
                    ty: "array",
                    left,
                    operation: operation.into(),
                    right: None,
                    right_type: None,
                }],
            )
            .unwrap(),
            expected,
        );
    }
}

#[tokio::test]
async fn offline_transform() {
    let offline = Offline::default();
    let prompts = EmbeddedPrompts::new(&[]).unwrap();
    let uuid = offline.uuid_source();
    let env = offline.env(&prompts, &uuid);
    let run = Run::new("parcel", &env);
    assert_eq!(run.uuid(), Offline::default().uuid_source()());
    assert_ne!(run.uuid(), Offline::default().uuid_source()());
    let value = set_raw(&json!(r#"{"text":"true"}"#)).unwrap();
    let parsed = boolean_parse_item(&value).unwrap();
    assert_eq!(parsed["output"], true);
    assert!(
        if_filter(
            &FilterOptions {
                combinator: "and".into(),
                case_sensitive: true,
                loose_type_validation: false
            },
            &[FilterCondition {
                ty: "boolean",
                left: parsed["output"].clone(),
                operation: "true".into(),
                right: None,
                right_type: None
            }]
        )
        .unwrap()
    );
    assert!(set_raw(&json!([])).is_err());
    assert!(
        set_fields(&[Assignment {
            name: "flag".into(),
            ty: "boolean",
            value: json!("maybe")
        }])
        .is_err()
    );
    assert!(env.llm.complete("x", &[]).await.is_err());
    assert!(env.llm.decide(&decision()).await.is_err());
}
fn decision() -> DecisionRequest {
    DecisionRequest {
        model: "demo".into(),
        state: json!({}),
        questions: json!({}),
        options: Default::default(),
    }
}

#[test]
fn decision_statistics() {
    use n8n_rust_runtime::nodes::decision::compute_answer_stats;
    let absent = json!({"a":{"type":"noul"},"b":{"type":"choice"}});
    assert_eq!(compute_answer_stats(absent.as_object().unwrap()), None);
    let answers = json!({"a":{"type":"noul","noul":0.875},"b":{"type":"noul","noul":"invalid"}});
    assert_eq!(
        compute_answer_stats(answers.as_object().unwrap()).unwrap()["average"],
        0.88
    );
}

#[test]
fn nested_schema() {
    let tool = parser::structured_parser(json!({"type":"boolean"}));
    parser::validate(&tool.schema, &json!({"output":false})).unwrap();
    assert!(parser::validate(&tool.schema, &json!(false)).is_err());
    let schema =
        json!({"type":"object","properties":{"ready":{"type":"boolean"}},"required":["ready"]});
    parser::validate(&schema, &json!({"ready":true})).unwrap();
    for bad in [
        json!({"ready":1}),
        json!({}),
        json!({"ready":true,"other":0}),
    ] {
        assert!(parser::validate(&schema, &bad).is_err())
    }
}

#[test]
fn restrict_files() {
    let store = n8n_rust_runtime::prompts::FsPrompts::new("src");
    for bad in [
        "../Cargo.toml",
        "a/../x",
        "/absolute",
        "C:/root",
        "..\\test",
    ] {
        assert!(store.file(bad).unwrap_err().message().contains("outside"));
    }
}

#[cfg(feature = "testing")]
mod local {
    use super::*;
    use n8n_rust_runtime::nodes::http::*;
    use n8n_rust_runtime::testing::*;
    fn script(path: &str, body: serde_json::Value) -> Scripted {
        Scripted {
            path: Some(path.into()),
            status: None,
            body: Some(body),
        }
    }
    #[tokio::test]
    async fn scoped_credentials_and_script_accounting() {
        let fake = FakeOpenRouter::start(vec![script("/api/v1/images", json!({"image":42}))]).await;
        let offline = Offline::default();
        let uuid = offline.uuid_source();
        let prompts = EmbeddedPrompts::new(&[]).unwrap();
        let mut env = offline.env(&prompts, &uuid);
        let http = fake.http_client();
        env.http = &http;
        env.openrouter_api_key = "dummy";
        env.openrouter_base_url = Some(&fake.base_url);
        let r = Run::new("images", &env);
        let mut p = HttpJsonParams {
            url: String::new(),
            method: "POST".into(),
            auth: Some("openRouterApi".into()),
            body: Some(json!({"prompt":"snow"})),
        };
        for url in [
            "https://example.invalid",
            "https://openrouter.ai/apiX",
            "https://openrouter.ai/api/../other",
        ] {
            p.url = url.into();
            assert!(http_json(&r, &p).await.is_err());
        }
        assert!(fake.requests_normalized().await.is_empty());
        assert!(fake.verify().is_err());
        p.url = "https://openrouter.ai/api/v1/images".into();
        assert_eq!(http_json(&r, &p).await.unwrap()["image"], 42);
        fake.verify().unwrap();
        assert!(http_json(&r, &p).await.is_err());
        assert!(fake.verify().is_err());
        let mismatch = FakeOpenRouter::start(vec![script("/api/alpha/decisions", json!({}))]).await;
        let other = mismatch.http_client();
        env.http = &other;
        env.openrouter_base_url = Some(&mismatch.base_url);
        assert!(http_json(&Run::new("images", &env), &p).await.is_err());
        assert!(mismatch.verify().unwrap_err().contains("expected"));
    }
    #[cfg(feature = "openrouter")]
    #[tokio::test]
    async fn redirects_never_reach_the_second_route() {
        use axum::{Router, response::Redirect, routing::post};
        use n8n_rust_runtime::run::{HttpClient, HttpRequest};
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        let hits = Arc::new(AtomicUsize::new(0));
        let counter = hits.clone();
        let app = Router::new()
            .route(
                "/api/alpha/decisions",
                post(|| async { Redirect::temporary("/other") }),
            )
            .route(
                "/other",
                post(move || async move {
                    counter.fetch_add(1, Ordering::SeqCst);
                    "{}"
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/api", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let client = RigOpenRouter::new(&base, "dummy");
        assert!(client.decide(&decision()).await.is_err());
        let response = ReqwestHttpClient::new()
            .request(HttpRequest {
                method: "POST".into(),
                url: format!("{base}/alpha/decisions"),
                headers: vec![("Authorization".into(), "Bearer dummy".into())],
                body: None,
            })
            .await
            .unwrap();
        assert_eq!(response.status, 307);
        assert_eq!(hits.load(Ordering::SeqCst), 0);
        server.abort();
    }
    #[cfg(feature = "openrouter")]
    #[tokio::test]
    async fn local_provider() {
        let chat = "/api/v1/chat/completions";
        let fake=FakeOpenRouter::start(vec![
script(chat,json!({"id":"a","created":1,"model":"demo","object":"chat.completion","choices":[{"index":0,"message":{"role":"assistant","content":"snow"},"finish_reason":"stop"}],"usage":{"prompt_tokens":1,"completion_tokens":1,"total_tokens":2}})),
script(chat,json!({"choices":[{"message":{"tool_calls":[{"function":{"name":"check","arguments":"{}"}}]}}]})),
script("/api/alpha/decisions",json!({"ok":true})),
Scripted{status:Some(400),..script("/api/alpha/decisions",json!({}))}
]).await;
        let client = RigOpenRouter::new(&fake.base_url, "dummy");
        let mut req = decision();
        req.options.base_url = Some(format!("{}/other", fake.base_url));
        assert!(client.decide(&req).await.is_err());
        assert!(fake.requests_normalized().await.is_empty());
        let msgs = [Msg::user("weather")];
        assert_eq!(client.complete("demo", &msgs).await.unwrap(), "snow");
        let tool = ToolDef {
            name: "check".into(),
            description: "check weather".into(),
            schema: json!({"type":"object"}),
        };
        assert_eq!(
            client
                .complete_with_tools("demo", &msgs, &[tool])
                .await
                .unwrap()
                .tool_calls[0]
                .name,
            "check"
        );
        assert_eq!(client.decide(&decision()).await.unwrap()["ok"], true);
        assert!(client.decide(&decision()).await.is_err());
        fake.verify().unwrap();
    }
}
