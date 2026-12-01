//! Ghostpost eval harness for scan-v1 gold suites.

pub mod cli;
pub mod compare;
pub mod manifest;
pub mod metrics;
#[cfg(test)]
mod policy_contract;
pub mod providers;
pub mod report;
pub mod runner;
pub mod validate;

pub use cli::{run_cli, ExitCode};
