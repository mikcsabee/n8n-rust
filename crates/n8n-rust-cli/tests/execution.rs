use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    path::PathBuf,
    process::{Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

struct Stub {
    base: String,
    requests: Arc<Mutex<Vec<(String, String, Value)>>>,
    response: Arc<Mutex<&'static str>>,
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}
impl Stub {
    fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let response = Arc::new(Mutex::new("match"));
        let stop = Arc::new(AtomicBool::new(false));
        let (seen, mode, end) = (requests.clone(), response.clone(), stop.clone());
        let worker = thread::spawn(move || {
            while !end.load(Ordering::Acquire) {
                let Ok((mut stream, _)) = listener.accept() else {
                    thread::sleep(Duration::from_millis(5));
                    continue;
                };
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut reader = BufReader::new(&mut stream);
                let mut first = String::new();
                reader.read_line(&mut first).unwrap();
                let mut headers = String::new();
                let mut size = 0;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                        break;
                    }
                    if let Some((key, value)) = line.split_once(':')
                        && key.eq_ignore_ascii_case("content-length")
                    {
                        size = value.trim().parse().unwrap();
                    }
                    headers.push_str(&line);
                }
                let mut input = vec![0; size];
                reader.read_exact(&mut input).unwrap();
                let body = serde_json::from_slice(&input).unwrap_or(Value::Null);
                seen.lock().unwrap().push((
                    first.clone(),
                    headers.to_ascii_lowercase(),
                    body.clone(),
                ));
                let mode_now = *mode.lock().unwrap();
                let mut status = "200 OK";
                let export;
                let reply = if first.starts_with("GET /api/v1/workflows/") {
                    let parcel = first.starts_with("GET /api/v1/workflows/one ");
                    if !parcel && mode_now == "sync-failure" {
                        status = "503 Service Unavailable";
                        "{}"
                    } else {
                        let source = if parcel {
                            include_str!("../../../examples/flows/parcel.n8n.json")
                        } else {
                            include_str!("../../../examples/flows/routing.n8n.json")
                        };
                        let mut workflow: Value = serde_json::from_str(source).unwrap();
                        workflow["id"] = json!(if parcel { "one" } else { "two" });
                        workflow["updatedAt"] = json!("volatile");
                        export = workflow.to_string();
                        &export
                    }
                } else if first.starts_with("POST /webhook/test/judge ") {
                    let rows = body["expectations"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|question| json!({"key":question["key"],"score":0.97}))
                        .collect::<Vec<_>>();
                    export = serde_json::to_string(&rows).unwrap();
                    &export
                } else if first.starts_with("GET /api/v1/executions/abc?")
                    && mode_now == "node-error"
                {
                    r#"{"id":"abc","data":{"resultData":{"runData":{"Hosted check":[{"executionIndex":1}]},"error":{"node":{"name":"Hosted check"},"message":"private detail"}}}}"#
                } else if first.starts_with("GET /api/v1/executions/abc?") {
                    r#"{"id":"abc","data":{"resultData":{"runData":{"Check":[{"executionIndex":1}]}}}}"#
                } else {
                    match mode_now {
                        "different" => {
                            r#"{"text":"false","instruction":{"nested":[true,0]},"output":false,"nonce":7}"#
                        }
                        "timeout" => {
                            thread::sleep(Duration::from_millis(400));
                            "{}"
                        }
                        "malformed" => "not json",
                        "ack" => r#"{"message":"Workflow was started"}"#,
                        "node" => r#"{"output":true}"#,
                        "node-error" => {
                            status = "500 Internal Server Error";
                            r#"{"message":"private detail"}"#
                        }
                        _ => {
                            r#"{"text":"false","instruction":"Check whether the parcel arrived.","output":false,"nonce":7}"#
                        }
                    }
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nX-N8N-Execution-Id: abc\r\nConnection: close\r\n\r\n{}",
                    reply.len(),
                    reply
                );
            }
        });
        Self {
            base,
            requests,
            response,
            stop,
            worker: Some(worker),
        }
    }
    fn mode(&self, mode: &'static str) {
        *self.response.lock().unwrap() = mode;
    }
    fn take(&self) -> Vec<(String, String, Value)> {
        std::mem::take(&mut *self.requests.lock().unwrap())
    }
}
impl Drop for Stub {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let joined = self.worker.take().unwrap().join();
        if !thread::panicking() {
            joined.unwrap();
        }
    }
}

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        static COUNTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "execution tests {}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn put(&self, name: &str, bytes: impl AsRef<[u8]>) {
        let path = self.0.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }
    fn cli(&self, args: &[&str], input: Option<&str>, exit: i32) -> Value {
        self.cli_at("project.toml", args, input, exit)
    }

    fn cli_at(&self, config: &str, args: &[&str], input: Option<&str>, exit: i32) -> Value {
        let mut child = Command::new(env!("CARGO_BIN_EXE_n8n-rust"))
            .current_dir(&self.0)
            .env_remove("N8N_API_KEY")
            .env_remove("OPENROUTER_API_KEY")
            .args(["--project", config, "--json"])
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        if let Some(bytes) = input {
            stdin.write_all(bytes.as_bytes()).unwrap();
        }
        drop(stdin);
        let output = child.wait_with_output().unwrap();
        assert_eq!(
            output.status.code(),
            Some(exit),
            "{} {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let result = serde_json::from_slice(&output.stdout).unwrap();
        assert!(!String::from_utf8_lossy(&output.stdout).contains("scope-test-key"));
        result
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
#[ignore = "builds a standalone runner once with offline Cargo dependencies"]
fn direct_runs_comparison_and_network_boundaries() {
    let stub = Stub::new();
    let fixture = Fixture::new();
    for file in ["parcel.n8n.json", "parcel.md", "lab/parcel.md"] {
        fixture.put(
            &format!("examples/flows/{file}"),
            fs::read(format!("../../examples/flows/{file}")).unwrap(),
        );
    }
    let spec = include_str!("../../../n8n-rust.example.toml")
        .split("[[flows]]")
        .take(2)
        .collect::<Vec<_>>()
        .join("[[flows]]")
        + &format!(
            r#"
conformance = false
webhook = "test/parcel"
webhook_response = "object"
hosted_prompt_prefix = "hosted"
compare_ignore = ["/nonce"]

[n8n]
host = "{}"
api_key = "scope-test-key"
timeout_ms = 200
"#,
            stub.base
        );
    fixture.put("project.toml", &spec);
    fixture.cli(&["compile", "--strict"], None, 0);
    let params = ["run", "--engine", "n8n", "--flow", "parcel", "--input", "-"];
    let remote = fixture.cli(&params, Some(r#"{"text":"false"}"#), 0);
    assert_eq!(remote["outcomes"]["n8n"]["output"]["output"], false);
    assert!(
        fs::read_dir(fixture.0.join("tmp_output"))
            .unwrap()
            .all(|entry| entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with("publication-"))
    );
    let sent = stub.take();
    assert_eq!(sent.len(), 1);
    assert!(sent[0].0.starts_with("POST /webhook/test/parcel "));
    assert!(!sent[0].1.contains("x-n8n-api-key"));
    assert_eq!(sent[0].2["prompts"], "hosted/parcel.md");

    assert_eq!(
        fixture.cli(&params, Some(r#"{"text":null}"#), 2)["status"],
        "incomplete"
    );
    assert!(stub.take().is_empty());
    fixture.cli(
        &[
            "compare",
            "--flow",
            "parcel",
            "--input",
            "-",
            "--test",
            "Still in transit",
        ],
        Some("{}"),
        1,
    );
    assert!(stub.take().is_empty());

    let local = fixture.cli(
        &["run", "--flow", "parcel", "--input", "-", "--trace"],
        Some(r#"{"text":"false"}"#),
        0,
    );
    assert_eq!(local["outcomes"]["rust"]["output"]["output"], false);
    let events = local["outcomes"]["rust"]["trace"]["events"]
        .as_array()
        .unwrap();
    assert!(
        events
            .iter()
            .any(|event| event["kind"] == "finish" && event["node_id"] == "parcel-4")
    );
    assert!(stub.take().is_empty());
    let first = fixture.cli(
        &["compare", "--flow", "parcel", "--input", "-", "--trace"],
        Some(r#"{"text":"false"}"#),
        0,
    );
    assert_eq!(
        first["warnings"],
        json!(["Unknown workflow revision", "Unknown prompt identity"])
    );
    assert_eq!(first["ignoredFields"], json!(["/nonce"]));
    assert_eq!(first["outcomes"]["n8n"]["trace"]["nodes"], json!(["Check"]));
    let calls = stub.take();
    assert_eq!(calls.len(), 2);
    assert!(!calls[0].1.contains("scope-test-key"));
    assert!(calls[1].1.contains("x-n8n-api-key: scope-test-key"));

    let compare = |exit| {
        fixture.cli(
            &["compare", "--flow", "parcel", "--input", "-"],
            Some(r#"{"text":"false"}"#),
            exit,
        )
    };
    stub.mode("different");
    assert_eq!(compare(1)["differences"][0]["path"], "/instruction");
    assert_eq!(stub.take().len(), 1);
    for mode in ["malformed", "ack", "timeout"] {
        stub.mode(mode);
        let result = compare(2);
        assert_eq!(result["outcomes"]["rust"]["output"]["output"], false);
        assert_eq!(result["outcomes"]["n8n"]["status"], "incomplete");
        assert_eq!(result["outcomes"]["n8n"]["trace"]["available"], false);
        assert_eq!(stub.take().len(), 1);
    }
    stub.mode("node-error");
    let hosted_failure = fixture.cli(
        &["compare", "--flow", "parcel", "--input", "-", "--trace"],
        Some(r#"{"text":"false"}"#),
        2,
    );
    assert_eq!(hosted_failure["outcomes"]["rust"]["status"], "success");
    assert_eq!(
        hosted_failure["outcomes"]["n8n"]["error"]["node"],
        "Hosted check"
    );
    assert!(!hosted_failure.to_string().contains("private detail"));
    assert_eq!(stub.take().len(), 2);
    stub.mode("node");
    let result = fixture.cli(
        &["compare", "--flow", "parcel", "--input", "-"],
        Some(r#"{"text":"bad"}"#),
        2,
    );
    assert_eq!(result["outcomes"]["rust"]["error"]["node"], "Check");
    assert_eq!(result["outcomes"]["n8n"]["output"]["output"], true);
    assert_eq!(stub.take().len(), 1);

    let lab = fixture.cli(&["lab", "run", "--flow", "parcel"], None, 0);
    assert_eq!(lab["results"][0]["checks"][0]["status"], "pass");
    let full = fixture.cli(&["full"], None, 0);
    assert_eq!(
        full["results"][0]["run"]["outcomes"]["rust"]["reused"],
        true
    );
    let perf = fixture.cli(
        &[
            "perf",
            "--flow",
            "parcel",
            "--input",
            "-",
            "--iterations",
            "2",
        ],
        Some(r#"{"text":"false"}"#),
        0,
    );
    assert_eq!(perf["runs"].as_array().unwrap().len(), 2);
    assert!(stub.take().is_empty());

    fixture.put(
        "project.toml",
        spec.replace("webhook = \"test/parcel\"", ""),
    );
    fixture.cli(&params, Some("{}"), 2);
    assert!(stub.take().is_empty());
}

#[test]
fn management_sync_stages_all_exports_and_publishes_together() {
    let stub = Stub::new();
    let fixture = Fixture::new();
    for file in [
        "parcel.n8n.json",
        "routing.n8n.json",
        "parcel.md",
        "lab/parcel.md",
    ] {
        fixture.put(
            &format!("project/examples/flows/{file}"),
            fs::read(format!("../../examples/flows/{file}")).unwrap(),
        );
    }
    let spec = include_str!("../../../n8n-rust.example.toml")
        .split("[[flows]]")
        .take(3)
        .collect::<Vec<_>>()
        .join("[[flows]]")
        .replace(
            "lab = true",
            "lab = true\nconformance = false\nsync_id = \"one\"",
        )
        + &format!(
            "\nconformance = false\nsync_id = \"two\"\n[n8n]\nhost = {:?}\napi_key = \"scope-test-key\"\n",
            stub.base
        );
    let config = "settings/project.toml";
    fixture.put(
        config,
        spec.replace("project_root = \".\"", "project_root = \"../project\""),
    );
    fixture.cli_at(config, &["compile", "--strict"], None, 0);
    let path = fixture.0.join("project/examples/flows/parcel.n8n.json");
    let other = fixture.0.join("project/examples/flows/routing.n8n.json");
    let manifest = fixture.0.join("project/examples/generated/manifest.json");
    let original = fs::read(&path).unwrap();
    let previous = fs::read(&manifest).unwrap();
    stub.mode("sync-failure");
    let failure = fixture.cli_at(config, &["sync"], None, 1);
    assert_eq!(failure["downloaded"], json!(["parcel"]));
    assert!(failure.get("compile").is_none());
    assert_eq!(failure["published"], false);
    assert_eq!(fs::read(&path).unwrap(), original);
    assert_eq!(fs::read(&manifest).unwrap(), previous);
    let calls = stub.take();
    assert_eq!(calls.len(), 2);
    assert!(calls.iter().all(
        |(line, headers, _)| line.starts_with("GET /api/v1/workflows/")
            && headers.contains("x-n8n-api-key: scope-test-key")
    ));

    stub.mode("sync");
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        let held = fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&other)
            .unwrap();
        let failure = fixture.cli_at(config, &["sync"], None, 1);
        assert_eq!(failure["published"], false);
        drop(held);
        assert_eq!(fs::read(&path).unwrap(), original);
        assert_eq!(fs::read(&manifest).unwrap(), previous);
        assert_eq!(stub.take().len(), 2);
    }
    let synced = fixture.cli_at(config, &["sync"], None, 0);
    assert_eq!(synced["published"], true);
    assert!(synced["build"].is_null());
    let exported: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    assert_eq!(exported["id"], "one");
    assert!(exported.get("updatedAt").is_none());
    let exported: Value = serde_json::from_slice(&fs::read(other).unwrap()).unwrap();
    assert_eq!(exported["id"], "two");
    assert_ne!(fs::read(&manifest).unwrap(), previous);
    assert_eq!(stub.take().len(), 2);
    fixture.cli_at(config, &["compile", "--check", "--strict"], None, 0);

    fs::remove_file(fixture.0.join("project/examples/flows/parcel.n8n.json")).unwrap();
    let restored = fixture.cli_at(config, &["sync"], None, 0);
    assert_eq!(restored["published"], true);
    assert!(
        fixture
            .0
            .join("project/examples/flows/parcel.n8n.json")
            .is_file()
    );
}

#[test]
fn hosted_only_uses_explicit_contract_and_strips_transport_fields() {
    let stub = Stub::new();
    let fixture = Fixture::new();
    fixture.put(
        "project.toml",
        format!(
            r#"
schema = 1
project_root = "."
workflows = "flows"
prompts = "prompts"
labs = "labs"
[compile]
output = "generated"
[conformance]
cases = "cases"
[n8n]
host = "{}"
api_key = "scope-test-key"
[lab_execution]
hosted_local_prompts = true
hosted_judge_flow = "judge"
[[flows]]
slug = "hosted"
label = "Hosted contract"
compile = false
lab = true
webhook = "test/only"
webhook_response = "object"
input_contract = "contract.json"
[[flows]]
slug = "judge"
label = "Lab judge"
compile = false
webhook = "test/judge"
webhook_response = "full_array"
"#,
            stub.base
        ),
    );
    fixture.put(
        "contract.json",
        json!({"defaults":{"flag":true},"fields":[
            {"name":"flag","required":true,"ty":"boolean"},
            {"name":"credentials","required":false,"ty":"json"},
            {"name":"filename","required":false,"ty":"string"},
            {"name":"responses","required":false,"ty":"json"},
            {"name":"prompts","required":false,"ty":"string"}
        ]})
        .to_string(),
    );
    fixture.put(
        "labs/hosted.md",
        "# Shared\n\n```globals\nconst unused = false;\n```\n\n# Sample\n\n```vars\nconst helper = false;\nconst flag = helper;\nconst prompts = \"sample.md\";\n```\n\n| Field | Expectation | Check |\n| --- | --- | --- |\n| absent | empty or undefined | value |\n| text | should read naturally | semantic |\n",
    );
    fixture.put("prompts/sample.md", "# Sample\n");
    fixture.put(
        "flows/hosted.n8n.json",
        include_str!("../../../examples/flows/parcel.n8n.json"),
    );
    let args = ["run", "--engine", "n8n", "--flow", "hosted", "--input", "-"];
    let result=fixture.cli(&args,Some(r#"{"flag":false,"credentials":{"apiKey":"private"},"filename":"/local/only","responses":[{}]}"#),0);
    assert_eq!(
        result["outcomes"]["n8n"]["transportOmitted"],
        json!(["/credentials", "/filename", "/responses"])
    );
    let calls = stub.take();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].2, json!({"flag":false}));
    assert!(!calls[0].1.contains("scope-test-key"));
    assert!(!fixture.0.join("tmp_output").exists());
    fixture.cli(&args, Some(r#"{"flag":"false"}"#), 2);
    assert!(stub.take().is_empty());
    fixture.cli(&args, Some(r#"{"flag":false,"helper":false}"#), 2);
    assert!(stub.take().is_empty());

    let lab = [
        "lab", "run", "--engine", "n8n", "--flow", "hosted", "--test", "Sample",
    ];
    let result = fixture.cli(&lab, None, 0);
    let calls = stub.take();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].2["flag"], false);
    assert!(calls[0].2.get("unused").is_none());
    assert!(std::path::Path::new(calls[0].2["prompts"].as_str().unwrap()).is_absolute());
    assert!(calls[1].0.starts_with("POST /webhook/test/judge "));
    assert_eq!(result["results"][0]["checks"][0]["status"], "pass");
    assert_eq!(result["results"][0]["checks"][1]["score"], 0.97);
    stub.mode("malformed");
    let failed = fixture.cli(&lab, None, 1);
    assert_eq!(failed["results"][0]["run"]["ok"], false);
    assert_eq!(failed["results"][0]["checks"][0]["status"], "incomplete");
}
