# Direct runs, comparison, labs and sync

Run `compile` once to publish a verified input contract with the generated modules. Projects compiled before this feature need a fresh compile. Use exactly one input source for each direct run or comparison.

```powershell
target/debug/n8n-rust --project n8n-rust.example.toml run --flow parcel --test "Still in transit" --json
'{"text":"false"}' | target/debug/n8n-rust --project n8n-rust.example.toml run --flow parcel --input - --json
target/debug/n8n-rust --project n8n-rust.example.toml single --flow parcel --scenario default --trace --json
target/debug/n8n-rust --project n8n-rust.example.toml lab run --flow parcel --json
target/debug/n8n-rust --project n8n-rust.example.toml perf --flow parcel --input input.json --iterations 3 --json
```

Rust is the default. A scenario supplies the scripted provider queue for Rust. Plain JSON runs use offline services. Named Rust lab tests can call OpenRouter when `OPENROUTER_API_KEY` or `[lab_execution].openrouter_api_key` is configured. `lab run` evaluates each configured `knownModels` entry for workflows with a model input. It applies deterministic checks to the completed output and uses `[lab_execution].judge_model` for semantic checks. `full` runs the configured labs. `perf` reports execution times separately from runner builds.

With `lab run --engine n8n`, set `[lab_execution].hosted_judge_flow` to the slug of the workflow that accepts the lab judge payload and returns an array of verdicts. For a loopback n8n instance that reads prompts from the same disk, `[lab_execution].hosted_local_prompts = true` sends the validated prompt path. Other hosted runs use relative prompt references. The default OpenRouter endpoint can be overridden with `[lab_execution].openrouter_base_url` for an HTTPS provider or a loopback test server.

## Hosted execution

Set `n8n.host` and declare `webhook` and `webhook_response` on a flow. A webhook path is relative to the host's `/webhook/` route. The supported response shapes are `object`, `single_item_array` and `full_array`. A hosted-only flow can supply a project-relative `input_contract` file with the compiler's input contract format.

`run --engine n8n` sends one POST. `compare` runs each engine once after validation. Both can cause side effects and cost on the configured host. The request excludes management credentials, scripted responses and local filesystem paths. `hosted_prompt_prefix` can prefix relative prompt references for the host. Acknowledgements and malformed responses are incomplete.

Comparison returns both outcomes, timings, trace availability and JSON Pointer differences. It honors the flow's explicit `compare_ignore` list. Set `X-N8N-Rust-Revision` and `X-N8N-Rust-Prompt` response headers to report the host's SHA-256 identities. The local revision hashes the exported workflow. The prompt identity hashes the JSON map of logical prompt paths to prompt content digests. Unknown or different identities appear as warnings. Exit 0 means matching output, 1 means different output and 2 means incomplete.

With `--trace`, Rust can report bounded node events with original IDs and branch choices. Hosted details require a correlated `X-N8N-Execution-Id` and a configured management API key. The management request uses the configured host and verifies the returned execution ID. When details are unavailable, comparison still reports the outputs.

## Sync

`sync` fetches only catalog entries with a `sync_id`. It validates the returned IDs, strips volatile export fields, then compiles a staged copy. The workflow sources and generated output commit in one transaction. A failed download leaves both untouched. Use `sync --verify` to explicitly build and replay the compiled flows after committing on a trusted project. If that build fails, `runner describe` and `replay` can retry from the committed generation without downloading again.
