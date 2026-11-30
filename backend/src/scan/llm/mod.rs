//! Provider-neutral scan LLM port.
pub mod jev;
pub mod stub;

use async_trait::async_trait;
use thiserror::Error;
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct ScanCompletionRequest {
    pub user_payload_json: String,
    pub request_id: Uuid,
}

#[derive(Debug, Clone)]
pub struct ScanCompletionResponse {
    pub content_json: String,
    pub input_tokens: u32,
    pub output_tokens: u32,
    pub model_id: String,
    pub provider: &'static str,
    pub provider_request_id: Option<String>,
    pub latency_ms: u32,
    /// USD, computed by the provider from its own pricing.
    pub cost_usd: f64,
}

#[derive(Debug, Error)]
pub enum ScanLlmError {
    #[error("provider transport error")]
    Transport,
    #[error("provider rejected request")]
    Rejected,
    #[error("provider rate limited")]
    RateLimited { retry_after_ms: Option<u64> },
    #[error("provider unavailable")]
    Unavailable,
    #[error("provider timeout")]
    Timeout,
    #[error("provider misconfigured: {0}")]
    Misconfigured(String),
}

impl ScanLlmError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Transport => "SCAN_PROVIDER_TRANSPORT",
            Self::Rejected => "SCAN_PROVIDER_REJECTED",
            Self::RateLimited { .. } => "SCAN_PROVIDER_RATE_LIMITED",
            Self::Unavailable => "SCAN_PROVIDER_UNAVAILABLE",
            Self::Timeout => "SCAN_PROVIDER_TIMEOUT",
            Self::Misconfigured(_) => "SCAN_PROVIDER_MISCONFIGURED",
        }
    }

    pub fn is_retryable_transport(&self) -> bool {
        matches!(
            self,
            Self::RateLimited { .. } | Self::Unavailable | Self::Timeout | Self::Transport
        )
    }
}

#[async_trait]
pub trait ScanLlmProvider: Send + Sync {
    fn provider_id(&self) -> &'static str;
    /// Version of the classifier's question set, recorded on each attempt.
    fn prompt_version(&self) -> &'static str;
    /// SHA-256 of that question set; also keys batch ids.
    fn prompt_sha256(&self) -> [u8; 32];
    async fn complete(
        &self,
        req: ScanCompletionRequest,
    ) -> Result<ScanCompletionResponse, ScanLlmError>;
}

/// Build provider from env. `jev` requires `TYPESAFE_API_KEY`.
pub fn build_provider_from_env() -> Result<std::sync::Arc<dyn ScanLlmProvider>, ScanLlmError> {
    let name = std::env::var("SCAN_LLM_PROVIDER").unwrap_or_else(|_| "stub-deterministic".into());
    match name.as_str() {
        // `StubDeterministicProvider` is a unit struct whose `Default` impl
        // keeps the trait surface consistent; `Type::default()` is the
        // documented construction here.
        #[allow(clippy::default_constructed_unit_structs)]
        "stub-deterministic" => Ok(std::sync::Arc::new(
            stub::StubDeterministicProvider::default(),
        )),
        "jev" => Ok(std::sync::Arc::new(jev::JevScanProvider::from_env()?)),
        other => Err(ScanLlmError::Misconfigured(format!(
            "unknown SCAN_LLM_PROVIDER={other}"
        ))),
    }
}
