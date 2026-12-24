//! Privacy-preserving Sentry error reporting for the serving process.
//!
//! The SDK is opt-in via `SENTRY_DSN`. Events are constructed from static
//! categories and filtered stack locations only; request data, user identity,
//! breadcrumbs, contexts, exception text, source snippets, and arbitrary error
//! payloads never enter an event. The transport uses rustls via reqwest.

use ::sentry::protocol::{Event, Frame, Level, Stacktrace};
use ::sentry::types::Dsn;
use ::sentry::{ClientInitGuard, ClientOptions, Hub, MaxRequestBodySize};
use std::env;
use std::sync::Arc;
use std::time::Duration;

macro_rules! error_categories {
    ($($variant:ident => $label:literal),+ $(,)?) => {
        /// Static, non-identifying Sentry event categories.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum ErrorCategory {
            $($variant),+
        }

        impl ErrorCategory {
            pub const fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $label),+
                }
            }

            fn from_label(label: &str) -> Option<Self> {
                match label {
                    $($label => Some(Self::$variant),)+
                    _ => None,
                }
            }
        }
    };
}

error_categories! {
    ApiFlagsDatabase => "api.flags.db_error",
    ApiProfileDatabase => "api.profile.db_error",
    ApiScansDatabase => "api.scans.db_error",
    ApiArchiveImportsDatabase => "api.archive_imports.db_error",
    AuthInternal => "auth.internal",
    AuthProviderError => "auth.provider_error",
    WorkerHeartbeatError => "worker.heartbeat_error",
    WorkerSweeperError => "worker.sweeper_error",
    WorkerCancelRecoveryError => "worker.cancel_recovery_error",
    WorkerArchiveSweeperError => "worker.archive_sweeper_error",
    WorkerRetentionSweeperError => "worker.retention_sweeper_error",
    WorkerClaimError => "worker.claim_error",
    WorkerProcessError => "worker.process_error",
    WorkerImportFailed => "worker.import_failed",
    WorkerScanFailed => "worker.scan_failed",
    WorkerPurgeContentFailed => "worker.purge_content_failed",
    WorkerPurgeRetentionFailed => "worker.purge_retention_failed",
    WorkerAccountPurgeFailed => "worker.account_purge_failed",
    WorkerItemFailed => "worker.item_failed",
    ServeApiTaskExited => "serve.api_task_exited",
    ServeWorkerTaskExited => "serve.worker_task_exited",
    ServeShutdownDrainFailed => "serve.shutdown_drain_failed",
    ServeDatabaseError => "serve.database_error",
    ServeConfigError => "serve.config_error",
    ServeWorkerError => "serve.worker_error",
    ServeMigrationError => "serve.migration_error",
    ServeFatal => "serve.fatal",
    Panic => "panic",
}

fn client_options(dsn: Dsn) -> ClientOptions {
    ClientOptions {
        dsn: Some(dsn),
        environment: Some(
            env::var("SENTRY_ENVIRONMENT")
                .unwrap_or_else(|_| "production".into())
                .into(),
        ),
        max_breadcrumbs: 0,
        max_request_body_size: MaxRequestBodySize::None,
        send_default_pii: false,
        default_integrations: false,
        before_send: Some(Arc::new(sanitize_event)),
        shutdown_timeout: Duration::from_secs(2),
        ..ClientOptions::default()
    }
}

/// Called once at serve startup. The SDK reads SENTRY_RELEASE and flushes on drop.
pub fn init_sentry_from_env() -> Option<ClientInitGuard> {
    let raw = env::var("SENTRY_DSN").ok()?;
    if raw.trim().is_empty() {
        return None;
    }
    let Ok(dsn) = raw.trim().parse() else {
        tracing::warn!("Invalid SENTRY_DSN; error reporting disabled");
        return None;
    };
    let guard = ::sentry::init(client_options(dsn));

    // Do not use the default panic integration: panic payloads can contain user data.
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        capture_error(ErrorCategory::Panic);
        previous(info);
    }));
    Some(guard)
}

pub fn capture_error(category: ErrorCategory) {
    Hub::with_active(|hub| {
        hub.capture_event(Event {
            message: Some(category.as_str().to_owned()),
            level: Level::Error,
            stacktrace: ::sentry::integrations::backtrace::current_stacktrace(),
            ..Event::default()
        });
    });
}

/// Defense in depth: rebuild events from an allowlisted category and filtered
/// stack locations only, dropping any scope/integration-populated data.
fn sanitize_event(event: Event<'static>) -> Option<Event<'static>> {
    ErrorCategory::from_label(event.message.as_deref()?)?;
    let stacktrace = event.stacktrace.and_then(sanitize_stacktrace);
    Some(Event {
        event_id: event.event_id,
        timestamp: event.timestamp,
        level: Level::Error,
        message: event.message,
        stacktrace,
        platform: event.platform,
        release: event.release,
        environment: event.environment,
        sdk: event.sdk,
        ..Event::default()
    })
}

fn sanitize_stacktrace(stacktrace: Stacktrace) -> Option<Stacktrace> {
    let frames: Vec<Frame> = stacktrace
        .frames
        .into_iter()
        .map(|frame| Frame {
            function: frame.function,
            module: frame.module,
            package: frame.package,
            filename: frame.filename,
            lineno: frame.lineno,
            colno: frame.colno,
            in_app: frame.in_app,
            ..Frame::default()
        })
        .collect();
    if frames.is_empty() {
        None
    } else {
        Some(Stacktrace {
            frames,
            ..Stacktrace::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::sentry::protocol::{Breadcrumb, Request, User};

    #[test]
    fn sdk_drops_unrecognized_messages_and_sensitive_scope_data() {
        let client = ::sentry::Client::from_config(client_options(
            "https://key@example.net/1".parse().unwrap(),
        ));
        let mut event = Event {
            message: Some("private contact details".into()),
            request: Some(Request {
                url: Some("https://example.net/?private".parse().unwrap()),
                ..Request::default()
            }),
            user: Some(User {
                email: Some("private@example.net".into()),
                ..User::default()
            }),
            stacktrace: Some(Stacktrace {
                frames: vec![Frame {
                    filename: Some("runner.rs".into()),
                    lineno: Some(42),
                    abs_path: Some("/private/runner.rs".into()),
                    context_line: Some("private".into()),
                    ..Frame::default()
                }],
                ..Stacktrace::default()
            }),
            ..Event::default()
        };
        event.breadcrumbs.values.push(Breadcrumb {
            message: Some("private".into()),
            ..Breadcrumb::default()
        });
        assert!(client.prepare_event(event.clone(), None).is_none());
        event.message = Some(ErrorCategory::WorkerProcessError.as_str().into());
        let sent = serde_json::to_value(client.prepare_event(event, None).unwrap()).unwrap();
        assert_eq!(sent["message"], "worker.process_error");
        assert_eq!(sent["stacktrace"]["frames"][0]["lineno"], 42);
        assert!(!sent.to_string().contains("private"));
    }
}
