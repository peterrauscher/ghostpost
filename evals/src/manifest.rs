//! Schema-mirror and gold-suite verification.

use crate::runner::GoldCase;
use anyhow::{Context, Result};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::Path;

#[derive(Debug, thiserror::Error)]
pub enum VerifyError {
    #[error("{0}")]
    Hash(String),
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

const SCHEMA_FILES: [&str; 2] = [
    "scan_input_v1.schema.json",
    "scan_output_v1.schema.json",
];

const GOLD_FILES: [&str; 2] = ["scan-v1.core.jsonl", "scan-v1.edge.jsonl"];

pub fn verify_manifests(root: &Path) -> Result<(), VerifyError> {
    for name in SCHEMA_FILES {
        let local_path = root.join("manifests/schemas").join(name);
        let backend_path = root.join("../backend/src/scan/schema").join(name);
        let local = fs::read(&local_path)
            .with_context(|| format!("read {}", local_path.display()))
            .map_err(VerifyError::Other)?;
        let backend = fs::read(&backend_path)
            .with_context(|| format!("read {}", backend_path.display()))
            .map_err(VerifyError::Other)?;
        let parsed: serde_json::Value = serde_json::from_slice(&local)
            .with_context(|| format!("parse schema {}", local_path.display()))
            .map_err(VerifyError::Other)?;
        if !parsed.is_object() {
            return Err(VerifyError::Other(anyhow::anyhow!(
                "schema root must be object: {name}"
            )));
        }
        if local != backend {
            return Err(VerifyError::Hash(format!(
                "schema mirror mismatch: {name}"
            )));
        }
    }

    for name in GOLD_FILES {
        let path = root.join("manifests/gold").join(name);
        let raw = fs::read_to_string(&path)
            .with_context(|| format!("read gold {name}"))
            .map_err(VerifyError::Other)?;
        let mut count = 0usize;
        for (i, line) in raw.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            serde_json::from_str::<GoldCase>(line)
                .with_context(|| format!("parse {name} line {}", i + 1))
                .map_err(VerifyError::Other)?;
            count += 1;
        }
        if count == 0 {
            return Err(VerifyError::Other(anyhow::anyhow!("empty gold: {name}")));
        }
    }

    Ok(())
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    hex::encode(h.finalize())
}
