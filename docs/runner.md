# Runner and offline replay

Build the local recorder and compile a synthetic project once before replay. A replay uses the generated Rust modules and existing fixture pair.

```powershell
npm.cmd --prefix tools/conformance run build
cargo build --locked -p n8n-rust-cli
target/debug/n8n-rust --project n8n-rust.example.toml compile --strict --json
target/debug/n8n-rust --project n8n-rust.example.toml runner describe --json
target/debug/n8n-rust --project n8n-rust.example.toml replay --flow survey --scenario success --trace --json
target/debug/n8n-rust --project n8n-rust.example.toml replay --flow survey --scenario failure --json
```

The runner reads JSON from stdin and returns one reply on stdout. Protocol version 1 includes a request ID, generation digest and executable fingerprint. The request action is `metadata`, `validate`, `execute` or `replay`. Validation applies the registered defaults. `execute` uses offline providers and supports an absolute `prompt_root` for filesystem prompts. `replay` uses an in-process response queue and embedded prompts. Traces contain bounded node names and lifecycle events. Events carry original IDs where available, branch choices, and synthetic joins. Trace events omit input and output values.

The CLI verifies source and prompt freshness before dispatch. Replay compares the normalized requests and terminal result or attributed failing node against existing fixtures. Exit 0 means match, 1 means difference and 2 means incomplete. Replay preserves the fixture bytes.

Named Rust lab tests and lab timing runs use the generated contract and executable from the last successful build. They read the current prompt files from disk. A change to n8n or to a local workflow export takes effect after a new Sync and rebuild. If the compiled artifacts or matching runner are missing, the lab reports a rebuild is needed.

## Builds

The generated runner uses the development runtime by path and exact version. Cargo resolves its lockfile offline, then builds with locked dependencies under `tmp_output/<fingerprint-prefix>`. The cache entry contains the full fingerprint, executable and lockfile digests, build logs and target directory. The abbreviated directory name keeps MSVC linker paths short. Concurrent jobs share a file lock for the build. A cached binary must confirm its full identity before the CLI accepts its result.

Projects can define a runner in their root Cargo workspace.

```toml
[runner]
package = "my-runner"
binary = "my-runner"
```

Implement the runtime's `runner::Registry` using the generated registry and call `runner::serve` with `env!("N8N_RUST_GENERATION")` and `env!("N8N_RUST_EXECUTABLE")`. See the [generated runner template](../crates/n8n-rust-cli/templates/runner_template.rs). The CLI fingerprints local Cargo package sources and dependency resolution. The custom workspace must have a lockfile and cached dependencies for offline builds.

## Workbench

To run the UI in development from the repository root:

```powershell
cargo build --locked -p n8n-rust-cli
npm.cmd --prefix apps/n8n-rust-ui ci --ignore-scripts
npm.cmd --prefix apps/n8n-rust-ui run dev
```

The dev server discovers `n8n-rust.toml` by walking up from the app directory. Set `project_root` in the TOML to the target checkout, or launch with `N8N_RUST_PROJECT` pointing to a different TOML file. The editor uses `prompts` and `labs` relative to the selected root. The dev server uses the local debug build when available. Set `N8N_RUST_BIN` to an absolute path to override it. If the debug build is absent, the server looks for `n8n-rust` on PATH.

From the toolchain directory, build the SvelteKit workbench and start the packaged server with a synthetic project.
On Windows, cold MSVC runner builds require Visual Studio or Build Tools with the C++ toolset and Windows SDK. The workbench passes `ProgramData` to the runner build so Rust can discover the installed tools from a regular terminal.

```powershell
npm.cmd --prefix apps/n8n-rust-ui ci --ignore-scripts
npm.cmd --prefix apps/n8n-rust-ui run build
$env:N8N_RUST_RECORDER = (Resolve-Path tools/conformance/dist/record.js).Path
node apps/n8n-rust-ui/scripts/launch.mjs --project n8n-rust.example.toml --bin target/debug/n8n-rust.exe
```

Open the loopback URL printed at startup. The launcher accepts an absolute project path from any working directory. Without `--project`, it uses `N8N_RUST_PROJECT` or searches upward for `n8n-rust.toml`. Without `--bin`, it uses `N8N_RUST_BIN` or the installed `n8n-rust` on PATH. The launcher reads the adapter's public server entry point from `build`. A relocated installation needs `build`, `scripts`, `package.json` and the production npm dependencies.

Choose Compile project to create the contract and recordings. Reload the catalog after editing TOML. Open a flow's Prompt or Lab to edit its local Markdown. Choose Replay to exercise recorded scenarios offline. Run hosted, Compare and Sync project require confirmation for each submission. Compare keeps the Rust result when the hosted request times out. Job polling and Socket.IO delivery use the workbench's session cookie.

After building the CLI, recorder and workbench, run `npm.cmd --prefix apps/n8n-rust-ui test` to exercise the packaged server and worker with a relocated project and a loopback n8n stub. Run `node apps/n8n-rust-ui/tests/generate-fixtures.mjs` to refresh the TypeScript catalog and lab fixtures from the synthetic CLI.
