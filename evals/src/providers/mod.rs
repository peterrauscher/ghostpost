//! Eval LLM providers: offline stub and optional live jev.

mod jev;
mod stub;

use crate::validate::ScanBatchInput;
use anyhow::Result;
use async_trait::async_trait;

#[derive(Debug, Clone)]
pub struct CompletionRequest {
    pub case_id: String,
    pub user_payload_json: String,
}

#[derive(Debug, Clone)]
pub struct CompletionResponse {
    pub content_json: String,
    pub input_tokens: u32,
    pub output_tokens: u32,
    pub model_id: String,
    pub provider: &'static str,
    pub http_calls: u32,
    pub cost_usd: f64,
}

/// Classifier identity recorded on reports and used to break compare ties.
#[derive(Debug, Clone)]
pub struct ClassifierIdentity {
    pub version: &'static str,
    pub sha256: String,
}

#[async_trait]
pub trait EvalLlmProvider: Send + Sync {
    fn provider_id(&self) -> &'static str;
    fn identity(&self) -> ClassifierIdentity;
    async fn complete(&self, req: CompletionRequest) -> Result<CompletionResponse>;
}

pub fn build_provider(root: &std::path::Path, name: &str) -> Result<Box<dyn EvalLlmProvider>> {
    match name {
        "stub-deterministic" => Ok(Box::new(stub::StubDeterministicProvider::new(root)?)),
        "jev" => Ok(Box::new(jev::JevProvider::new(root)?)),
        other => anyhow::bail!("unknown provider: {other}"),
    }
}

/// Serialize batch input with canonical key order for the model.
pub fn serialize_input(input: &ScanBatchInput) -> Result<String> {
    // serde already uses camelCase; stable field order via struct definition
    Ok(serde_json::to_string(input)?)
}
