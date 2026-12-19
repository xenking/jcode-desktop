//! One model for every error row in the transcript: what failed, the text it
//! failed with, and whether the owner dismissed it. The actions a row offers
//! are derived from it in one place ([`ErrorRow::actions`]), and one renderer
//! draws them (`Panel::render_error_card`).
use serde::{Deserialize, Serialize};

pub(super) fn is_cache_pause_message(message: &str) -> bool {
    let marker = b"paused by cache protection:";
    message
        .as_bytes()
        .windows(marker.len())
        .any(|part| part.eq_ignore_ascii_case(marker))
}

/// Where an error came from. It decides which recovery actions make sense.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorSource {
    /// A Desktop or command failure: bad usage, a file that could not be
    /// saved, a question that is no longer pending. Nothing to retry.
    Local,
    /// The runtime failed the turn and said why.
    Runtime(jcode_sdk::api::ErrorCode),
    /// Automatic retry of a failed turn gave up. Retry runs recovery again.
    RecoveryPaused {
        /// The provider failure the last automatic retry ended with.
        last_failure: String,
    },
}

/// An error row. Reads the shapes older snapshots stored (`Error("text")` and
/// `RuntimeError { code, message }`), so a hot reload keeps them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(from = "ErrorRowWire")]
pub struct ErrorRow {
    pub(crate) source: ErrorSource,
    pub(crate) message: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) dismissed: bool,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum ErrorRowWire {
    Row {
        source: ErrorSource,
        message: String,
        #[serde(default)]
        dismissed: bool,
    },
    Runtime {
        code: jcode_sdk::api::ErrorCode,
        message: String,
    },
    Text(String),
}

impl From<ErrorRowWire> for ErrorRow {
    fn from(wire: ErrorRowWire) -> Self {
        match wire {
            ErrorRowWire::Row {
                source,
                message,
                dismissed,
            } => Self {
                source,
                message,
                dismissed,
            },
            ErrorRowWire::Runtime { code, message } => Self::runtime(code, message),
            ErrorRowWire::Text(message) => Self::local(message),
        }
    }
}

/// What the owner can do with an error row, in the order the card shows them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ErrorAction {
    /// Continue the failed turn, or run automatic recovery again.
    Retry,
    /// Lift the cache-protection pause on the session.
    ResumeSession,
    ChooseModel,
    LogIn,
    Copy,
    Dismiss,
}

/// What a turn failure is about, read from the runtime's text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FailureKind {
    Auth,
    AccessCheck,
    Model,
    Quota,
    Failover,
    CachePause,
    Other,
}

/// The session state an error row's actions depend on.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct ErrorContext {
    /// The row is the failure that ended the latest turn, and the session is
    /// idle with nothing after it.
    pub(crate) current: bool,
    /// Queued prompts run next; they take priority over a retry.
    pub(crate) queued_prompts: bool,
}

impl ErrorRow {
    pub(crate) fn local(message: impl Into<String>) -> Self {
        Self::new(ErrorSource::Local, message)
    }

    pub(crate) fn runtime(code: jcode_sdk::api::ErrorCode, message: impl Into<String>) -> Self {
        Self::new(ErrorSource::Runtime(code), message)
    }

    pub(crate) fn recovery_paused(attempts: u32, last_failure: String) -> Self {
        let retries = if attempts == 1 { "retry" } else { "retries" };
        Self::new(
            ErrorSource::RecoveryPaused {
                last_failure: last_failure.clone(),
            },
            format!(
                "Automatic recovery paused after {attempts} {retries}. Last failure: {last_failure}"
            ),
        )
    }

    fn new(source: ErrorSource, message: impl Into<String>) -> Self {
        Self {
            source,
            message: message.into(),
            dismissed: false,
        }
    }

    /// Whether the row is a turn failure, whose text is the runtime's.
    pub(crate) fn is_turn_failure(&self) -> bool {
        !matches!(self.source, ErrorSource::Local)
    }

    pub(super) fn is_cache_pause(&self) -> bool {
        match &self.source {
            ErrorSource::Runtime(_) => is_cache_pause_message(&self.message),
            ErrorSource::RecoveryPaused { last_failure } => is_cache_pause_message(last_failure),
            ErrorSource::Local => false,
        }
    }

    /// Whether retrying can succeed without the owner changing anything:
    /// paused recovery, or a runtime failure the SDK classes as transient or
    /// as a rate limit with a short wait. Credentials, quota and refused
    /// requests fail the same way again.
    pub(crate) fn retryable(&self) -> bool {
        match &self.source {
            ErrorSource::Local => false,
            ErrorSource::RecoveryPaused { .. } => true,
            ErrorSource::Runtime(_) => match jcode_sdk::classify_failure(&self.message, None) {
                jcode_sdk::FailureKind::Transient => true,
                jcode_sdk::FailureKind::RateLimited { retry_after } => retry_after
                    .is_none_or(|wait| wait <= jcode_sdk::turn_retry::MAX_RATE_LIMIT_WAIT),
                jcode_sdk::FailureKind::Permanent => false,
            },
        }
    }

    /// The actions this row offers. Every row can be copied and dismissed. A
    /// retryable failure that is still the current one can be retried unless
    /// queued prompts run next; a cache-protection pause has its own resume.
    pub(crate) fn actions(&self, kind: FailureKind, context: ErrorContext) -> Vec<ErrorAction> {
        let mut actions = Vec::new();
        if self.is_turn_failure() && context.current {
            if kind == FailureKind::CachePause {
                actions.push(ErrorAction::ResumeSession);
            } else if !context.queued_prompts && self.retryable() {
                actions.push(ErrorAction::Retry);
            }
        }
        if matches!(
            kind,
            FailureKind::Auth | FailureKind::Model | FailureKind::Quota | FailureKind::Failover
        ) {
            actions.push(ErrorAction::ChooseModel);
        }
        if matches!(kind, FailureKind::Auth | FailureKind::Quota) {
            actions.push(ErrorAction::LogIn);
        }
        actions.extend([ErrorAction::Copy, ErrorAction::Dismiss]);
        actions
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jcode_sdk::api::ErrorCode;

    const CURRENT: ErrorContext = ErrorContext {
        current: true,
        queued_prompts: false,
    };

    #[test]
    fn every_error_can_be_dismissed_and_copied() {
        for row in [
            ErrorRow::local("This question is no longer pending."),
            ErrorRow::runtime(ErrorCode::Internal, "boom"),
            ErrorRow::recovery_paused(3, "connection reset".into()),
        ] {
            for context in [CURRENT, ErrorContext::default()] {
                let actions = row.actions(FailureKind::Other, context);
                assert!(actions.ends_with(&[ErrorAction::Copy, ErrorAction::Dismiss]));
            }
        }
    }

    #[test]
    fn retryable_failures_retry_while_current_and_others_never_do() {
        let local = ErrorRow::local("Usage: `/rename <title>`.");
        assert!(
            !local
                .actions(FailureKind::Other, CURRENT)
                .contains(&ErrorAction::Retry)
        );
        // Sending the same request again is refused the same way.
        let refused = ErrorRow::runtime(
            ErrorCode::Internal,
            "The projected request to claude-opus-5-5 still needs ~154K tokens (target <150K); refusing to send it",
        );
        assert_eq!(
            refused.actions(FailureKind::Other, CURRENT),
            [ErrorAction::Copy, ErrorAction::Dismiss]
        );
        let reset = ErrorRow::runtime(
            ErrorCode::Internal,
            "503 Service Unavailable: connection reset",
        );
        assert_eq!(
            reset.actions(FailureKind::Other, CURRENT)[0],
            ErrorAction::Retry
        );
        let paused = ErrorRow::recovery_paused(3, "stream error: connection reset".into());
        assert_eq!(
            paused.message,
            "Automatic recovery paused after 3 retries. Last failure: stream error: connection reset"
        );
        assert_eq!(
            paused.actions(FailureKind::Other, CURRENT)[0],
            ErrorAction::Retry
        );
        // An older failure, or one with queued prompts waiting, is not retried.
        assert!(
            !paused
                .actions(FailureKind::Other, ErrorContext::default())
                .contains(&ErrorAction::Retry)
        );
        let queued = ErrorContext {
            current: true,
            queued_prompts: true,
        };
        assert!(
            !paused
                .actions(FailureKind::Other, queued)
                .contains(&ErrorAction::Retry)
        );
    }

    #[test]
    fn account_failures_offer_their_fixes_and_a_cache_pause_resumes() {
        let auth = ErrorRow::runtime(ErrorCode::Internal, "token refresh failed");
        assert_eq!(
            auth.actions(FailureKind::Auth, CURRENT),
            [
                ErrorAction::ChooseModel,
                ErrorAction::LogIn,
                ErrorAction::Copy,
                ErrorAction::Dismiss
            ]
        );
        let paused = ErrorRow::runtime(ErrorCode::Internal, "Paused by cache protection: x");
        assert_eq!(
            paused.actions(FailureKind::CachePause, CURRENT),
            [
                ErrorAction::ResumeSession,
                ErrorAction::Copy,
                ErrorAction::Dismiss
            ]
        );
    }

    #[test]
    fn snapshots_from_before_error_rows_still_load() {
        let text: ErrorRow = serde_json::from_str(r#""Send failed""#).unwrap();
        assert_eq!(text, ErrorRow::local("Send failed"));
        let runtime: ErrorRow =
            serde_json::from_str(r#"{"code":"internal","message":"boom"}"#).unwrap();
        assert_eq!(runtime, ErrorRow::runtime(ErrorCode::Internal, "boom"));
        let mut row = ErrorRow::recovery_paused(1, "reset".into());
        row.dismissed = true;
        let round: ErrorRow = serde_json::from_str(&serde_json::to_string(&row).unwrap()).unwrap();
        assert_eq!(round, row);
    }
}
