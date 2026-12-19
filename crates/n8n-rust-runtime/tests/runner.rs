#![cfg(feature = "testing")]
use n8n_rust_runtime::{
    FlowError,
    contract::FlowMeta,
    prompts::{EmbeddedPrompts, PromptError},
    run::{FlowEnv, Run},
    runner::{Action, Outcome, PROTOCOL, Registry, Request, ResultBody, dispatch},
};
use serde_json::{Value, json};
use std::fs;

struct Fixture;
impl Registry for Fixture {
    fn metadata(&self) -> &'static [FlowMeta] {
        &[]
    }
    fn defaults(&self, slug: &str) -> Option<Value> {
        (slug == "test").then(|| json!({"flag":true}))
    }
    fn validate(&self, _: &str, input: &Value) -> Result<(), FlowError> {
        if input["flag"].is_boolean() {
            Ok(())
        } else {
            Err(FlowError::flow_level(
                "test",
                n8n_rust_runtime::MessageError("Expected flag".into()),
            ))
        }
    }
    fn prompts(&self) -> Result<EmbeddedPrompts, PromptError> {
        EmbeddedPrompts::new(&[("a.md", "# Greeting\n```prompt\nEmbedded\n```\n")])
    }
    async fn run(&self, _: &str, _: Value, env: &FlowEnv<'_>) -> Result<Value, FlowError> {
        let mut run = Run::new("test", env);
        let value = run
            .load_prompts("a.md")
            .map_err(|error| FlowError::flow_level("test", error))?;
        run.record("Prompt", value.clone());
        Ok(json!({"prompt":value,"uuid":run.uuid()}))
    }
}
fn request(action: Action) -> Request {
    Request {
        protocol: PROTOCOL,
        request_id: "probe".into(),
        generation: "g".into(),
        executable: "build".into(),
        action,
    }
}

#[tokio::test]
async fn metadata_validation_identity_and_live_prompts() {
    let dir = std::env::temp_dir().join(format!("runtime prompt protocol {}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let write = |text| {
        fs::write(
            dir.join("a.md"),
            format!("# Greeting\n```prompt\n{text}\n```\n"),
        )
        .unwrap()
    };
    let mut previous_uuid = None;
    for text in ["First", "Second"] {
        write(text);
        let action = Action::Execute {
            slug: "test".into(),
            input: json!({}),
            prompt_root: Some(dir.clone()),
            trace: true,
        };
        let reply = dispatch(&Fixture, "g", "build", request(action)).await;
        assert_eq!(reply.request_id, "probe");
        let ResultBody::Executed {
            outcome: Outcome::Output { value },
            trace,
            ..
        } = reply.body
        else {
            panic!("{:?}", reply.body)
        };
        assert_eq!(value["prompt"]["Greeting"], text);
        assert_eq!(trace, ["Prompt"]);
        if let Some(uuid) = previous_uuid {
            assert_eq!(value["uuid"], uuid);
        }
        previous_uuid = Some(value["uuid"].clone());
    }
    let invalid = Action::Validate {
        slug: "test".into(),
        input: json!({"flag":null}),
    };
    assert!(matches!(
        dispatch(&Fixture, "g", "build", request(invalid))
            .await
            .body,
        ResultBody::Rejected { .. }
    ));
    assert!(matches!(
        dispatch(&Fixture, "different", "build", request(Action::Metadata))
            .await
            .body,
        ResultBody::Rejected { .. }
    ));
    let valid = Action::Validate {
        slug: "test".into(),
        input: json!({}),
    };
    assert!(
        matches!(dispatch(&Fixture,"g","build",request(valid)).await.body,ResultBody::Valid{input} if input["flag"]==true)
    );
    fs::remove_dir_all(dir).unwrap();
}
