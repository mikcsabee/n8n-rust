//! Invoke the independent n8n recorder for a staged workflow.
use crate::{cases::PreparedCase, error::CliError};
use n8n_rust_runtime::contract::InputContract;
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

/// Use an explicit recorder entry point and return its exact validated JSON bytes.
pub fn record(
    entry: &Path,
    source: &Path,
    prompts: &Path,
    case: &PreparedCase,
    contract: &InputContract,
    source_digest: &str,
) -> Result<Vec<u8>, CliError> {
    let source = source.canonicalize()?;
    let payload = serde_json::to_vec(&json!({
        "source": source, "prompts": prompts.canonicalize()?,
        "scenario": case.scenario, "inputContract": contract,
        "expectedFailureNode": case.expected_failure_node,
        "aliases": n8n_rust_compiler::compile::aliases(),
        "terminal": case.terminal, "allItems": case.all_items
    }))?;
    let mut child = Command::new("node")
        .arg(entry.canonicalize()?)
        .current_dir(source.parent().expect("staged source has a parent"))
        .env_remove("NODE_OPTIONS")
        .env_remove("NODE_PATH")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let input = child.stdin.take().expect("piped stdin");
    let stdout = child.stdout.take().expect("piped stdout");
    let stderr = child.stderr.take().expect("piped stderr");
    let bytes = thread::scope(|scope| {
        let writer = scope.spawn(move || {
            let mut input = input;
            input.write_all(&payload)
        });
        let out = scope.spawn(move || read_bounded(stdout));
        let err = scope.spawn(move || read_bounded(stderr));
        let start = Instant::now();
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Ok(status),
                Ok(None) if start.elapsed() < Duration::from_secs(60) => {
                    thread::sleep(Duration::from_millis(25))
                }
                result => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break Err(match result {
                        Err(error) => error,
                        _ => std::io::Error::other("Recorder timed out"),
                    });
                }
            }
        };
        let written = writer.join().expect("recorder stdin thread");
        let (bytes, overflow) = out.join().expect("recorder stdout thread")?;
        let (diagnostics, _) = err.join().expect("recorder stderr thread")?;
        let status = status?;
        if !status.success() {
            return Err(CliError::message(format!(
                "Recorder failed for case {}: {}",
                case.id,
                String::from_utf8_lossy(&diagnostics[..diagnostics.len().min(2048)]).trim()
            )));
        }
        written?;
        if overflow {
            return Err(CliError::message("Recorder exceeded the output limit"));
        }
        Ok(bytes)
    })?;
    verify(&bytes, source_digest, case)?;
    Ok(bytes)
}

pub(crate) fn read_bounded(mut stream: impl Read) -> std::io::Result<(Vec<u8>, bool)> {
    const LIMIT: usize = 8 * 1024 * 1024;
    let mut result = Vec::new();
    let mut overflow = false;
    let mut chunk = [0; 8192];
    loop {
        let length = stream.read(&mut chunk)?;
        if length == 0 {
            return Ok((result, overflow));
        }
        let keep = length.min(LIMIT - result.len());
        result.extend_from_slice(&chunk[..keep]);
        overflow |= keep != length;
    }
}

fn verify(bytes: &[u8], source_digest: &str, case: &PreparedCase) -> Result<(), CliError> {
    let recording: Value = serde_json::from_slice(bytes)?;
    let result = recording["result"].as_object();
    let valid_outcome = result.is_some_and(|result| {
        result.len() == 1
            && match &case.expected_failure_node {
                Some(node) => {
                    result.get("error").and_then(|error| error["node"].as_str())
                        == Some(node.as_str())
                }
                None => result
                    .get("output")
                    .is_some_and(|value| !case.all_items || value.is_array()),
            }
    });
    let requests = recording["requests"].as_array();
    if recording["flowSha256"] != source_digest
        || !valid_outcome
        || !requests.is_some_and(|requests| {
            requests.len() == case.scenario.responses.len()
                && requests
                    .iter()
                    .zip(&case.scenario.responses)
                    .all(|(request, reply)| {
                        request["path"].as_str().is_some_and(|path| {
                            reply
                                .path
                                .as_deref()
                                .is_none_or(|expected| path == expected)
                        })
                    })
        })
    {
        return Err(CliError::message(format!(
            "Invalid reference recording for case {}",
            case.id
        )));
    }
    Ok(())
}
