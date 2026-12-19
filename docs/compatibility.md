# n8n compatibility

Run `n8n-rust compatibility --json` without a project file to see the tested node versions, selected defaults, package aliases, extension requirements and unverified candidates.

The tests use single-item workflows with execution order `v1`, one manual trigger, a raw Set named `Inputs` and no pinned data. Each row describes the behavior exercised in both the offline Rust consumer and local n8n runner.

| Node | Tested behavior |
| --- | --- |
| manualTrigger@1 | Starts the synthetic workflow |
| set@3.4 | Raw JSON defaults with overrides, manual string assignments and a terminal item with ordered keys |
| if@2.3 | A Boolean predicate with a true branch, a false branch and one shared continuation |
| mdprompt@1 | Load a Markdown prompt by relative path and read a named text section |
| booleanParse@1 | Convert JSON Boolean text and preserve the other item fields |
| callback@1 | Pass the item through at a join. Separate host tests check one local invocation |
| openRouterDecision@1 | Send state and questions, round the answer statistics and report the failing node for a scripted HTTP 400 |

The four custom types use the prefixes `n8n-nodes-rust.` and `n8n-nodes-base.` listed in [the alias table](../crates/n8n-rust-compiler/node-aliases.json). The pinned package loader checked their names and versions. A disposable self-hosted n8n 2.44.7 instance loaded the packed tarball and the four identifiers appeared in exports of the three saved synthetic workflows. Rust lint accepted the exports and verified source digests against their original bytes. Only the [listed defaults](../crates/n8n-rust-compiler/compatibility.json) were compared. No general loop, multi-item, arbitrary Code or trigger hosting support is implied.

## Local checks

Use Node 24, npm 11 and the workspace Rust toolchain. From the workspace root run the following in order.

```sh
npm ci --prefix packages/n8n-nodes-rust --ignore-scripts
npm --prefix packages/n8n-nodes-rust test
npm ci --prefix tools/conformance --ignore-scripts
npm --prefix tools/conformance test
npm --prefix packages/n8n-nodes-rust run test:packed
cargo test --locked -p n8n-rust-cli -p n8n-rust-compiler --tests -- --include-ignored
```

Set `TEST_N8N_LOADER=1` for the packed test to run n8n-core's loader on the isolated tarball installation. The package test uses npm's offline cache. The reference harness pins n8n-runner 0.0.7, n8n-core 2.44.4, n8n-workflow 2.44.2, n8n-nodes-base 1.121.6 and @n8n/n8n-nodes-langchain 1.122.7. npm reports transitive LangChain peer conflicts. Pinning @n8n/di 0.17.0 and @n8n/config 2.42.1 at the harness root lets the runner and core share their services.

## Self-hosted export check

The Windows export check used n8n 2.44.7, a loopback listener and a disposable SQLite database. The temporary host install used a consistent Vue 3.5.26 override after the registry returned incomplete metadata for two newer Vue releases. Install the packed node package in the host directory's `packed` subdirectory. With the n8n SQLite binary and Rust CLI built, run the following from the workspace root.

```powershell
node tools/conformance/tests/self-host.mjs tmp_output/host-2447 target/debug/n8n-rust.exe
```

The check saves untouched workflow exports under the host's `exports/workflows` directory and verifies the compiler's reported hashes against those files. Recording parcel/default, routing/standard and survey/failure from the exports produced the same results and normalized requests as recording the original synthetic workflows.

## Recording one synthetic case

Run `node tools/conformance/dist/record.js` with a single JSON request on stdin. The example below assumes the workspace root as the current directory. Use absolute paths when running elsewhere.

```json
{
  "source": "examples/flows/parcel.n8n.json",
  "prompts": "examples/flows",
  "scenario": { "inputs": { "text": "false" }, "responses": [] },
  "terminal": "Check"
}
```

The recorder writes one JSON recording to stdout on success. Supply `expectedFailureNode` for a declared error, `allItems` to capture an array or `inputContract` to validate inputs using the compiler's data-only contract. A case that references a lab title needs its inputs resolved before recording. Use only trusted synthetic workflows. Each recorder process configures a temporary n8n user folder and dummy credential, restricts TCP connections to the loopback fake and rejects unrecognized node types. These application checks do not provide OS isolation.

The packaged Markdown node requires an absolute `N8N_RUST_PROMPT_ROOT`. The decision node allows only the configured `N8N_RUST_OPENROUTER_BASE` or the OpenRouter API default when the variable is absent. The recorder sets both variables locally and uses no live credentials.

## Rejections

The [rejection fixtures](../crates/n8n-rust-compiler/tests/rejections) cover unsupported versions (FC201), parameters (FC205), fan-out (FC203), unsupported output structure (FC210) and expressions (FC306). Pattern-only nodes require a graph rewrite and otherwise produce FC501. Strict compile rejects warnings before publication.
