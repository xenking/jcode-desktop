use super::*;

use super::context_usage_breakdown as breakdown_view;
use crate::context_bar::ContextBar;
use crate::fixture_control_targets::marker;
use crate::harness::ContextBreakdownTarget;
use breakdown_view::{Branch, Node, Segment, TRACK_RADIUS, percent_of};
use jcode_sdk::api::{
    ContextActionForecast, ContextActionMeasurement, ContextActionSavings, ContextActionStatus,
    ContextBreakdown, ContextMeter, ContextMeterState, ContextOccupancySource, ShakeToolsAction,
    ShakeToolsResult, ShakeToolsStats,
};

#[derive(Default)]
pub(super) struct State {
    open: bool,
    read: Option<Task<()>>,
    refresh_queued: bool,
    primed: bool,
    meter: Option<ContextMeter>,
    occupancy: Option<(u64, ContextOccupancySource)>,
    breakdown: Option<ContextBreakdown>,
    expanded: Vec<Branch>,
    /// The owner collapsed the per-category list; kept across reopenings.
    breakdown_hidden: bool,
    /// When the post-compaction size was adopted, so a snapshot that predates
    /// it cannot replace it.
    estimate_at_ms: Option<i64>,
    action: ActionState,
    shake_supported: Option<bool>,
    shake_task: Option<Task<()>>,
    pub(super) compacting: bool,
    compact_measurement_supported: bool,
    /// Limit under the pointer while the threshold handle is dragged.
    drag: Option<u64>,
    /// Where the bar was last painted, so a drag can map the pointer to tokens.
    bar_bounds: std::rc::Rc<std::cell::Cell<Option<gpui::Bounds<gpui::Pixels>>>>,
    threshold_task: Option<Task<()>>,
}

pub(super) struct ContextDisplay {
    meter: ContextMeter,
}

impl ContextDisplay {
    fn threshold(&self) -> Option<u64> {
        self.meter.compaction_threshold_tokens.filter(|&n| n > 0)
    }

    pub(super) fn percent(&self) -> Option<f32> {
        self.meter
            .occupied_tokens
            .zip(self.scale())
            .map(|(used, threshold)| (used as f64 / threshold as f64 * 100.) as f32)
    }

    fn value(&self, show_estimate_marker: bool) -> String {
        self.value_over(show_estimate_marker, self.scale())
    }

    /// The model's usable window, falling back to the compaction threshold
    /// when the runtime reports no window.
    fn window(&self) -> Option<u64> {
        self.meter
            .effective_budget_tokens
            .filter(|&n| n > 0)
            .or(self.meter.model_window_tokens.filter(|&n| n > 0))
            .or(self.threshold())
            .map(|window| window.max(self.threshold().unwrap_or(0)))
    }

    fn value_over(&self, show_estimate_marker: bool, denominator: Option<u64>) -> String {
        let occupied = self.meter.occupied_tokens.map(|used| {
            let prefix = match self.meter.source {
                ContextOccupancySource::LocalEstimate
                | ContextOccupancySource::CompactionEstimate
                    if show_estimate_marker =>
                {
                    "~"
                }
                _ => "",
            };
            format!("{prefix}{}", format_context_tokens(used))
        });
        match (occupied, denominator) {
            (Some(used), Some(threshold)) => {
                format!("{used} / {}", format_context_tokens(threshold))
            }
            (None, Some(threshold)) => format!("? / {}", format_context_tokens(threshold)),
            (Some(used), None) => used,
            (None, None) => "Unknown".into(),
        }
    }

    pub(super) fn pill_label(&self) -> String {
        if let Some(percent) = self.percent() {
            return format!("{percent:.0}%");
        }
        if self.meter.occupied_tokens.is_some() {
            return format!("{} tok", self.value(true));
        }
        "No data".into()
    }

    pub(super) fn description(&self) -> String {
        self.describe_value(self.value(true))
    }

    fn describe_value(&self, value: String) -> String {
        if self.threshold().is_some() {
            format!("{value} to compact")
        } else if self.meter.effective_budget_tokens.is_some_and(|n| n > 0) {
            format!("{value} effective budget")
        } else if self.meter.model_window_tokens.is_some_and(|n| n > 0) {
            format!("{value} model window")
        } else if self.meter.occupied_tokens.is_some() {
            format!("{value} tokens")
        } else {
            "Occupancy unknown".into()
        }
    }

    #[cfg(test)]
    pub(super) fn occupied_tokens(&self) -> Option<u64> {
        self.meter.occupied_tokens
    }

    fn scale(&self) -> Option<u64> {
        self.threshold().or_else(|| {
            self.meter
                .effective_budget_tokens
                .filter(|&n| n > 0)
                .or(self.meter.model_window_tokens.filter(|&n| n > 0))
        })
    }
}

impl State {
    pub(super) fn new(historical_tokens: Option<u64>) -> Self {
        Self {
            occupancy: historical_tokens
                .map(|tokens| (tokens, ContextOccupancySource::HistoricalReport)),
            ..Self::default()
        }
    }

    pub(super) fn is_open(&self) -> bool {
        self.open
    }

    pub(super) fn has_compaction_estimate(&self) -> bool {
        matches!(
            self.occupancy,
            Some((_, ContextOccupancySource::CompactionEstimate))
        )
    }
}

/// Height of the bar's track.
const TRACK_HEIGHT: f32 = 6.;
/// How far the threshold handle sticks out above and below the track.
const HANDLE_OVERHANG: f32 = 4.;
/// Drawn width of the threshold handle.
const HANDLE_WIDTH: f32 = 4.;
/// Width of the area that grabs the handle.
const HANDLE_GRAB: f32 = 12.;
const GHOST_WIDTH: f32 = 52.;
const GHOST_HEIGHT: f32 = 18.;

const CHEVRON_UP_DOWN_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M7 9.5l5-5 5 5M7 14.5l5 5 5-5" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/></svg>"#;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Action {
    Compact,
    Shake,
}

#[derive(Default)]
enum ActionState {
    #[default]
    Idle,
    WaitingForBreakdown(Action),
    PreviewingShake,
    QueuedCompact,
    Running(Action),
    ConfirmShake(ShakePreview),
    Finished {
        label: String,
        error: bool,
    },
}

impl ActionState {
    fn running_action(&self) -> Option<Action> {
        match self {
            Self::QueuedCompact => Some(Action::Compact),
            Self::PreviewingShake => Some(Action::Shake),
            Self::Running(action) => Some(*action),
            _ => None,
        }
    }
}

struct ShakePreview {
    session_id: String,
    confirmation: String,
    cache_at_risk: bool,
    stats: ShakeToolsStats,
}

impl Action {
    fn selector(self) -> &'static str {
        match self {
            Self::Compact => "context-usage-compact",
            Self::Shake => "context-usage-shake",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Compact => "Compact Now",
            Self::Shake => "Shake Tools",
        }
    }

    fn busy_label(self) -> &'static str {
        match self {
            Self::Compact => "Compacting…",
            Self::Shake => "Shaking tools…",
        }
    }
}

/// Provider-billed content the transcript cannot explain, if it is material.
///
/// Across 752 recorded sessions the p90 signed residual is 3.8% (Anthropic)
/// and -2.6% (OpenAI); 8% is twice that noise band. Below it the difference is
/// estimator rounding, not content the owner can act on.
fn material_residual(occupied: u64, estimated: u64) -> Option<u64> {
    let residual = occupied.saturating_sub(estimated);
    (residual > (occupied * 2 / 25).max(4_000)).then_some(residual)
}

/// How far the local estimates run past the provider-reported occupancy, if
/// it is more than estimator noise. The estimator never overshoots by design,
/// so a gap above the noise band is shown rather than rescaled in silence.
fn material_overshoot(occupied: u64, estimated: u64) -> Option<u64> {
    let over = estimated.saturating_sub(occupied);
    (over > (occupied * 2 / 25).max(4_000)).then_some(over)
}

/// Which figure is observed and which is local arithmetic.
fn estimate_basis(source: ContextOccupancySource) -> &'static str {
    match source {
        ContextOccupancySource::ProviderReported => {
            "Total is reported by the provider. Rows are local estimates."
        }
        ContextOccupancySource::HistoricalReport => {
            "Total is from the provider's last report. Rows are local estimates."
        }
        ContextOccupancySource::CompactionEstimate => {
            "Total is estimated after compaction. Rows are local estimates."
        }
        ContextOccupancySource::LocalEstimate => "Total and rows are local estimates.",
        ContextOccupancySource::Unknown => "Rows are local estimates.",
    }
}

fn action_forecast_label(action: Action, forecast: ContextActionForecast) -> Option<String> {
    if action == Action::Compact
        && let Some(ContextActionMeasurement {
            before_tokens,
            after_tokens,
        }) = forecast.compact_measurement
    {
        return Some(match before_tokens.cmp(&after_tokens) {
            std::cmp::Ordering::Greater => format!(
                "~{} saved",
                percent_of(before_tokens - after_tokens, before_tokens)
            ),
            std::cmp::Ordering::Equal => "No change".into(),
            std::cmp::Ordering::Less if before_tokens == 0 => "Context grows".into(),
            std::cmp::Ordering::Less => format!(
                "~{} larger",
                percent_of(after_tokens - before_tokens, before_tokens)
            ),
        });
    }
    let (status, savings) = match action {
        Action::Compact => (forecast.compact_status, forecast.compact),
        Action::Shake => (forecast.shake_status, forecast.shake),
    };
    let status = status.or(match savings {
        Some(ContextActionSavings::NoChange) => Some(ContextActionStatus::NoEligible),
        Some(ContextActionSavings::UpperBound { .. }) => Some(ContextActionStatus::SavingsUnknown),
        _ => None,
    });
    if let Some(status) = status {
        return Some(
            match (action, status) {
                (Action::Shake, ContextActionStatus::NoEligible) => "No eligible outputs",
                (_, ContextActionStatus::NoEligible) => "Nothing eligible",
                (_, ContextActionStatus::Unsupported) => "Unsupported",
                (_, ContextActionStatus::Busy) => "Runtime busy",
                (_, ContextActionStatus::SavingsUnknown) => "Savings unknown",
                (_, ContextActionStatus::Unknown) => "Not inspected",
            }
            .into(),
        );
    }
    match savings? {
        ContextActionSavings::Estimate { tokens } => {
            let total = forecast
                .current_tokens
                .filter(|&total| tokens > 0 && tokens <= total)?;
            let percent = percent_of(tokens, total);
            Some(if percent.starts_with('<') {
                percent
            } else {
                format!("~{percent}")
            })
        }
        _ => None,
    }
}

fn action_result(label: &str, measurement: Option<ContextActionMeasurement>) -> String {
    let Some(ContextActionMeasurement {
        before_tokens,
        after_tokens,
    }) = measurement
    else {
        return format!("{label} Before/after unavailable.");
    };
    let change = match before_tokens.cmp(&after_tokens) {
        std::cmp::Ordering::Greater => format!(
            " · {} saved",
            percent_of(before_tokens - after_tokens, before_tokens)
        ),
        std::cmp::Ordering::Equal => " · no change".into(),
        std::cmp::Ordering::Less => " · context grew".into(),
    };
    format!(
        "{label} Local estimate: {} → {} tokens{change}.",
        format_tokens(before_tokens),
        format_tokens(after_tokens),
    )
}

#[cfg(test)]
mod action_forecast_tests {
    use super::*;

    #[test]
    fn action_labels_distinguish_no_change_unknown_busy_unsupported_and_rounding() {
        let legacy: ContextActionForecast = serde_json::from_str(
            r#"{"current_tokens":400000,"compact":{"kind":"upper_bound","tokens":70000},"shake":{"kind":"no_change"}}"#,
        )
        .unwrap();
        assert_eq!(
            action_forecast_label(Action::Compact, legacy).as_deref(),
            Some("Savings unknown")
        );
        assert_eq!(
            action_forecast_label(Action::Shake, legacy).as_deref(),
            Some("No eligible outputs")
        );
        for (status, label) in [
            (ContextActionStatus::NoEligible, "Nothing eligible"),
            (ContextActionStatus::Unsupported, "Unsupported"),
            (ContextActionStatus::Busy, "Runtime busy"),
            (ContextActionStatus::SavingsUnknown, "Savings unknown"),
            (ContextActionStatus::Unknown, "Not inspected"),
        ] {
            assert_eq!(
                action_forecast_label(Action::Compact, ContextActionForecast::unavailable(status))
                    .as_deref(),
                Some(label)
            );
        }
        let tiny = ContextActionForecast {
            shake: Some(ContextActionSavings::Estimate { tokens: 1 }),
            ..legacy
        };
        assert_eq!(
            action_forecast_label(Action::Shake, tiny).as_deref(),
            Some("<0.1%")
        );
    }

    #[test]
    fn compact_preview_percentage_uses_its_own_before_tokens_and_handles_growth() {
        for (after_tokens, label) in [
            (100_000, "~50.0% saved"),
            (200_000, "No change"),
            (220_000, "~10.0% larger"),
        ] {
            let forecast = ContextActionForecast {
                current_tokens: Some(400_000),
                compact_status: None,
                compact_measurement: Some(ContextActionMeasurement {
                    before_tokens: 200_000,
                    after_tokens,
                }),
                ..ContextActionForecast::unavailable(ContextActionStatus::Unknown)
            };
            assert_eq!(
                action_forecast_label(Action::Compact, forecast).as_deref(),
                Some(label)
            );
        }
    }
}

impl Panel {
    pub(super) fn manual_compaction_started(&mut self) {
        if matches!(self.context_usage.action, ActionState::QueuedCompact) {
            self.context_usage.action = ActionState::Running(Action::Compact);
        }
    }

    pub(super) fn finish_manual_context_compaction(
        &mut self,
        triggered_manually: bool,
        before: Option<u64>,
        after: Option<u64>,
        cx: &mut Context<Self>,
    ) {
        let measurement = before
            .zip(after)
            .filter(|_| triggered_manually && self.context_usage.compact_measurement_supported)
            .map(|(before_tokens, after_tokens)| ContextActionMeasurement {
                before_tokens,
                after_tokens,
            });
        self.settle_context_action(
            Action::Compact,
            action_result("Context compacted in this session.", measurement),
            false,
            cx,
        );
    }

    pub(super) fn settle_context_action(
        &mut self,
        action: Action,
        label: String,
        error: bool,
        cx: &mut Context<Self>,
    ) {
        if self.context_usage.action.running_action() == Some(action) {
            self.context_usage.action = ActionState::Finished { label, error };
            cx.notify();
        }
        if !error || action == Action::Compact {
            self.refresh_context_usage(cx);
        }
    }

    pub(super) fn lose_context_action(&mut self) {
        self.context_usage.read = None;
        self.context_usage.refresh_queued = false;
        self.context_usage.compacting = false;
        self.context_usage.compact_measurement_supported = false;
        self.context_usage.shake_supported = None;
        self.context_usage.shake_task = None;
        if matches!(
            self.context_usage.action,
            ActionState::WaitingForBreakdown(_)
        ) {
            self.context_usage.action = ActionState::Idle;
        } else if matches!(
            self.context_usage.action,
            ActionState::QueuedCompact
                | ActionState::PreviewingShake
                | ActionState::Running(_)
                | ActionState::ConfirmShake(_)
        ) {
            self.context_usage.action = ActionState::Finished {
                label: "Connection lost. Action outcome unknown.".into(),
                error: true,
            };
        }
    }

    fn context_action_enabled(&self, action: Action) -> bool {
        self.context_can_mutate()
            && !self.context_runtime_busy(action)
            && !matches!(
                self.context_usage.action,
                ActionState::WaitingForBreakdown(_)
                    | ActionState::PreviewingShake
                    | ActionState::QueuedCompact
                    | ActionState::Running(_)
                    | ActionState::ConfirmShake(_)
            )
            && (action == Action::Compact || self.context_usage.shake_supported != Some(false))
    }

    fn context_runtime_busy(&self, action: Action) -> bool {
        self.context_usage
            .breakdown
            .as_ref()
            .and_then(|snapshot| snapshot.action_forecast)
            .is_some_and(|forecast| {
                let status = match action {
                    Action::Compact => forecast.compact_status,
                    Action::Shake => forecast.shake_status,
                };
                status == Some(ContextActionStatus::Busy)
            })
    }

    fn context_can_mutate(&self) -> bool {
        !self.context_usage.compacting
            && !self.activity_active()
            && !self.is_pending_session()
            && !self.session_deferred()
            && !self.is_side_document()
            && self.preview_state.is_none()
            && !self.status.starts_with("lost:")
            && !self.waiting_for_gateway_slot()
    }

    fn start_context_action(&mut self, action: Action, cx: &mut Context<Self>) {
        match action {
            Action::Compact => {
                self.context_usage.compact_measurement_supported = self
                    .context_usage
                    .breakdown
                    .as_ref()
                    .and_then(|snapshot| snapshot.action_forecast)
                    .is_some_and(|forecast| {
                        forecast.current_tokens.is_some() || forecast.compact_measurement.is_some()
                    });
                self.discard_context_preview();
                self.context_usage.action = ActionState::QueuedCompact;
                self.run_session_operation(SessionOperation::Compact, action.label());
                cx.notify();
            }
            Action::Shake => self.run_shake_tools(ShakeToolsAction::Preview, cx),
        }
    }

    fn run_shake_tools(&mut self, action: ShakeToolsAction, cx: &mut Context<Self>) {
        let session_id = self.session_id.clone();
        let bridge = self.bridge.clone();
        let is_preview = matches!(action, ShakeToolsAction::Preview);
        self.context_usage.action = if is_preview {
            ActionState::PreviewingShake
        } else {
            self.discard_context_preview();
            ActionState::Running(Action::Shake)
        };
        self.context_usage.shake_task = Some(cx.spawn(async move |panel, cx| {
            let result = bridge.shake_tools(session_id.clone(), action).await;
            let _ = panel.update(cx, |panel, cx| {
                if panel.session_id != session_id
                    || panel.context_usage.action.running_action() != Some(Action::Shake)
                    || is_preview
                        != matches!(panel.context_usage.action, ActionState::PreviewingShake)
                {
                    return;
                }
                panel.context_usage.shake_task = None;
                match result {
                    Ok(ShakeToolsResult::Preview {
                        confirmation,
                        cache_at_risk,
                        stats,
                    }) if is_preview => {
                        panel.context_usage.action = if panel.context_usage.open {
                            ActionState::ConfirmShake(ShakePreview {
                                session_id,
                                confirmation,
                                cache_at_risk,
                                stats,
                            })
                        } else {
                            ActionState::Idle
                        };
                    }
                    Ok(ShakeToolsResult::Applied { stats, measurement }) if !is_preview => panel
                        .settle_context_action(
                            Action::Shake,
                            action_result(
                                &format!(
                                    "{} {} shortened.",
                                    stats.outputs_elided,
                                    if stats.outputs_elided == 1 {
                                        "output"
                                    } else {
                                        "outputs"
                                    },
                                ),
                                measurement,
                            ),
                            false,
                            cx,
                        ),
                    Ok(ShakeToolsResult::NoChange) => {
                        panel.context_usage.action = ActionState::Finished {
                            label: "No eligible tool outputs to shake. Context unchanged.".into(),
                            error: false,
                        };
                    }
                    Err(error) => panel.settle_context_action(Action::Shake, error, true, cx),
                    _ => panel.settle_context_action(
                        Action::Shake,
                        "Unexpected Shake response.".into(),
                        true,
                        cx,
                    ),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn toggle_context_usage(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.context_usage.is_open() {
            self.close_context_usage(cx);
        } else {
            self.discard_context_preview();
            self.context_usage.open = true;
            self.context_usage.shake_supported = None;
            window.focus(&self.focus_handle, cx);
            self.refresh_context_usage(cx);
            cx.notify();
        }
    }

    pub(super) fn close_context_usage(&mut self, cx: &mut Context<Self>) {
        if !self.context_usage.open {
            return;
        }
        self.context_usage.open = false;
        self.context_usage.expanded.clear();
        self.context_usage.drag = None;
        self.discard_context_preview();
        if matches!(
            self.context_usage.action,
            ActionState::WaitingForBreakdown(_)
                | ActionState::PreviewingShake
                | ActionState::ConfirmShake(_)
        ) {
            self.context_usage.shake_task = None;
            self.context_usage.action = ActionState::Idle;
        }
        cx.notify();
    }

    /// Whether the compaction limit can be changed on this session now.
    fn context_threshold_editable(&self) -> bool {
        !self.is_pending_session()
            && !self.session_deferred()
            && !self.is_side_document()
            && !self.status.starts_with("lost:")
            && self.context_usage.threshold_task.is_none()
    }

    pub(super) fn begin_threshold_drag(&mut self, cx: &mut Context<Self>) {
        if self.context_threshold_editable()
            && let Some(current) = self.context_display().threshold()
        {
            self.context_usage.drag = Some(current);
            cx.notify();
        }
    }

    /// Ends a drag and, when the limit moved, sets it on the session.
    pub(super) fn finish_threshold_drag(&mut self, cx: &mut Context<Self>) {
        let Some(limit) = self.context_usage.drag.take() else {
            return;
        };
        let previous = self.context_display().threshold();
        cx.notify();
        if previous == Some(limit) || crate::fixture_control_targets::context_usage_fixture() {
            return;
        }
        self.set_context_threshold(limit, previous, cx);
    }

    fn set_context_threshold(&mut self, limit: u64, previous: Option<u64>, cx: &mut Context<Self>) {
        self.write_context_threshold(Some(limit));
        let session_id = self.session_id.clone();
        let bridge = self.bridge.clone();
        self.context_usage.threshold_task = Some(cx.spawn(async move |panel, cx| {
            let result = bridge
                .set_compaction_threshold(session_id.clone(), Some(limit))
                .await;
            let _ = panel.update(cx, |panel, cx| {
                panel.context_usage.threshold_task = None;
                if panel.session_id != session_id {
                    return;
                }
                match result {
                    Ok(effective) => panel.write_context_threshold(effective.or(Some(limit))),
                    Err(error) => {
                        panel.write_context_threshold(previous);
                        panel.context_usage.action = ActionState::Finished {
                            label: format!("Could not set the compaction limit: {error}"),
                            error: true,
                        };
                    }
                }
                panel.refresh_context_usage(cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Shows `limit` everywhere the meter is read until the next daemon read.
    fn write_context_threshold(&mut self, limit: Option<u64>) {
        if let Some(meter) = &mut self.context_usage.meter {
            meter.compaction_threshold_tokens = limit;
        }
        if let Some(meter) = self
            .context_usage
            .breakdown
            .as_mut()
            .and_then(|snapshot| snapshot.meter.as_mut())
        {
            meter.compaction_threshold_tokens = limit;
        }
    }

    fn discard_context_preview(&mut self) {
        self.context_usage.read = None;
        self.context_usage.refresh_queued = false;
        self.context_usage.breakdown = None;
    }

    pub(crate) fn refresh_context_usage(&mut self, cx: &mut Context<Self>) {
        if crate::fixture_control_targets::context_usage_fixture() {
            let snapshot = if crate::fixture_control_targets::context_usage_mcp_fixture() {
                breakdown_view::mcp_on_demand_fixture()
            } else {
                breakdown_view::fixture()
            };
            self.context_usage.meter = snapshot.meter.clone();
            self.context_usage.breakdown = Some(snapshot);
            cx.notify();
            return;
        }
        if self.status.starts_with("lost:")
            || self.waiting_for_gateway_slot()
            || self.is_side_document()
            || (self.is_pending_session() && !self.session_deferred())
            || (self.session_deferred() && !self.context_usage.is_open())
            || (!self.context_usage.is_open() && !self.context_usage.primed)
        {
            return;
        }
        if self.context_usage.read.is_some() {
            self.context_usage.refresh_queued = true;
            return;
        }
        let summary_only = !self.context_usage.is_open();
        let target = if self.session_deferred() {
            ContextBreakdownTarget::Draft {
                model: self.model.clone(),
                cwd: self.working_dir.clone(),
            }
        } else if !summary_only {
            ContextBreakdownTarget::Session(self.session_id.clone())
        } else {
            ContextBreakdownTarget::SessionMeter(self.session_id.clone())
        };
        let bridge = self.bridge.clone();
        let session_id = self.session_id.clone();
        let model = self.model.clone();
        let started_active = self.activity_active();
        let occupancy_at_start = self.context_usage.occupancy;
        self.context_usage.read = Some(cx.spawn(async move |panel, cx| {
            let inspection = bridge.read_context_breakdown(target).await;
            let _ = panel.update(cx, |panel, cx| {
                panel.context_usage.read = None;
                if panel.session_id != session_id || panel.model != model {
                    if matches!(
                        panel.context_usage.action,
                        ActionState::WaitingForBreakdown(_)
                    ) {
                        panel.context_usage.action = ActionState::Idle;
                    }
                    panel.context_usage.breakdown = None;
                    panel.context_usage.refresh_queued = false;
                    panel.refresh_context_usage(cx);
                    cx.notify();
                    return;
                }
                if let Some(breakdown) = inspection.breakdown {
                    if let Some(meter) = &breakdown.meter
                        && (meter.state != ContextMeterState::Unavailable
                            || panel.context_usage.meter.is_none())
                    {
                        // A disk fallback or a read that overlaps a turn can
                        // still provide policy, but must not replace live usage.
                        // A snapshot is not a provider report. Until a report
                        // newer than the compaction arrives, the daemon's saved
                        // occupancy can still describe the prompt the
                        // compaction replaced, so it may not undo the measured
                        // post-compaction size.
                        let stale_for_compaction_estimate = matches!(
                            panel.context_usage.occupancy,
                            Some((_, ContextOccupancySource::CompactionEstimate))
                        ) && match meter.source {
                            ContextOccupancySource::ProviderReported => meter
                                .measured_at_ms
                                .zip(panel.context_usage.estimate_at_ms)
                                .is_some_and(|(measured, estimated)| measured <= estimated),
                            // Historical, local and unknown snapshots all
                            // describe content the compaction replaced.
                            _ => true,
                        };
                        if meter.state == ContextMeterState::Live
                            && meter.occupied_tokens.is_some()
                            && !stale_for_compaction_estimate
                            && !started_active
                            && !panel.activity_active()
                            && panel.context_usage.occupancy == occupancy_at_start
                        {
                            panel.context_usage.occupancy = None;
                        }
                        panel.context_usage.meter = Some(meter.clone());
                    }
                    if panel.context_usage.is_open() && !summary_only {
                        panel.context_usage.breakdown = Some(breakdown);
                    }
                }
                panel.context_usage.shake_supported = Some(inspection.shake_supported);
                if let ActionState::WaitingForBreakdown(action) = panel.context_usage.action {
                    panel.context_usage.action = ActionState::Idle;
                    if panel.context_usage.open
                        && panel.context_can_mutate()
                        && !panel.context_runtime_busy(action)
                    {
                        if action == Action::Shake && !inspection.shake_supported {
                            panel.context_usage.action = ActionState::Finished {
                                label: "This runtime does not support manual Shake tools.".into(),
                                error: true,
                            };
                        } else {
                            panel.start_context_action(action, cx);
                        }
                    }
                }
                if std::mem::take(&mut panel.context_usage.refresh_queued) {
                    panel.refresh_context_usage(cx);
                }
                cx.notify();
            });
        }));
    }

    pub(crate) fn prime_context_meter(&mut self, cx: &mut Context<Self>) {
        self.context_usage.primed = true;
        self.refresh_context_usage(cx);
    }

    pub(super) fn invalidate_context_meter(&mut self) {
        self.context_usage.meter = None;
        self.context_usage.breakdown = None;
        self.context_usage.read = None;
        self.context_usage.refresh_queued = false;
        self.context_usage.occupancy = None;
        self.context_usage.estimate_at_ms = None;
    }

    pub(super) fn note_context_usage(&mut self, tokens: u64, output: u64) {
        // Compaction also emits a synthetic input-only usage report for older clients.
        if tokens > 0
            && (output != 0
                || self.context_usage.occupancy
                    != Some((tokens, ContextOccupancySource::CompactionEstimate)))
        {
            self.note_context_occupancy(tokens, ContextOccupancySource::ProviderReported);
        }
    }

    pub(super) fn note_context_occupancy(&mut self, tokens: u64, source: ContextOccupancySource) {
        self.context_usage.occupancy = Some((tokens, source));
    }

    pub(super) fn set_compacted_context_estimate(&mut self, post_tokens: u64) {
        self.context_usage.breakdown = None;
        self.context_usage.read = None;
        self.context_usage.refresh_queued = false;
        self.context_usage.estimate_at_ms = Some(super::cache_timer::now_ms());
        self.note_context_occupancy(post_tokens, ContextOccupancySource::CompactionEstimate);
    }

    pub(super) fn context_display(&self) -> ContextDisplay {
        let mut meter = self.context_usage.meter.clone().unwrap_or_else(|| {
            let occupied = self
                .context_usage
                .breakdown
                .as_ref()
                .and_then(|snapshot| snapshot.total_tokens);
            ContextMeter {
                occupied_tokens: occupied,
                source: if occupied.is_some() {
                    ContextOccupancySource::HistoricalReport
                } else {
                    ContextOccupancySource::Unknown
                },
                model_window_tokens: self.model.as_deref().and_then(context_window_for_model),
                ..ContextMeter::default()
            }
        });
        if let Some((tokens, source)) = self.context_usage.occupancy {
            meter.occupied_tokens = Some(tokens);
            meter.source = source;
            meter.measured_at_ms = None;
            meter.route = None;
        }
        ContextDisplay { meter }
    }

    pub(super) fn render_context_usage(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if !self.context_usage.is_open() {
            return None;
        }
        let theme = Theme::global();
        let display = self.context_display();
        let drag = self.context_usage.drag;
        let threshold = drag.or(display.threshold());
        let window = display.window();
        let value = display.value_over(false, window);
        let selector = format!("context-usage-value-{value}");
        let categories = breakdown_view::categories(self.context_usage.breakdown.as_ref());
        let used = display.meter.occupied_tokens;
        let percent = used
            .zip(threshold.or(display.scale()))
            .map(|(used, scale)| (used as f64 / scale as f64 * 100.) as f32);
        let geometry = window.and_then(ContextBar::new);
        let occupied = used.zip(geometry).map(|(used, bar)| bar.occupied(used));
        // Remaining is measured to the point the runtime compacts, which is
        // what the owner can act on before the window fills.
        let remaining = used
            .zip(threshold.or(display.scale()))
            .map(|(used, scale)| scale.saturating_sub(used));
        let free_color = gpui::rgba(0x8c8c8c55);
        let position = |tokens: u64| geometry.and_then(|bar| bar.marker(tokens));
        let threshold_fraction = threshold.and_then(position);
        let cutoff = display
            .meter
            .long_context_pricing_above_input_tokens
            .filter(|&n| n > 0);
        let billing_fraction = cutoff.and_then(position);
        let sum = categories
            .iter()
            .map(Node::bar_weight)
            .fold(0u64, u64::saturating_add);
        // Only a material provider-vs-estimate difference is surfaced. Above
        // the threshold it is provider-billed request content the transcript
        // does not carry (for example server-side web search), so name it
        // instead of hiding it.
        let unmatched = used.and_then(|used| material_residual(used, sum));
        // Keep any unmatched occupancy neutral. If estimates overshoot, scale them to fit.
        let category_extent = used.map_or(sum, |used| sum.max(used));
        let residual_color = gpui::rgb(0x9e8b76);
        let mut segments = Vec::new();
        for node in &categories {
            let fraction = node.bar_weight() as f64 / category_extent.max(1) as f64;
            node.push_segments(fraction, &self.context_usage.expanded, &mut segments);
        }
        let residual_fraction =
            category_extent.saturating_sub(sum) as f32 / category_extent.max(1) as f32;
        if residual_fraction > 0.0 || segments.is_empty() {
            segments.push(Segment {
                label: "Provider-side content",
                fraction: if segments.is_empty() {
                    1.0
                } else {
                    residual_fraction
                },
                color: residual_color,
            });
        }
        let show_breakdown = !categories.is_empty() && !self.context_usage.breakdown_hidden;
        let mut rows = Vec::new();
        if show_breakdown {
            let opened = &self.context_usage.expanded;
            let mut decorate = |row: gpui::Div, branch, label: &str, expanded| {
                let target = format!("context-usage-toggle-{label}");
                crate::keyboard::button(row.id(target.clone()))
                    .relative()
                    .cursor_pointer()
                    .aria_expanded(expanded)
                    .hover(|row| row.bg(crate::components::styles::hover_bg()))
                    .children(marker(|| target, || Some(self.session_id.clone())))
                    .on_click(cx.listener(move |panel, _, _, cx| {
                        let opened = &mut panel.context_usage.expanded;
                        if let Some(index) = opened.iter().position(|&key| key == branch) {
                            opened.remove(index);
                        } else {
                            opened.push(branch);
                        }
                        cx.stop_propagation();
                        cx.notify();
                    }))
                    .into_any_element()
            };
            let note = |selector: &'static str, text: String| {
                div()
                    .debug_selector(move || selector.into())
                    .px(px(8.))
                    .pb_1()
                    .text_size(px(11.))
                    .text_color(theme.TEXT_FAINT)
                    .child(text)
                    .into_any_element()
            };
            rows.push(note(
                "context-usage-basis",
                estimate_basis(display.meter.source).into(),
            ));
            for node in &categories {
                node.push_rows(0, opened, &mut rows, &mut decorate);
            }
            if let Some((used, over)) =
                used.zip(used.and_then(|used| material_overshoot(used, sum)))
            {
                rows.push(note(
                    "context-usage-estimate-over-note",
                    format!(
                        "Estimates add up to {}, {} above the reported {}. The bar scales them to fit.",
                        format_context_tokens(sum),
                        format_context_tokens(over),
                        format_context_tokens(used)
                    ),
                ));
            }
            if let Some(tokens) = unmatched {
                Node::leaf("Provider-side content", Some(tokens), residual_color).push_rows(
                    0,
                    opened,
                    &mut rows,
                    &mut decorate,
                );
                rows.push(div()
                    .debug_selector(|| "context-usage-provider-side-note".into())
                    .pl(px(8. + 18.))
                    .pr(px(8.))
                    .pb_1()
                    .text_size(px(11.))
                    .text_color(theme.TEXT_FAINT)
                    .child("Billed in the request but not stored in the transcript, such as server-side web search results.")
                    .into_any_element());
            }
            if let Some(tokens) = remaining {
                Node::leaf("Remaining", Some(tokens), free_color).push_rows(
                    0,
                    opened,
                    &mut rows,
                    &mut decorate,
                );
            }
        }
        let header = div()
            .flex_none()
            .flex()
            .w_full()
            .items_center()
            .justify_between()
            .gap_2()
            .px(px(6.))
            .text_size(px(12.))
            .child(
                div()
                    .flex_none()
                    .text_color(theme.TEXT_DIM)
                    .child("Context Window"),
            )
            .children(percent.map(|percent| {
                div()
                    .debug_selector(|| "context-usage-percent".into())
                    .flex_none()
                    .text_color(theme.TEXT_FAINT)
                    .child(if threshold.is_some() {
                        format!("{percent:.0}% of compact limit")
                    } else {
                        format!("{percent:.0}% used")
                    })
            }));
        let accent = theme.ACCENT;
        let headroom = geometry
            .zip(used)
            .zip(threshold)
            .and_then(|((bar, used), limit)| bar.headroom(used, limit));
        let owner_for_drag = cx.weak_entity();
        let bar_bounds = self.context_usage.bar_bounds.clone();
        let dragging = drag.is_some();
        let track = div()
            .debug_selector(|| "context-usage-bar".into())
            .absolute()
            .left_0()
            .top(px(HANDLE_OVERHANG))
            .w_full()
            .h(px(TRACK_HEIGHT))
            .flex()
            .rounded(px(TRACK_RADIUS))
            .bg(free_color)
            .children(occupied.map(|occupied| {
                let mut segments = segments.into_iter();
                div()
                    .debug_selector(|| "context-usage-occupied".into())
                    .w(relative(occupied))
                    .h_full()
                    .flex_none()
                    .flex()
                    .children(
                        segments
                            .next()
                            .map(|first| first.render(true))
                            .into_iter()
                            .chain(segments.map(|segment| segment.render(false))),
                    )
            }))
            .children(headroom.map(|share| {
                // Room left before the runtime compacts, in the same hue as
                // the accent but quieter than anything already used.
                div()
                    .debug_selector(|| "context-usage-headroom".into())
                    .w(relative(share))
                    .h_full()
                    .flex_none()
                    .bg(gpui::Rgba { a: 0.35, ..accent })
            }));
        let handle = threshold_fraction.map(|offset| {
            // A zero-width anchor at the limit keeps the marker's position
            // exact; the grabbable handle hangs centered on it.
            let editable = self.context_threshold_editable();
            let owner = cx.weak_entity();
            div()
                .debug_selector(|| "context-usage-threshold-marker".into())
                .absolute()
                .left(relative(offset))
                .top_0()
                .w(px(0.))
                .h(px(TRACK_HEIGHT + 2. * HANDLE_OVERHANG))
                .child(
                    div()
                        .id("context-usage-threshold-handle")
                        .absolute()
                        .left(px(-HANDLE_GRAB / 2.))
                        .top_0()
                        .w(px(HANDLE_GRAB))
                        .h_full()
                        .flex()
                        .justify_center()
                        .when(editable, |grab| {
                            grab.cursor(gpui::CursorStyle::ResizeLeftRight)
                                .on_mouse_down(gpui::MouseButton::Left, move |_, window, cx| {
                                    let _ = owner.update(cx, |panel, cx| {
                                        panel.begin_threshold_drag(cx);
                                    });
                                    window.refresh();
                                    cx.stop_propagation();
                                })
                        })
                        .child(
                            div()
                                .w(px(HANDLE_WIDTH))
                                .h_full()
                                .rounded(px(2.))
                                .bg(gpui::white())
                                .shadow_sm(),
                        ),
                )
                .when_some(drag, |anchor, tokens| {
                    anchor.child(
                        div()
                            .debug_selector(|| "context-usage-threshold-ghost".into())
                            .absolute()
                            .top(px(-GHOST_HEIGHT - 2.))
                            .left(px(-GHOST_WIDTH / 2.))
                            .w(px(GHOST_WIDTH))
                            .h(px(GHOST_HEIGHT))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(crate::components::styles::Radius::SM)
                            .bg(theme.chip_active_background())
                            .text_size(px(11.))
                            .font_family(theme.FONT_MONO)
                            .text_color(theme.TEXT)
                            .child(format_context_tokens(tokens)),
                    )
                })
        });
        let bar = div()
            .relative()
            .w_full()
            .h(px(TRACK_HEIGHT + 2. * HANDLE_OVERHANG))
            .flex_none()
            .child(track)
            .children(billing_fraction.map(|offset| {
                div()
                    .debug_selector(|| "context-usage-billing-marker".into())
                    .absolute()
                    .left(relative(offset))
                    .top(px(HANDLE_OVERHANG))
                    .h(px(TRACK_HEIGHT))
                    .w(px(2.))
                    .bg(theme.WARN)
            }))
            .children(handle)
            .child(
                gpui::canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        bar_bounds.set(Some(bounds));
                        if !dragging {
                            return;
                        }
                        let moved = owner_for_drag.clone();
                        window.on_mouse_event(
                            move |event: &gpui::MouseMoveEvent, phase, _window, cx| {
                                if !phase.capture() {
                                    return;
                                }
                                let limit = geometry.map(|bar| {
                                    bar.limit_at_pointer(
                                        f32::from(event.position.x),
                                        f32::from(bounds.left()),
                                        f32::from(bounds.size.width),
                                    )
                                });
                                let released = !event.dragging();
                                let _ = moved.update(cx, |panel, cx| {
                                    if released {
                                        panel.finish_threshold_drag(cx);
                                    } else if let Some(limit) = limit
                                        && panel.context_usage.drag != Some(limit)
                                    {
                                        // Repaint only when the snapped limit moves.
                                        panel.context_usage.drag = Some(limit);
                                        cx.notify();
                                    }
                                });
                                cx.stop_propagation();
                            },
                        );
                        let released = owner_for_drag.clone();
                        window.on_mouse_event(move |event: &gpui::MouseUpEvent, phase, _, cx| {
                            if phase.capture() && event.button == gpui::MouseButton::Left {
                                let _ = released.update(cx, |panel, cx| {
                                    panel.finish_threshold_drag(cx);
                                });
                                cx.stop_propagation();
                            }
                        });
                    },
                )
                .absolute()
                .size_full(),
            );
        let (used_text, total_text) = match value.split_once(" / ") {
            Some((used, total)) => (used.to_owned(), Some(format!(" / {total}"))),
            None => (value.clone(), None),
        };
        let totals = div()
            .flex_none()
            .flex()
            .w_full()
            .items_center()
            .justify_between()
            .flex_wrap()
            .gap_x_2()
            .text_size(px(12.))
            .font_family(theme.FONT_MONO)
            .child(
                div()
                    .flex_none()
                    .flex()
                    .debug_selector(move || selector)
                    .child(div().text_color(theme.TEXT).child(used_text))
                    .children(
                        total_text.map(|total| div().text_color(theme.TEXT_FAINT).child(total)),
                    ),
            )
            .children(threshold.map(|threshold| {
                div()
                    .flex_none()
                    .flex()
                    .gap_1()
                    .debug_selector(|| "context-usage-threshold-label".into())
                    .child(div().text_color(theme.TEXT_FAINT).child("Compact at"))
                    .child(
                        div()
                            .text_color(theme.TEXT)
                            .child(format_context_tokens(threshold)),
                    )
            }));
        let breakdown_toggle = (!categories.is_empty()).then(|| {
            let hidden = self.context_usage.breakdown_hidden;
            crate::keyboard::button(div().id("context-usage-breakdown-toggle"))
                .debug_selector(|| "context-usage-breakdown-toggle".into())
                .relative()
                .children(marker(
                    || "context-usage-breakdown-toggle".into(),
                    || Some(self.session_id.clone()),
                ))
                .flex_none()
                .w_full()
                .h(px(28.))
                .px(px(8.))
                .flex()
                .items_center()
                .justify_between()
                .rounded(crate::components::styles::Radius::SM)
                .cursor_pointer()
                .aria_expanded(!hidden)
                .text_size(px(12.))
                .text_color(theme.TEXT_DIM)
                .hover(|el| {
                    el.bg(crate::components::styles::hover_bg())
                        .text_color(theme.TEXT)
                })
                .on_click(cx.listener(|panel, _, _, cx| {
                    panel.context_usage.breakdown_hidden = !panel.context_usage.breakdown_hidden;
                    cx.stop_propagation();
                    cx.notify();
                }))
                .child("View Context Breakdown")
                .child(
                    gpui::svg()
                        .data(CHEVRON_UP_DOWN_ICON)
                        .size(px(12.))
                        .flex_none()
                        .text_color(theme.TEXT_DIM),
                )
        });
        let owner = cx.weak_entity();
        let body = div()
            .id("context-usage-scroll")
            .w_full()
            .min_w_0()
            .min_h_0()
            .max_h_full()
            .overflow_y_scroll()
            .p_2()
            .flex()
            .flex_col()
            .gap_1()
            .font_family(theme.FONT_UI)
            .text_size(px(13.))
            .child(header)
            .child(div().flex_none().px(px(6.)).child(bar))
            .child(div().flex_none().px(px(6.)).pb_1().child(totals))
            .children(cutoff.map(|cutoff| {
                div()
                    .debug_selector(|| "context-usage-billing-label".into())
                    .flex_none()
                    .px(px(6.))
                    .text_size(px(11.))
                    .text_color(theme.TEXT_FAINT)
                    .child(format!(
                        "Higher rates above {} input tokens per request",
                        format_context_tokens(cutoff)
                    ))
            }))
            .child(crate::components::Divider::horizontal())
            .children(breakdown_toggle)
            .when(show_breakdown, |body| {
                body.child(
                    div()
                        .debug_selector(|| "context-usage-breakdown".into())
                        .flex_none()
                        .flex()
                        .flex_col()
                        .text_size(px(12.))
                        .children(rows),
                )
            })
            .when(!categories.is_empty(), |body| {
                body.child(crate::components::Divider::horizontal())
            })
            .child(
                div()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .child(self.render_context_action(Action::Compact, cx))
                    .child(self.render_context_action(Action::Shake, cx)),
            )
            .children(match &self.context_usage.action {
                ActionState::ConfirmShake(preview) => Some(self.render_shake_preview(preview, cx)),
                ActionState::Finished { label, error } => Some(
                    div()
                        .id("context-usage-result")
                        .debug_selector(|| "context-usage-result".into())
                        .relative()
                        .children(marker(
                            || "context-usage-result".into(),
                            || Some(self.session_id.clone()),
                        ))
                        .px(px(6.))
                        .text_size(px(12.))
                        .text_color(if *error { theme.ERROR } else { theme.OK })
                        .child(label.clone()),
                ),
                _ => None,
            });
        let card = div()
            .id("context-usage")
            .debug_selector(|| "context-usage".into())
            .relative()
            .children(marker(
                || "context-usage".into(),
                || Some(self.session_id.clone()),
            ))
            .w_full()
            .min_w_0()
            .max_h_full()
            .flex()
            .flex_col()
            .child(
                crate::components::Popover::new()
                    .w_full()
                    .min_w_0()
                    .min_h_0()
                    .max_h_full()
                    .child(body),
            );
        Some(
            gpui::deferred(
                crate::input::popup::Popup::new(card, px(5.))
                    .at_composer()
                    .dismiss_outside(Some(std::rc::Rc::new(move |_, cx| {
                        let _ = owner.update(cx, |panel, cx| panel.close_context_usage(cx));
                    }))),
            )
            .with_priority(1)
            .into_any_element(),
        )
    }

    fn render_shake_preview(
        &self,
        preview: &ShakePreview,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let theme = Theme::global();
        let enabled = self.context_can_mutate() && self.session_id == preview.session_id;
        let confirm = div()
            .id("context-usage-shake-confirm")
            .debug_selector(|| "context-usage-shake-confirm".into())
            .relative()
            .children(marker(
                || "context-usage-shake-confirm".into(),
                || Some(self.session_id.clone()),
            ))
            .rounded_full()
            .px_2()
            .py_1()
            .bg(theme.chip_active_background())
            .text_color(if enabled {
                theme.TEXT
            } else {
                theme.TEXT_FAINT
            })
            .when(enabled, |el| {
                crate::keyboard::button(el)
                    .cursor_pointer()
                    .on_click(cx.listener(|panel, _, window, cx| {
                        if !panel.context_usage.open || !panel.context_can_mutate() {
                            return;
                        }
                        if let ActionState::ConfirmShake(preview) = &panel.context_usage.action
                            && panel.session_id == preview.session_id
                        {
                            let confirmation = preview.confirmation.clone();
                            window.focus(&panel.focus_handle, cx);
                            panel.run_shake_tools(ShakeToolsAction::Apply { confirmation }, cx);
                            cx.stop_propagation();
                        }
                    }))
            })
            .child("Confirm Shake");
        let cancel = crate::keyboard::button(div().id("context-usage-shake-cancel"))
            .debug_selector(|| "context-usage-shake-cancel".into())
            .relative()
            .children(marker(
                || "context-usage-shake-cancel".into(),
                || Some(self.session_id.clone()),
            ))
            .rounded_full()
            .px_2()
            .py_1()
            .bg(theme.chip_background())
            .cursor_pointer()
            .on_click(cx.listener(|panel, _, window, cx| {
                if matches!(panel.context_usage.action, ActionState::ConfirmShake(_)) {
                    window.focus(&panel.focus_handle, cx);
                    panel.context_usage.action = ActionState::Idle;
                    cx.notify();
                    cx.stop_propagation();
                }
            }))
            .child("Cancel");
        div()
            .id("context-usage-shake-preview")
            .flex()
            .flex_col()
            .gap_1()
            .text_size(px(12.))
            .child(format!(
                "Shorten {} {} · save about {} tokens",
                preview.stats.outputs_elided,
                if preview.stats.outputs_elided == 1 {
                    "old tool output"
                } else {
                    "old tool outputs"
                },
                format_tokens(preview.stats.estimated_tokens_saved)
            ))
            .when(preview.cache_at_risk, |el| {
                el.child(
                    div().text_color(theme.WARN).child(
                        "This may invalidate the prompt cache. The next turn may cost more.",
                    ),
                )
            })
            .child(div().flex().gap_2().child(confirm).child(cancel))
    }

    fn context_action_forecast(&self, action: Action) -> Option<String> {
        if self.context_usage.compacting {
            return Some("Compaction in progress".into());
        }
        if self.activity_active() {
            return Some("Turn in progress".into());
        }
        if self.context_usage.read.is_some() && !self.context_runtime_busy(action) {
            return None;
        }
        let forecast = self
            .context_usage
            .breakdown
            .as_ref()
            .and_then(|snapshot| snapshot.action_forecast)?;
        action_forecast_label(action, forecast)
    }

    fn render_context_action(
        &self,
        action: Action,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let enabled = self.context_action_enabled(action);
        let waiting = matches!(self.context_usage.action, ActionState::WaitingForBreakdown(current) if current == action);
        let running = self.context_usage.action.running_action() == Some(action);
        let forecast = (!waiting && !running)
            .then(|| self.context_action_forecast(action))
            .flatten();
        let label = if waiting {
            "Waiting for estimate…"
        } else if running && matches!(self.context_usage.action, ActionState::QueuedCompact) {
            "Compact queued…"
        } else if running {
            action.busy_label()
        } else {
            action.label()
        };
        let selector = action.selector();
        let session_id = self.session_id.clone();
        let compact_measurement = (action == Action::Compact)
            .then(|| {
                self.context_usage
                    .breakdown
                    .as_ref()?
                    .action_forecast?
                    .compact_measurement
            })
            .flatten();
        let theme = Theme::global();
        let savings = forecast.map(|forecast| {
            div()
                .id("context-usage-action-savings")
                .debug_selector(move || format!("{selector}-savings"))
                .font_family(theme.FONT_MONO)
                .text_size(px(12.))
                .text_color(theme.TEXT_FAINT)
                .child(forecast)
                .when_some(compact_measurement, |el, measurement| {
                    el.tooltip(move |_, cx| {
                        cx.new(|_| super::meter::MeterTooltip(format!(
                            "Local Snapcompact estimate: {} → {} tokens. Excludes provider-generated decisions.",
                            format_tokens(measurement.before_tokens), format_tokens(measurement.after_tokens),
                        ))).into()
                    })
                })
        });
        let row = crate::components::ListItem::new(("context-usage-action-row", action as usize))
            .disabled(!(enabled || waiting || running))
            .child(
                div()
                    .debug_selector(move || format!("{selector}-{label}"))
                    .child(label),
            )
            .when_some(savings, |row, savings| row.end_slot(savings));
        div()
            .id(selector)
            .debug_selector(move || selector.into())
            .relative()
            .children(marker(|| selector.into(), || Some(self.session_id.clone())))
            .w_full()
            .rounded(crate::components::styles::Radius::SM)
            .when(
                action == Action::Shake
                    && self.context_usage.shake_supported == Some(false)
                    && !running,
                |el| {
                    el.tooltip(|_, cx| {
                        cx.new(|_| {
                            super::meter::MeterTooltip(
                                "Manual tool shaking is unavailable on this runtime.".into(),
                            )
                        })
                        .into()
                    })
                },
            )
            .when(enabled, |el| {
                crate::keyboard::button(el)
                    .cursor_pointer()
                    .hover(|el| el.bg(crate::components::styles::hover_bg()))
                    .on_click(cx.listener(move |panel, _, window, cx| {
                        if panel.session_id != session_id
                            || !panel.context_usage.is_open()
                            || !panel.context_action_enabled(action)
                        {
                            return;
                        }
                        window.focus(&panel.focus_handle, cx);
                        if panel.context_usage.read.is_some() {
                            panel.context_usage.action = ActionState::WaitingForBreakdown(action);
                            cx.notify();
                        } else {
                            panel.start_context_action(action, cx);
                        }
                        cx.stop_propagation();
                    }))
            })
            .child(row)
    }
}

#[cfg(test)]
mod residual_threshold_tests {
    use super::*;

    #[test]
    fn only_material_provider_side_content_is_surfaced() {
        // 2.4% of 41k: below the 8% band and below the 4k floor.
        assert_eq!(material_residual(41_000, 40_000), None);
        // 39% of 41k: named instead of hidden.
        assert_eq!(material_residual(41_000, 25_000), Some(16_000));
        // 7% of 100k is under the 8k floor for that size.
        assert_eq!(material_residual(100_000, 93_000), None);
        // 8.5% of 200k clears both the band and the floor.
        assert_eq!(material_residual(200_000, 183_000), Some(17_000));
        // An estimate that overshoots has no provider-side content to name.
        assert_eq!(material_residual(41_000, 50_000), None);
    }
}

#[cfg(test)]
mod threshold_drag_tests {
    use super::*;
    use crate::harness::Command;

    fn snapshot(tokens: u64) -> ContextBreakdown {
        ContextBreakdown {
            session_id: Some("compaction-session".into()),
            model: Some("gpt-6.2-sol".into()),
            total_tokens: Some(tokens),
            limit_tokens: Some(1_000_000),
            estimated: false,
            categories: Vec::new(),
            meter: Some(ContextMeter {
                state: ContextMeterState::Live,
                occupied_tokens: Some(tokens),
                source: ContextOccupancySource::HistoricalReport,
                compaction_threshold_tokens: Some(400_000),
                model_window_tokens: Some(1_000_000),
                ..Default::default()
            }),
            residual_tokens: None,
            on_demand_tools: None,
            action_forecast: None,
            conversation: None,
        }
    }

    /// A native compaction shrinks the transcript from 402k to 25k. The
    /// daemon's saved occupancy still describes the replaced prompt until the
    /// next provider report, so the snapshot read that follows the completion
    /// must not undo the measured post-compaction size.
    #[gpui::test]
    fn a_stale_snapshot_never_undoes_a_compaction_estimate(cx: &mut gpui::TestAppContext) {
        let (bridge, commands) = crate::harness::spawn_recording();
        let (panel, vcx) = cx.add_window_view(|_, cx| {
            Panel::new("compaction-session".into(), None, None, bridge, cx)
        });
        panel.update(vcx, |panel, cx| {
            panel.provider = Some("openai".into());
            panel.model = Some("gpt-6.2-sol".into());
            panel.prime_context_meter(cx);
        });
        vcx.run_until_parked();
        let Ok(Command::ReadContextBreakdown { reply, .. }) = commands.try_recv() else {
            panic!("priming did not read the meter");
        };
        reply
            .try_send(crate::harness::ContextInspection {
                breakdown: Some(snapshot(402_000)),
                ..Default::default()
            })
            .unwrap();
        vcx.run_until_parked();
        panel.read_with(vcx, |panel, _| {
            assert_eq!(panel.context_display().occupied_tokens(), Some(402_000));
        });

        panel.update(vcx, |panel, cx| {
            panel.apply(
                &ApiEvent::CompactionDivider {
                    session_id: "compaction-session".into(),
                    content: "compacted · native · 402k→25k".into(),
                    running: false,
                    method: Some("native".into()),
                    trigger: Some("openai_native".into()),
                    pre_tokens: Some(402_000),
                    post_tokens: Some(25_000),
                },
                cx,
            );
            assert_eq!(panel.context_display().occupied_tokens(), Some(25_000));
        });
        vcx.run_until_parked();
        let Ok(Command::ReadContextBreakdown { reply, .. }) = commands.try_recv() else {
            panic!("the completed compaction did not refresh the meter");
        };
        // The daemon's saved occupancy still names the replaced prompt.
        reply
            .try_send(crate::harness::ContextInspection {
                breakdown: Some(snapshot(402_000)),
                ..Default::default()
            })
            .unwrap();
        vcx.run_until_parked();
        panel.read_with(vcx, |panel, _| {
            assert_eq!(
                panel.context_display().occupied_tokens(),
                Some(25_000),
                "a stale snapshot must not replace the measured post-compaction size"
            );
        });

        // A reconnect replays the stored occupancy, which still names the
        // pre-compaction prompt because native compaction is not a stored
        // replay event.
        panel.update(vcx, |panel, cx| {
            panel.apply(
                &ApiEvent::ContextOccupancy {
                    session_id: "compaction-session".into(),
                    prompt_tokens: 402_000,
                },
                cx,
            );
            assert_eq!(
                panel.context_display().occupied_tokens(),
                Some(25_000),
                "a replayed occupancy must not replace the measured post-compaction size"
            );
        });
    }

    fn inspection() -> crate::harness::ContextInspection {
        let mut breakdown = breakdown_view::fixture();
        breakdown.meter = Some(ContextMeter {
            occupied_tokens: Some(98_700),
            compaction_threshold_tokens: Some(500_000),
            model_window_tokens: Some(1_000_000),
            source: ContextOccupancySource::ProviderReported,
            state: ContextMeterState::Live,
            ..Default::default()
        });
        crate::harness::ContextInspection {
            breakdown: Some(breakdown),
            ..Default::default()
        }
    }

    #[gpui::test]
    fn dragging_the_handle_sets_a_snapped_limit_and_the_toggle_folds_the_list(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(crate::bind_workspace_keys);
        let (bridge, commands) = crate::harness::spawn_recording();
        let (panel, vcx) =
            cx.add_window_view(|_, cx| Panel::new("drag-session".into(), None, None, bridge, cx));
        vcx.update(|_, cx| Panel::connect_input(&panel, cx));
        panel.update(vcx, |panel, cx| {
            panel.model = Some("claude-sonnet-4-6".into());
            panel.apply(
                &ApiEvent::ContextOccupancy {
                    session_id: "drag-session".into(),
                    prompt_tokens: 98_700,
                },
                cx,
            );
        });
        vcx.run_until_parked();
        let meter = vcx.debug_bounds("panel-context-meter").unwrap();
        vcx.simulate_click(meter.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        let Ok(Command::ReadContextBreakdown { reply, .. }) = commands.try_recv() else {
            panic!("the popover did not read the breakdown");
        };
        reply.try_send(inspection()).unwrap();
        vcx.run_until_parked();

        // The breakdown folds and unfolds between its dividers.
        assert!(vcx.debug_bounds("context-usage-breakdown").is_some());
        let toggle = vcx.debug_bounds("context-usage-breakdown-toggle").unwrap();
        vcx.simulate_click(toggle.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("context-usage-breakdown").is_none());
        let toggle = vcx.debug_bounds("context-usage-breakdown-toggle").unwrap();
        vcx.simulate_click(toggle.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("context-usage-breakdown").is_some());

        // Drag the handle from 50% to about 30% of the window.
        let bar = vcx.debug_bounds("context-usage-bar").unwrap();
        let handle = vcx.debug_bounds("context-usage-threshold-marker").unwrap();
        let y = bar.center().y;
        let start = gpui::point(handle.left(), y);
        vcx.simulate_mouse_down(start, gpui::MouseButton::Left, gpui::Modifiers::default());
        vcx.run_until_parked();
        let target = gpui::point(bar.left() + bar.size.width * 0.3041, y);
        vcx.simulate_mouse_move(
            target,
            Some(gpui::MouseButton::Left),
            gpui::Modifiers::default(),
        );
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("context-usage-threshold-ghost").is_some());
        assert!(commands.try_recv().is_err(), "nothing is saved mid-drag");
        vcx.simulate_mouse_up(target, gpui::MouseButton::Left, gpui::Modifiers::default());
        vcx.run_until_parked();
        let Ok(Command::SetCompactionThreshold {
            session_id,
            threshold_tokens,
            ..
        }) = commands.try_recv()
        else {
            panic!("releasing the handle did not save the limit");
        };
        assert_eq!(session_id, "drag-session");
        assert_eq!(threshold_tokens, Some(300_000));
        assert!(vcx.debug_bounds("context-usage-threshold-ghost").is_none());
    }
}

#[cfg(test)]
mod mcp_accounting_tests {
    use super::*;
    use crate::harness::Command;
    use jcode_sdk::api::{ContextBreakdown, ContextOnDemandTools};

    #[test]
    fn estimates_past_the_reported_total_are_named_only_beyond_noise() {
        // The owner's screen: 384.7K of estimates against 352.2K reported.
        assert_eq!(material_overshoot(352_200, 384_709), Some(32_509));
        // Under 8% and under the 4k floor is estimator rounding.
        assert_eq!(material_overshoot(100_000, 104_000), None);
        assert_eq!(material_overshoot(30_000, 33_900), None);
        // An estimate below the total is provider-side content, not overshoot.
        assert_eq!(material_overshoot(352_200, 300_000), None);
    }

    #[test]
    fn captions_say_which_figure_is_observed() {
        use ContextOccupancySource::*;
        assert!(estimate_basis(ProviderReported).starts_with("Total is reported by the provider"));
        assert!(estimate_basis(HistoricalReport).contains("last report"));
        assert!(estimate_basis(CompactionEstimate).contains("after compaction"));
        assert_eq!(
            estimate_basis(LocalEstimate),
            "Total and rows are local estimates."
        );
        for source in [
            ProviderReported,
            HistoricalReport,
            CompactionEstimate,
            Unknown,
        ] {
            assert!(estimate_basis(source).ends_with("Rows are local estimates."));
        }
    }

    fn waiting(mcp: u32, other: u32, tokens: u64) -> Option<ContextOnDemandTools> {
        Some(ContextOnDemandTools {
            mcp_tools: mcp,
            other_tools: other,
            estimated_tokens: tokens,
        })
    }

    #[test]
    fn on_demand_note_separates_waiting_none_and_unknown() {
        let mut breakdown = breakdown_view::mcp_on_demand_fixture();
        let note = |breakdown: &ContextBreakdown, in_request| {
            breakdown_view::on_demand_note(breakdown, in_request)
        };
        assert_eq!(
            note(&breakdown, Some(0)).as_deref(),
            Some(
                "On demand, not in the request: 98 MCP tools and 11 other tools. \
                 About 23K if all were loaded."
            )
        );
        breakdown.on_demand_tools = waiting(1, 0, 900);
        assert!(note(&breakdown, Some(0)).unwrap().contains("1 MCP tool."));
        // Nothing waiting is a fact, not a gap: no line at all.
        breakdown.on_demand_tools = waiting(0, 0, 0);
        assert_eq!(note(&breakdown, Some(0)), None);
        // A session that does not report the count cannot claim zero is the whole story.
        breakdown.on_demand_tools = None;
        assert_eq!(
            note(&breakdown, Some(0)).as_deref(),
            Some("On-demand tools: not reported by this session.")
        );
        assert_eq!(note(&breakdown, Some(4_000)), None);
        assert_eq!(note(&breakdown, None), None);
    }

    /// Open the popover on `breakdown` and return bounds lookups.
    fn open(
        cx: &mut gpui::TestAppContext,
        breakdown: ContextBreakdown,
    ) -> &mut gpui::VisualTestContext {
        cx.update(crate::bind_workspace_keys);
        let (bridge, commands) = crate::harness::spawn_recording();
        let (panel, vcx) =
            cx.add_window_view(|_, cx| Panel::new("mcp-session".into(), None, None, bridge, cx));
        vcx.update(|_, cx| Panel::connect_input(&panel, cx));
        panel.update(vcx, |panel, cx| {
            panel.model = Some("gpt-6.2-astra".into());
            panel.apply(
                &ApiEvent::ContextOccupancy {
                    session_id: "mcp-session".into(),
                    prompt_tokens: 352_200,
                },
                cx,
            );
        });
        vcx.run_until_parked();
        let meter = vcx.debug_bounds("panel-context-meter").unwrap();
        vcx.simulate_click(meter.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        let Ok(Command::ReadContextBreakdown { reply, .. }) = commands.try_recv() else {
            panic!("the popover did not read the breakdown");
        };
        reply
            .try_send(crate::harness::ContextInspection {
                breakdown: Some(breakdown),
                ..Default::default()
            })
            .unwrap();
        vcx.run_until_parked();
        vcx
    }

    #[gpui::test]
    fn the_owners_screen_names_what_is_estimated_and_what_waits_on_demand(
        cx: &mut gpui::TestAppContext,
    ) {
        let vcx = open(cx, breakdown_view::mcp_on_demand_fixture());
        assert!(vcx.debug_bounds("context-usage-basis").is_some());
        assert!(
            vcx.debug_bounds("context-usage-note-MCP & dynamic tools")
                .is_some()
        );
        assert!(
            vcx.debug_bounds("context-usage-estimate-over-note")
                .is_some()
        );
        // The MCP row still reads zero: nothing is loaded into the request.
        assert!(
            vcx.debug_bounds("context-usage-count-MCP & dynamic tools-0")
                .is_some()
        );
        // The bar stays inside its track even though the rows sum past the total.
        let bar = vcx.debug_bounds("context-usage-bar").unwrap();
        let occupied = vcx.debug_bounds("context-usage-occupied").unwrap();
        assert!(occupied.size.width <= bar.size.width);
        let share = occupied.size.width / bar.size.width;
        assert!((share - 0.352).abs() < 0.01, "occupied share {share}");
        let conversation = vcx
            .debug_bounds("context-usage-segment-Conversation")
            .unwrap();
        // Estimates are scaled to the reported total, not drawn past it:
        // Conversation is 363.3K of the 384.7K estimated. Slivers keep a
        // minimum width, so allow a few pixels either way.
        let scaled = conversation.size.width / occupied.size.width;
        assert!((scaled - 0.944).abs() < 0.02, "conversation share {scaled}");
        assert!(conversation.right() <= occupied.right() + gpui::px(12.));
    }

    #[gpui::test]
    fn an_unreported_zero_and_a_consistent_total_stay_quiet(cx: &mut gpui::TestAppContext) {
        let mut legacy = breakdown_view::mcp_on_demand_fixture();
        legacy.on_demand_tools = None;
        // Rows that add up to the reported total need no overshoot note.
        for category in &mut legacy.categories {
            if category.kind == jcode_sdk::api::ContextBreakdownKind::Conversation {
                category.tokens = Some(352_200 - 1_600 - 9_700 - 10_000 - 109);
            }
        }
        let vcx = open(cx, legacy);
        assert!(vcx.debug_bounds("context-usage-basis").is_some());
        assert!(
            vcx.debug_bounds("context-usage-note-MCP & dynamic tools")
                .is_some()
        );
        assert!(
            vcx.debug_bounds("context-usage-estimate-over-note")
                .is_none()
        );
    }
}
