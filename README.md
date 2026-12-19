# n8n-rust

n8n-rust is an independent compatibility project for compiling a subset of exported n8n workflows to Rust. The source workspace contains the runtime, compiler, CLI, community node package, local n8n recorder and private workbench.

The [compatibility table](docs/compatibility.md) lists the tested workflow shape, node versions and custom node aliases. The examples cover a single-item Set transform, Boolean branching with a shared continuation, Markdown prompts, callbacks and scripted OpenRouter decisions. General loops, multi-item workflows, arbitrary Code nodes and trigger hosting are outside the supported subset.

## Install from source

Use the Rust version in [rust-toolchain.toml](rust-toolchain.toml), a native linker and Node.js 24 with npm 11. On Windows with the MSVC Rust target, run the commands from an x64 Visual Studio developer shell with the C++ build tools and Windows SDK installed.

Run these commands from the workspace root. The CLI installs to Cargo's bin directory by default.

```sh
cargo install --locked --path crates/n8n-rust-cli
npm ci --prefix packages/n8n-nodes-rust --ignore-scripts
npm --prefix packages/n8n-nodes-rust run build
npm ci --prefix tools/conformance --ignore-scripts
npm --prefix tools/conformance run build
```

For an offline setup, prefetch the locked Cargo dependencies with `cargo fetch --locked` and populate the npm cache with the locked installs above while connected. Use `--offline` for subsequent Cargo and npm installs. The CLI builds runners offline, so keep the Rust toolchain, linker and dependency cache available for a cold build.

## Generate and replay the synthetic examples

```sh
n8n-rust --project n8n-rust.example.toml project describe --json
n8n-rust --project n8n-rust.example.toml compile --strict --recorder tools/conformance/dist/record.js --json
n8n-rust --project n8n-rust.example.toml compile --check --recorder tools/conformance/dist/record.js --json
n8n-rust --project n8n-rust.example.toml replay --flow parcel --scenario default --trace --json
n8n-rust --project n8n-rust.example.toml run --engine rust --flow survey --scenario success --json
```

Generation writes Rust modules and paired scenarios and recordings beneath the example output directory. The recorder runs against a scripted loopback provider. Replay uses existing fixtures and can run without Node.js. See [runner and workbench setup](docs/runner.md) for additional options.

| Command | Exit result |
| --- | --- |
| `compile` and `compile --check` | `0` for success or a fresh result, `1` for failure or drift |
| `replay` and `compare` | `0` for a match, `1` for a difference, `2` for incomplete execution |
| `run` | `0` for a successful result, `1` for a reported execution failure, `2` for incomplete execution |

Use `--json` to read the structured result, including when a command exits nonzero.

## Install nodes on a local n8n host

Run `npm pack ./packages/n8n-nodes-rust` and install the resulting tarball into the disposable host's community node package directory. The [node package README](packages/n8n-nodes-rust/README.md) lists the environment variables and tested host version. The [compatibility guide](docs/compatibility.md) records the local loader and export checks.

`run --engine n8n` and `compare` each send one POST to the configured webhook. These calls can trigger workflow side effects and provider charges. `sync` fetches configured workflows from the management API and can replace local workflow sources and generated output. See [execution and sync](docs/execution.md) for configuration and behavior.
