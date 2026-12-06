use super::*;

use super::context_usage_breakdown as breakdown_view;
use crate::fixture_control_targets::marker;
use crate::harness::ContextBreakdownTarget;
use breakdown_view::{Branch, Node, Segment, percent_of};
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
    action: ActionState,
    shake_supported: Option<bool>,
    shake_task: Option<Task<()>>,
    pub(super) compacting: bool,
    compact_measurement_supported: bool,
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
}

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

    fn discard_context_preview(&mut self) {
        self.context_usage.read = None;
        self.context_usage.refresh_queued = false;
        self.context_usage.breakdown = None;
    }

    pub(crate) fn refresh_context_usage(&mut self, cx: &mut Context<Self>) {
        if crate::fixture_control_targets::context_usage_fixture() {
            let snapshot = breakdown_view::fixture();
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
                        if meter.state == ContextMeterState::Live
                            && meter.occupied_tokens.is_some()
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
        let percent = display.percent();
        let threshold = display.threshold();
        let window = display.window();
        let value = display.value_over(false, window);
        let selector = format!("context-usage-value-{value}");
        let categories = breakdown_view::categories(self.context_usage.breakdown.as_ref());
        let used = display.meter.occupied_tokens;
        let occupied = used
            .zip(window)
            .map(|(used, window)| (used as f64 / window as f64).min(1.) as f32);
        // Remaining is measured to the point the runtime compacts, which is
        // what the owner can act on before the window fills.
        let remaining = used
            .zip(display.scale())
            .map(|(used, scale)| scale.saturating_sub(used));
        let free_color = gpui::rgba(0x8c8c8c55);
        let fraction_of_window = |tokens: u64| {
            window.and_then(|window| {
                (tokens < window).then(|| (tokens as f64 / window as f64) as f32)
            })
        };
        let threshold_fraction = threshold.and_then(fraction_of_window);
        let cutoff = display
            .meter
            .long_context_pricing_above_input_tokens
            .filter(|&n| n > 0);
        let billing_fraction = cutoff.and_then(fraction_of_window);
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
        let share_of = window.or(used);
        let mut rows = Vec::new();
        if show_breakdown {
            let opened = &self.context_usage.expanded;
            let mut decorate = |row: gpui::Div, branch, label: &str, expanded| {
                let target = format!("context-usage-toggle-{label}");
                crate::keyboard::button(row.id(target.clone()))
                    .relative()
                    .rounded_full()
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
            for node in &categories {
                node.push_rows(0, opened, share_of, &mut rows, &mut decorate);
            }
            if let Some(tokens) = unmatched {
                Node::leaf("Provider-side content", Some(tokens), residual_color).push_rows(
                    0,
                    opened,
                    share_of,
                    &mut rows,
                    &mut decorate,
                );
                rows.push(div()
                    .debug_selector(|| "context-usage-provider-side-note".into())
                    .pl(px(17.))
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
                    share_of,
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
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.TEXT_DIM)
                    .child("Context Window"),
            )
            .children(percent.map(|percent| {
                div()
                    .debug_selector(|| "context-usage-percent".into())
                    .flex_none()
                    .font_family(theme.FONT_MONO)
                    .text_color(theme.TEXT_FAINT)
                    .child(if threshold.is_some() {
                        format!("{percent:.0}% of compact limit")
                    } else {
                        format!("{percent:.0}% used")
                    })
            }));
        let bar = div()
            .debug_selector(|| "context-usage-bar".into())
            .relative()
            .w_full()
            .h(px(8.))
            .flex_none()
            .flex()
            .rounded_full()
            .when(occupied.is_none(), |bar| bar.bg(free_color))
            .children(occupied.map(|occupied| {
                div()
                    .debug_selector(|| "context-usage-occupied".into())
                    .w(relative(occupied))
                    .h_full()
                    .flex_none()
                    .flex()
                    .children(segments.into_iter().map(Segment::render))
            }))
            .children(occupied.filter(|fraction| *fraction < 1.).map(|occupied| {
                div()
                    .w(relative(1. - occupied))
                    .h_full()
                    .flex_none()
                    .rounded_full()
                    .bg(free_color)
            }))
            .children(billing_fraction.map(|offset| {
                div()
                    .debug_selector(|| "context-usage-billing-marker".into())
                    .absolute()
                    .left(relative(offset))
                    .top_0()
                    .h_full()
                    .w(px(2.))
                    .bg(theme.WARN)
            }))
            .children(threshold_fraction.map(|offset| {
                // A crisp tick that overhangs the bar so it reads at any fill.
                div()
                    .debug_selector(|| "context-usage-threshold-marker".into())
                    .absolute()
                    .left(relative(offset))
                    .top(px(-3.))
                    .h(px(14.))
                    .w(px(2.))
                    .rounded_full()
                    .bg(gpui::white())
                    .shadow_sm()
            }));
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
                    .debug_selector(move || selector)
                    .text_color(theme.TEXT)
                    .child(value),
            )
            .children(threshold.map(|threshold| {
                div()
                    .flex_none()
                    .debug_selector(|| "context-usage-threshold-label".into())
                    .text_color(theme.composer_secondary())
                    .child(format!("Compact at {}", format_context_tokens(threshold)))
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
                .self_start()
                .h(px(22.))
                .px_2()
                .flex()
                .items_center()
                .gap_1()
                .rounded_full()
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
                .child(
                    div()
                        .text_size(px(10.))
                        .child(if hidden { "▸" } else { "▾" }),
                )
                .child(if hidden {
                    "Show Context Breakdown"
                } else {
                    "Hide Context Breakdown"
                })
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
            .gap_2()
            .font_family(theme.FONT_UI)
            .text_size(px(13.))
            .child(header)
            .child(div().flex_none().px(px(6.)).child(bar))
            .child(div().flex_none().px(px(6.)).child(totals))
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
            .child(crate::components::Divider::horizontal())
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
