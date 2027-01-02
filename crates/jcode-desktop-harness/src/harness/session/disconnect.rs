//! Classify session connection failures before scheduling another attempt.
use crate::harness::protocol::Update;
use crate::harness::updates::UpdateSender;
use jcode_sdk::{Error, ErrorKind, PairedFailure, api::ErrorCode};
use std::time::Duration;

pub(super) const RESUME_OWNER_BACKOFF: [Duration; 3] = [
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(4),
];

/// Wait before the next attach after `conflicts` consecutive owner rejections.
///
/// The first few retries are quick, since the owner is often mid-reconnect.
/// A rejection that persists means another connection really holds the
/// session; every retry spawns a fresh bridge process, so back off to 10 min.
pub(in crate::harness) fn resume_owner_delay(conflicts: usize) -> Duration {
    RESUME_OWNER_BACKOFF
        .get(conflicts)
        .copied()
        .unwrap_or_else(|| {
            let steps = (conflicts - RESUME_OWNER_BACKOFF.len()).min(4) as u32;
            Duration::from_secs(60 << steps).min(Duration::from_secs(600))
        })
}

pub(super) fn is_permanent_connection_failure(error: &Error) -> bool {
    matches!(
        error.kind,
        ErrorKind::CloudAuth
            | ErrorKind::CloudNotEntitled
            | ErrorKind::CloudNotConfigured
            | ErrorKind::HostKeyMismatch
            | ErrorKind::Paired(
                PairedFailure::Revoked
                    | PairedFailure::NoToken
                    | PairedFailure::WrongOrigin
                    | PairedFailure::TooOld
                    | PairedFailure::Tls
            )
            | ErrorKind::Harness(
                ErrorCode::UnsupportedVersion
                    | ErrorCode::UnknownRequest
                    | ErrorCode::InvalidRequest
            )
    )
}

pub(super) fn resume_owner_is_busy(error: &Error, session_id: &str) -> bool {
    if error.kind == ErrorKind::Harness(ErrorCode::SessionBusy) {
        return true;
    }
    if !matches!(
        error.kind,
        ErrorKind::Harness(ErrorCode::UnknownSession | ErrorCode::Internal)
    ) {
        return false;
    }
    // Older bridges label all targeted attach errors UnknownSession and
    // discard the precise rejection's retry_after_secs. Match the daemon's
    // response for this session only, not any unknown session or turn error.
    let message = error.message.as_str();
    message.strip_prefix("Session '").and_then(|rest| {
        rest.strip_suffix("' is already live but could not be shared safely with this connection.")
    }) == Some(session_id)
        || message
            .strip_prefix("Failed to restore session: Session ")
            .and_then(|rest| rest.strip_suffix(" still has a runtime owner"))
            == Some(session_id)
}

pub(super) fn report_protocol_failure(
    error: &Error,
    session_id: &str,
    updates: &UpdateSender,
) -> bool {
    if error.kind != ErrorKind::Protocol {
        return false;
    }
    let reason = format!(
        "Session protocol error. Automatic reconnect stopped to avoid repeatedly loading malformed or oversized conversation data. Start a new session, or reduce oversized tool output or repair this session history before reopening the panel. {error}"
    );
    eprintln!("jcode desktop: session {session_id}: {reason}");
    let _ = updates.send(Update::SessionLost {
        session_id: session_id.to_owned(),
        reason: reason.clone(),
    });
    let _ = updates.send(Update::CommandFailed {
        session_id: session_id.to_owned(),
        reason,
    });
    true
}
