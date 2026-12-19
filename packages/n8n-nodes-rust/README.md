# n8n-nodes-rust

This package provides four community nodes for the independent n8n-rust compatibility project. The nodes are BooleanParse, Callback, MDPrompt and OpenRouterDecision. The compatibility checks used a self-hosted n8n 2.44.7 instance and the pinned `n8n-workflow` 2.44.2 peer.

Run these commands from the toolchain workspace root.

```sh
npm ci --prefix packages/n8n-nodes-rust --ignore-scripts
npm pack ./packages/n8n-nodes-rust
```

Install the resulting tarball with `npm install /absolute/path/to/n8n-nodes-rust-0.1.0.tgz` from the disposable host's community node package directory and restart the host. A default self-hosted n8n installation uses `~/.n8n/nodes`. Set `N8N_RUST_PROMPT_ROOT` to an absolute directory for Markdown prompts.

OpenRouterDecision uses the host's built-in OpenRouter credential. Set `N8N_RUST_OPENROUTER_BASE` to use a loopback fake during local synthetic testing. The node targets OpenRouter by default and can incur provider charges. Callback invokes a function attached to the item when one is present.
