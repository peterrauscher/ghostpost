//! Auth surface.
//!
//! Local smoke / session harness:
//! - Manual path: `POST /v1/auth/send-code` → emailed code → `POST /v1/auth/verify-code`,
//!   then export `GP_TEST_SESSION` from the native bearer token or web `gp_session` cookie.
//! - `scripts/local-upload-smoke.sh` should fail closed when auth env / session is missing.

pub mod catalog;
pub mod config;
pub mod cookies;
pub mod crypto;
pub mod extract;
pub mod keys;
pub mod problem;
pub mod provider;
pub mod purge;
pub mod reseal;
pub mod routes;
pub mod service;
pub mod store;
pub mod types;

pub use catalog::platforms_catalog;
pub use config::AuthConfig;
pub use provider::sdk::SdkWorkosProvider;
pub use provider::{
    ProviderAuthSession, ProviderError, ProviderUser, VerifiedWebhookEvent, WorkosIdentityProvider,
};
pub use service::AuthService;
pub use types::{AppSession, AuthClient, TenantContext};
