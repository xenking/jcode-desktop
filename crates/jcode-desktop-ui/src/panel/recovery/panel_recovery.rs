//! Native recovery actions. Route changes never pass through the composer.
use super::chrome::{action_pill, copy_pill};
use super::*;
use gpui::AnyElement;

#[derive(Default)]
pub(super) enum CacheResume {
    #[default]
    Ready,
    Pending,
    Failed(String),
}

fn recovery_kind(message: &str) -> FailureKind {
    if jcode_base::provider::parse_failover_prompt_message(message).is_some() {
        return FailureKind::Failover;
    }
    if super::error_row::is_cache_pause_message(message) {
        return FailureKind::CachePause;
    }
    let message = message.to_ascii_lowercase();
    if jcode_sdk::turn_retry::model_access_check_failed_lowercase(&message)
        && jcode_sdk::classify_failure(&message, None) == jcode_sdk::FailureKind::Transient
    {
        return FailureKind::AccessCheck;
    }
    if [
        "token refresh failed",
        "refresh token was previously rejected",
        "jcode login",
        "refresh_token_invalidated",
        "re-authenticate",
        "invalid_grant",
        "invalid x-api-key",
        "incorrect api key",
        "api key not valid",
        "no refresh token",
        "credentials have been revoked",
        "run /login",
        "unauthorized",
        "authentication",
        "not authenticated",
        "invalid api key",
        "invalid_api_key",
        "api key missing",
        "missing api key",
        "invalid credentials",
        "missing credentials",
        "token expired",
        "expired token",
        "login required",
        "log in",
        "sign in",
        "403 forbidden",
        "http 403",
        "status: 403",
        "status 403",
        "not logged in",
        "http 401",
        "status: 401",
        "status 401",
        "returned 401",
    ]
    .iter()
    .any(|term| message.contains(term))
    {
        FailureKind::Auth
    } else if [
        "quota",
        "rate limit",
        "rate_limit",
        "rate-limit",
        "http 429",
        "status: 429",
        "status 429",
        "returned 429",
        "too many requests",
        "insufficient credits",
        "insufficient balance",
        "billing",
        "usage limit",
    ]
    .iter()
    .any(|term| message.contains(term))
    {
        FailureKind::Quota
    } else if message.contains("model")
        && [
            "not currently usable",
            "choose another model",
            "not found",
            "not_found",
            "not_supported",
            "deprecated",
            "retired",
            "unavailable",
            "not available",
            "not supported",
            "unsupported",
            "invalid",
            "access",
            "permission",
            "unknown",
            "does not exist",
        ]
        .iter()
        .any(|term| message.contains(term))
    {
        FailureKind::Model
    } else {
        FailureKind::Other
    }
}

// Provider errors can embed arbitrary CLI commands, nested causes and setup
// instructions. Present a native summary rather than attempting a brittle
// command-by-command rewrite. Copy details retains the complete original.
pub(super) fn native_error_message(message: &str) -> String {
    if let Some(offer) = jcode_base::provider::parse_failover_prompt_message(message) {
        return format!(
            "{} is unavailable. Switching to {} would resend about {} input tokens (~{} characters). Choose model to review and confirm a route. No model has been switched.",
            offer.from_label,
            offer.to_label,
            offer.estimated_input_tokens,
            offer.estimated_input_chars,
        );
    }
    match recovery_kind(message) {
        FailureKind::AccessCheck => "The provider couldn't verify model access. Your model hasn't changed. Try again shortly.",
        FailureKind::Auth => "Account authentication failed. Log in again or choose another model.",
        FailureKind::Model => "This model is unavailable for the current account. Choose another model.",
        FailureKind::Quota => "The provider's usage or rate limit was reached. Choose another model or log in to a different account.",
        FailureKind::Failover => unreachable!("parsed above"),
        FailureKind::CachePause => return message.replace(
            "Use /cache resume to allow a new attempt.",
            "Resuming clears the pause. Queued messages may run afterward.",
        ),
        FailureKind::Other => return crate::friendly_error::summarize(message),
    }.to_string()
}

impl Panel {
    /// The row is the failure that ended the latest turn: nothing but stats
    /// follows it and the session is idle, not retrying or sending.
    fn is_current_failure(&self, index: usize, message: &str) -> bool {
        let confirmed_failure = match self.items.get(index) {
            Some(Item::Error(row)) => row.is_turn_failure() && row.message == message,
            Some(Item::Stopped(notice)) => {
                notice.shows_error() && !notice.provisional && notice.detail == message
            }
            _ => false,
        };
        confirmed_failure
            && matches!(self.status.as_str(), "idle" | "connected")
            && !self.activity_active()
            && !self.is_pending_session()
            && self.preview_state.is_none()
            && self.pending_users.is_empty()
            && self.items[index + 1..]
                .iter()
                .all(|item| matches!(item, Item::ResponseStats(_)))
    }

    fn error_actions(&self, index: usize, row: &ErrorRow) -> Vec<ErrorAction> {
        row.actions(
            failure_kind(row),
            ErrorContext {
                current: self.is_current_failure(index, &row.message),
                queued_prompts: self.has_queued_prompts(),
            },
        )
    }

    fn resume_cache_pause(&mut self, index: usize, message: &str, cx: &mut Context<Self>) {
        if !matches!(self.cache_resume, CacheResume::Pending)
            && self.is_current_failure(index, message)
        {
            self.cache_resume = CacheResume::Pending;
            self.handle_runtime_command("/cache resume", cx);
        }
    }

    pub(super) fn apply_cache_resume_result(
        &mut self,
        data: &serde_json::Value,
        message: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        if data["cache_resume_failed"].as_bool() == Some(true) {
            if matches!(self.cache_resume, CacheResume::Pending) {
                self.cache_resume = CacheResume::Failed(message.to_owned());
            } else {
                self.items.push(Item::error(message.to_owned()));
            }
            cx.notify();
            return true;
        }
        if data["resumed"].is_boolean() {
            self.cache_resume = CacheResume::Ready;
        }
        false
    }

    /// Continue the failed turn. Recheck at click time: the runtime may have
    /// started retrying since the pill was painted. Never replay the original
    /// user payload.
    fn retry_failed_turn(&mut self, index: usize, row: &ErrorRow, cx: &mut Context<Self>) {
        if self.error_actions(index, row).contains(&ErrorAction::Retry) {
            self.submit_or_queue(
                "Continue the task from where you left off. Do not repeat tool calls or edits that already completed.".into(),
                Vec::new(),
                false,
                cx,
            );
        }
    }

    /// Hide an error row or stop notice. It stays in the transcript's data, so
    /// copying the conversation still includes it.
    fn dismiss_error(&mut self, index: usize, cx: &mut Context<Self>) {
        match self.items.get_mut(index) {
            Some(Item::Error(row)) => row.dismissed = true,
            Some(Item::Stopped(notice)) => notice.dismissed = true,
            _ => return,
        }
        self.transcript_measurements.invalidate();
        cx.notify();
    }

    /// The one error card. `row` is the item's own error, or the failure a
    /// stop notice carries.
    pub(super) fn render_error_card(
        &self,
        index: usize,
        row: &ErrorRow,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let actions = self.error_actions(index, row);
        let message = row.message.clone();
        // The native summary is a rewrite of the runtime's text. Keep the
        // original one click away, in full, instead of only on the clipboard.
        let key = expandable::Key::details(index);
        let expanded = self.expanded_regions.contains(&key);
        let raw_truncated = expandable::preview(&message, expandable::NOTICE).is_some();
        let summary = match row.source {
            ErrorSource::Runtime(_) => native_error_message(&message),
            ErrorSource::Local | ErrorSource::RecoveryPaused { .. } => message.clone(),
        };
        let current_cache_pause = actions.contains(&ErrorAction::ResumeSession);
        let mut pills = div().flex().flex_wrap().items_center().gap_1p5();
        for action in actions {
            pills = pills.child(match action {
                ErrorAction::Retry => {
                    let row = row.clone();
                    action_pill("recovery-retry", index, "Retry")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.retry_failed_turn(index, &row, cx);
                            cx.stop_propagation();
                        }))
                        .into_any_element()
                }
                ErrorAction::ResumeSession => {
                    if matches!(self.cache_resume, CacheResume::Pending) {
                        div().child("Resuming session…").into_any_element()
                    } else {
                        let message = message.clone();
                        action_pill("recovery-cache-resume", index, "Resume session")
                            .relative()
                            .children(crate::fixture_control_targets::marker(
                                || "recovery-cache-resume".into(),
                                || Some(self.session_id.clone()),
                            ))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.resume_cache_pause(index, &message, cx);
                                cx.stop_propagation();
                            }))
                            .into_any_element()
                    }
                }
                ErrorAction::ChooseModel => {
                    action_pill("recovery-choose-model", index, "Choose model")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.open_recovery_models(cx);
                            cx.stop_propagation();
                        }))
                        .into_any_element()
                }
                ErrorAction::LogIn => action_pill("recovery-login", index, "Log in")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.open_login_picker(cx);
                        cx.stop_propagation();
                    }))
                    .into_any_element(),
                ErrorAction::Copy => quiet_pill(copy_pill("recovery-copy", index, message.clone())),
                ErrorAction::Dismiss => {
                    quiet_pill(action_pill("recovery-dismiss", index, "Dismiss").on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.dismiss_error(index, cx);
                            cx.stop_propagation();
                        }),
                    ))
                }
            });
        }
        if raw_truncated {
            let key = key.clone();
            pills = pills.child(expandable::Disclosure::toggle(
                format!("{index}-error-expand").into(),
                expanded,
                "Show details",
                "Hide details",
                cx.listener(move |this, _event, _window, cx| {
                    cx.stop_propagation();
                    this.toggle_line(&key, cx);
                }),
            ));
        }
        div()
            .debug_selector(|| "recovery-error".into())
            .flex()
            .flex_col()
            .gap_2()
            .px_3()
            .py_2()
            .rounded_xl()
            .bg(Theme::global().ERROR_BG)
            .text_size(px(12.))
            .text_color(Theme::global().ERROR)
            .child(text_selection::plain(
                self.transcript_selection.clone(),
                format!("{index}-error"),
                summary,
                window,
                cx,
            ))
            .when(current_cache_pause, |el| match &self.cache_resume {
                CacheResume::Failed(error) => el.child(
                    div()
                        .debug_selector(|| "recovery-cache-resume-error".into())
                        .child(error.clone()),
                ),
                _ => el,
            })
            .when(expanded, |el| {
                el.child(expandable::Disclosure::scrolled(
                    format!("{index}-error-raw-scroll").into(),
                    expandable::MAX_HEIGHT,
                    text_selection::plain(
                        self.transcript_selection.clone(),
                        format!("{index}-error-raw"),
                        message.clone(),
                        window,
                        cx,
                    ),
                ))
            })
            .child(pills)
            .into_any_element()
    }
}

/// Secondary error actions read quieter than the recovery that fixes it.
fn quiet_pill(pill: gpui::Stateful<gpui::Div>) -> AnyElement {
    pill.bg(Theme::global().TOOL_BG)
        .text_color(Theme::global().TEXT_DIM)
        .into_any_element()
}

/// What a turn failure is about. A local error's text is the Desktop's own,
/// so it is never read as a provider failure; paused recovery is about its
/// last failure, not its own advice.
fn failure_kind(row: &ErrorRow) -> FailureKind {
    match &row.source {
        ErrorSource::Runtime(_) => recovery_kind(&row.message),
        ErrorSource::RecoveryPaused { last_failure } => recovery_kind(last_failure),
        ErrorSource::Local => FailureKind::Other,
    }
}

/// The `errors` screenshot transcript contrasts a neutral blocker with recovery cards.
pub(super) fn screenshot_fixture() -> Vec<Item> {
    let refused = "The projected request to claude-opus-5-5 still needs ~154K tokens (target <150K); refusing to send it";
    let search_error = "Error: invalid type: null, expected a string";
    vec![
        Item::User("Answer the open question from the review.".into()),
        Item::error("This question is no longer pending. Your answer was not accepted.".into()),
        Item::User("Which changes still need review?".into()),
        Item::Stopped(turn::StopNotice::from_event(
            &jcode_sdk::TurnStopReason::Failure,
            refused,
            None,
        )),
        Item::User("Continue with the migration.".into()),
        Item::AutoPokeNotice(
            "Auto-poke skipped: Review the migration: needs your authorization: Grant access to the staging workspace".into(),
        ),
        Item::Error(ErrorRow::runtime(
            jcode_sdk::api::ErrorCode::Internal,
            "401 Unauthorized: token refresh failed",
        )),
        Item::Error(ErrorRow::recovery_paused(
            3,
            "stream error: connection reset by peer".into(),
        )),
        Item::Tool {
            call_id: "failed-search".into(),
            name: "session_search".into(),
            input: r#"{"query":"desktop polish"}"#.into(),
            output: search_error.into(),
            done: true,
            error: Some(search_error.into()),
            ask: None,
        },
    ]
}

#[cfg(test)]
#[path = "panel_recovery_tests.rs"]
mod tests;
