use sha2::{Digest, Sha256};
use std::{fs, path::Path};

fn add(hash: &mut Sha256, name: &str, bytes: &[u8]) {
    hash.update(name.as_bytes());
    hash.update([0]);
    hash.update((bytes.len() as u64).to_le_bytes());
    hash.update(bytes);
}

fn directory(hash: &mut Sha256, root: &Path, path: &Path) {
    let mut entries: Vec<_> = fs::read_dir(path)
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        if entry.file_type().unwrap().is_dir() {
            directory(hash, root, &path);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            let name = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            let text = fs::read_to_string(path).unwrap().replace("\r\n", "\n");
            add(hash, &name, text.as_bytes());
        }
    }
}

fn main() {
    let root = Path::new("../..");
    let mut hash = Sha256::new();
    for package in ["n8n-rust-cli", "n8n-rust-compiler", "n8n-rust-runtime"] {
        let name = format!("crates/{package}/src");
        println!("cargo:rerun-if-changed=../../{name}");
        directory(&mut hash, root, &root.join(name));
    }
    for name in [
        "Cargo.toml",
        "Cargo.lock",
        "crates/n8n-rust-cli/Cargo.toml",
        "crates/n8n-rust-compiler/Cargo.toml",
        "crates/n8n-rust-runtime/Cargo.toml",
        "crates/n8n-rust-compiler/compatibility.json",
        "crates/n8n-rust-cli/build.rs",
    ] {
        println!("cargo:rerun-if-changed=../../{name}");
        let text = fs::read_to_string(root.join(name))
            .unwrap()
            .replace("\r\n", "\n");
        add(&mut hash, name, text.as_bytes());
    }
    let identity: String = hash
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    println!("cargo:rustc-env=N8N_RUST_GENERATOR_ID={identity}");
}
