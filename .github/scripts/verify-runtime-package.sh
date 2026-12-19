#!/usr/bin/env bash
set -euo pipefail

scratch=$(mktemp -d "$RUNNER_TEMP/n8n-rust-runtime.XXXXXX")
export CARGO_TARGET_DIR="$scratch/target"
version=$(cargo metadata --locked --no-deps --format-version 1 \
  | jq -er '.packages[] | select(.name == "n8n-rust-runtime") | .version')
package="n8n-rust-runtime-$version"
cargo package --locked -p n8n-rust-runtime --list
cargo package --locked -p n8n-rust-runtime
cargo publish -p n8n-rust-runtime --registry crates-io --locked --dry-run

tar -xz -C "$scratch" < "$CARGO_TARGET_DIR/package/$package.crate"
cmp LICENSE "$scratch/$package/LICENSE"
manifest="$scratch/$package/Cargo.toml"
cargo test --locked --manifest-path "$manifest"
cargo test --locked --manifest-path "$manifest" --no-default-features
