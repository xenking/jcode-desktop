//! Per-response accounting, separate from latest-request context occupancy.
use super::*;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ResponseStats {
    pub duration_secs: Option<f64>,
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub cache_read_tokens: Option<u64>,
    pub cache_creation_tokens: Option<u64>,
    pub tool_calls: Option<u64>,
    /// Unix epoch milliseconds when the response arrived (live: when the turn
    /// finished, restored: the stored message's record time). Never render time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at_ms: Option<i64>,
    /// Last observed model-usage event, distinct from the end of the turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_at_ms: Option<i64>,
}

impl From<jcode_sdk::ResponseStats> for ResponseStats {
    fn from(stats: jcode_sdk::ResponseStats) -> Self {
        Self {
            duration_secs: stats.duration_secs,
            input_tokens: stats.input_tokens,
            output_tokens: stats.output_tokens,
            cache_read_tokens: stats.cache_read_tokens,
            cache_creation_tokens: stats.cache_creation_tokens,
            tool_calls: stats.tool_calls,
            at_ms: None,
            cache_at_ms: None,
        }
    }
}

pub(super) fn fixture() -> ResponseStats {
    ResponseStats {
        duration_secs: Some(84.),
        input_tokens: Some(24_600),
        output_tokens: Some(1_800),
        cache_read_tokens: Some(18_200),
        cache_creation_tokens: None,
        tool_calls: Some(5),
        at_ms: Some(1_794_720_074_000),
        cache_at_ms: None,
    }
}

#[derive(Default)]
pub(super) struct Tracker {
    started: Option<Instant>,
    active: bool,
    stats: ResponseStats,
    tools: HashSet<String>,
    cache_touch: Option<(i64, Option<u64>)>,
}

impl Tracker {
    pub(super) fn observe(&mut self, event: &ApiEvent, _provider: Option<&str>) {
        match event {
            ApiEvent::MessageAccepted { .. } => {
                self.started.get_or_insert_with(Instant::now);
            }
            ApiEvent::SessionStatus { status, .. }
                if matches!(
                    status.as_str(),
                    "processing" | "running" | "busy" | "generating" | "thinking" | "running_tools"
                ) =>
            {
                self.started.get_or_insert_with(Instant::now);
            }
            ApiEvent::TextDelta { text, .. } | ApiEvent::ReasoningDelta { text, .. } => {
                self.active |= !text.is_empty();
            }
            ApiEvent::ToolStart { call_id, .. } => {
                self.active = true;
                if self.tools.insert(call_id.clone()) {
                    *self.stats.tool_calls.get_or_insert(0) += 1;
                }
            }
            // Legacy response-footer counters. Prompt cache request accounting
            // uses RequestUsage instead, since these snapshots can repeat.
            ApiEvent::TokenUsage {
                input,
                output,
                cache_read_input,
                cache_creation_input,
                ..
            } => {
                self.active = true;
                if let Some(tokens) = cache_read_input
                    .filter(|tokens| *tokens > 0)
                    .or(cache_creation_input.filter(|tokens| *tokens > 0))
                    && let Some(at) = now_ms()
                {
                    self.cache_touch = Some((at, Some(tokens)));
                }
                add(&mut self.stats.input_tokens, *input);
                add(&mut self.stats.output_tokens, *output);
                if let Some(read) = cache_read_input {
                    add(&mut self.stats.cache_read_tokens, *read);
                }
                if let Some(created) = cache_creation_input {
                    add(&mut self.stats.cache_creation_tokens, *created);
                }
            }
            _ => {}
        }
    }

    pub(super) fn cache_touch(&self) -> Option<(i64, Option<u64>)> {
        self.cache_touch
    }

    pub(super) fn finish(&mut self) -> Option<ResponseStats> {
        let mut finished = std::mem::take(self);
        if !finished.active {
            return None;
        }
        finished.stats.duration_secs = finished.started.map(|at| at.elapsed().as_secs_f64());
        finished.stats.cache_at_ms = finished.cache_touch.map(|(at, _)| at);
        finished.stats.at_ms = now_ms();
        (!finished.stats.is_empty()).then_some(finished.stats)
    }
}

/// Wall-clock time as Unix epoch milliseconds, for stamping live messages.
pub(super) fn now_ms() -> Option<i64> {
    let since = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?;
    i64::try_from(since.as_millis()).ok()
}

/// `HH:MM` for an epoch-millisecond timestamp in the given zone.
pub(super) fn clock_label_in<Tz: chrono::TimeZone>(ms: i64, zone: &Tz) -> Option<String>
where
    Tz::Offset: std::fmt::Display,
{
    Some(
        zone.timestamp_millis_opt(ms)
            .single()?
            .format("%H:%M")
            .to_string(),
    )
}

/// `HH:MM` in the viewer's local zone. Derived from the message's own
/// timestamp, never from render time.
pub(super) fn clock_label(ms: i64) -> Option<String> {
    clock_label_in(ms, &chrono::Local)
}

fn response_clock<Tz: chrono::TimeZone>(ms: i64, zone: &Tz) -> Option<String>
where
    Tz::Offset: std::fmt::Display,
{
    Some(
        zone.timestamp_millis_opt(ms)
            .single()?
            .format("%H:%M:%S")
            .to_string(),
    )
}

fn add(total: &mut Option<u64>, value: u64) {
    *total = Some(total.unwrap_or_default().saturating_add(value));
}

fn duration_label(seconds: f64) -> Option<String> {
    if !seconds.is_finite() || seconds < 0. {
        return None;
    }
    let seconds = seconds.round() as u64;
    Some(if seconds == 0 {
        "<1s".into()
    } else if seconds < 60 {
        format!("{seconds}s")
    } else if seconds < 3600 {
        format!("{}m {}s", seconds / 60, seconds % 60)
    } else {
        format!("{}h {}m", seconds / 3600, seconds % 3600 / 60)
    })
}

struct StatsTooltip(Vec<(&'static str, String)>);
impl Render for StatsTooltip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let _render_scope = crate::render_stats::scope("StatsTooltip");
        div()
            .debug_selector(|| "stats-tooltip".into())
            .flex()
            .flex_col()
            .gap_1()
            .px_3()
            .py_2()
            .min_w(px(190.))
            .rounded_xl()
            .bg(Theme::global().HEADER_BG)
            .border_1()
            .border_color(Theme::global().PANEL_BORDER)
            .text_size(px(11.))
            .text_color(Theme::global().TEXT_DIM)
            .child(
                div()
                    .text_color(Theme::global().TEXT)
                    .font_weight(FontWeight::MEDIUM)
                    .child("Response details"),
            )
            .children(self.0.iter().enumerate().map(|(index, (label, value))| {
                div()
                    .debug_selector(move || format!("stats-tooltip-row-{index}"))
                    .flex()
                    .flex_none()
                    .justify_between()
                    .gap_4()
                    .child(*label)
                    .child(
                        div()
                            .text_color(Theme::global().TEXT)
                            .font_family(Theme::global().FONT_MONO)
                            .child(value.clone()),
                    )
            }))
    }
}

impl ResponseStats {
    pub(super) fn merge_history(&mut self, stored: Self) {
        self.duration_secs = stored.duration_secs.or(self.duration_secs);
        self.input_tokens = stored.input_tokens.or(self.input_tokens);
        self.output_tokens = stored.output_tokens.or(self.output_tokens);
        self.cache_read_tokens = stored.cache_read_tokens.or(self.cache_read_tokens);
        self.cache_creation_tokens = stored.cache_creation_tokens.or(self.cache_creation_tokens);
        self.tool_calls = stored.tool_calls.or(self.tool_calls);
        self.at_ms = stored.at_ms.or(self.at_ms);
        self.cache_at_ms = stored.cache_at_ms.or(self.cache_at_ms);
    }

    pub(super) fn is_empty(&self) -> bool {
        self.at_ms.is_none()
            && self.duration_secs.is_none()
            && self.input_tokens.is_none()
            && self.output_tokens.is_none()
            && self.cache_read_tokens.is_none()
            && self.cache_creation_tokens.is_none()
            && self.tool_calls.is_none_or(|count| count == 0)
    }

    fn detail(&self) -> Vec<(&'static str, String)> {
        let mut details = Vec::new();
        if let Some(duration) = self.duration_secs.and_then(duration_label) {
            details.push(("Worked", duration));
        }
        if let Some(count) = self.tool_calls.filter(|count| *count > 0) {
            details.push(("Tools", count.to_string()));
        }
        if let Some(input) = self.input_tokens {
            details.push(("Input", input.to_string()));
        }
        if let Some(output) = self.output_tokens {
            details.push(("Output", output.to_string()));
        }
        if let Some(read) = self.cache_read_tokens {
            details.push(("Cache read", read.to_string()));
        }
        if let Some(created) = self.cache_creation_tokens {
            details.push(("Cache write", created.to_string()));
        }
        if details.is_empty() {
            details.push(("Usage", "Not reported".into()));
        }
        details
    }

    pub(super) fn render(&self, index: usize) -> gpui::Stateful<gpui::Div> {
        let detail = self.detail();
        let time = self.at_ms.and_then(|ms| response_clock(ms, &chrono::Local));
        let selector = if time.is_some() {
            "response-time"
        } else {
            "response-details"
        };
        let label = time.unwrap_or_else(|| "Details".into());
        div()
            .id(("response-stats", index))
            .debug_selector(|| "response-stats".into())
            .flex()
            .justify_end()
            .px_1()
            .child(
                div()
                    .id(selector)
                    .debug_selector(|| selector.into())
                    .relative()
                    .children(crate::fixture_control_targets::marker(
                        || format!("response-time:{index}"),
                        || None,
                    ))
                    .py_1()
                    .font_family(Theme::global().FONT_MONO)
                    .text_size(px(10.))
                    .text_color(Theme::global().TEXT_DIM)
                    .tooltip(move |_, cx| cx.new(|_| StatsTooltip(detail.clone())).into())
                    .child(label),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn response_tooltip_renders_separate_token_rows(cx: &mut gpui::TestAppContext) {
        let stats = ResponseStats {
            input_tokens: Some(135_000),
            output_tokens: Some(500),
            cache_read_tokens: Some(42),
            cache_creation_tokens: Some(10),
            ..Default::default()
        };
        assert_eq!(
            stats.detail(),
            [
                ("Input", "135000".into()),
                ("Output", "500".into()),
                ("Cache read", "42".into()),
                ("Cache write", "10".into())
            ]
        );
        let (_, vcx) = cx.add_window_view(|_, _| StatsTooltip(stats.detail()));
        vcx.run_until_parked();
        let mut bottom = vcx.debug_bounds("stats-tooltip").unwrap().top();
        for selector in [
            "stats-tooltip-row-0",
            "stats-tooltip-row-1",
            "stats-tooltip-row-2",
            "stats-tooltip-row-3",
        ] {
            let row = vcx.debug_bounds(selector).unwrap();
            assert!(row.top() >= bottom);
            bottom = row.bottom();
        }
    }

    fn usage(input: u64, output: u64, cache: Option<u64>) -> ApiEvent {
        ApiEvent::TokenUsage {
            session_id: "stats".into(),
            input,
            output,
            cache_read_input: cache,
            cache_creation_input: None,
            effective_budget: None,
        }
    }

    #[test]
    fn footer_clock_includes_seconds_and_uses_the_message_record() {
        // 2026-11-15T05:21:14Z rendered in a fixed +11:00 zone.
        let zone = chrono::FixedOffset::east_opt(11 * 3600).unwrap();
        assert_eq!(
            response_clock(1_794_720_074_000, &zone).as_deref(),
            Some("16:21:14")
        );
        assert!(fixture().detail().contains(&("Worked", "1m 24s".into())));
    }

    #[gpui::test]
    fn history_timestamps_survive_loading_and_shift_with_prepended_history(
        cx: &mut gpui::TestAppContext,
    ) {
        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            let mut workspace =
                crate::workspace::Workspace::for_test(crate::learning::Coach::new(), cx);
            workspace.push_test_panel("stats-time", cx);
            workspace
        });
        let panel = workspace.read_with(vcx, |w, _| w.test_panel(0).unwrap());
        panel.update(vcx, |panel, cx| {
            panel.items.clear();
            panel.history_loaded = false;
            let message =
                |role: &str, content: &str, at: i64, stats: bool| jcode_sdk::HistoryMessage {
                    memory: None,
                    attachments: Vec::new(),
                    role: role.into(),
                    content: content.into(),
                    timestamp_ms: Some(at),
                    tool: None,
                    response_stats: stats.then(|| jcode_sdk::ResponseStats {
                        input_tokens: Some(1_000),
                        ..Default::default()
                    }),
                    ask: None,
                };
            panel.load_history(
                vec![
                    message("user", "Question", 1_794_720_060_000, false),
                    message("assistant", "Answer", 1_794_720_074_000, true),
                ],
                vec![],
                cx,
            );
            assert_eq!(
                panel.user_clock(0),
                clock_label(1_794_720_060_000),
                "prompt shows its stored time, not render time"
            );
            let Item::ResponseStats(stats) = &panel.items[2] else {
                panic!("missing stats")
            };
            assert_eq!(stats.at_ms, Some(1_794_720_074_000));
            assert_eq!(
                response_clock(
                    stats.at_ms.unwrap(),
                    &chrono::FixedOffset::east_opt(11 * 3600).unwrap()
                )
                .as_deref(),
                Some("16:21:14")
            );
        });
    }

    #[gpui::test]
    fn response_stats_appear_only_after_completion_and_paint_below_answer(
        cx: &mut gpui::TestAppContext,
    ) {
        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            let mut workspace =
                crate::workspace::Workspace::for_test(crate::learning::Coach::new(), cx);
            workspace.push_test_panel("stats", cx);
            workspace
        });
        let panel = workspace.read_with(vcx, |w, _| w.test_panel(0).unwrap());
        panel.update(vcx, |panel, cx| {
            panel.items.clear();
            panel.apply(
                &ApiEvent::SessionStatus {
                    session_id: "stats".into(),
                    status: "processing".into(),
                    pending_soft_interrupts: None,
                },
                cx,
            );
            panel.response_stats.started = Some(Instant::now() - Duration::from_secs(84));
            panel.apply(
                &ApiEvent::TextDelta {
                    message_id: None,
                    session_id: "stats".into(),
                    text: "Completed answer.".into(),
                },
                cx,
            );
            panel.apply(&usage(24_600, 1_800, Some(18_200)), cx);
            assert!(
                !panel
                    .items
                    .iter()
                    .any(|item| matches!(item, Item::ResponseStats(_)))
            );
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("response-stats").is_none());
        panel.update(vcx, |panel, cx| {
            panel.apply(
                &ApiEvent::TurnDone {
                    session_id: "stats".into(),
                    pending_soft_interrupts: None,
                },
                cx,
            );
            panel.apply(
                &ApiEvent::TurnDone {
                    session_id: "stats".into(),
                    pending_soft_interrupts: None,
                },
                cx,
            );
            panel.apply(
                &ApiEvent::SessionStatus {
                    session_id: "stats".into(),
                    status: "idle".into(),
                    pending_soft_interrupts: None,
                },
                cx,
            );
            assert!(
                matches!(&panel.items[0], Item::Assistant(text) if text == "Completed answer.")
            );
            assert_eq!(
                panel.items.len(),
                2,
                "duplicate completion must not duplicate the footer"
            );
            let Item::ResponseStats(stats) = &panel.items[1] else {
                panic!("missing footer")
            };
            assert!(stats.detail().contains(&("Worked", "1m 24s".into())));
            assert!(stats.detail().contains(&("Input", "24600".into())));
            assert!(stats.detail().contains(&("Output", "1800".into())));
        });
        vcx.run_until_parked();
        let answer = vcx.debug_bounds("assistant-response").unwrap();
        let footer = vcx.debug_bounds("response-stats").unwrap();
        assert!(footer.size.height > px(0.));
        let time = vcx.debug_bounds("response-time").unwrap();
        assert!(time.left() > footer.left() + footer.size.width / 2.);
        assert!(time.right() <= footer.right());
        assert!(
            footer.top() >= answer.bottom(),
            "footer must follow the response"
        );
    }

    #[test]
    fn response_stats_count_unique_tools_and_keep_missing_tokens_unknown() {
        let mut tracker = Tracker::default();
        for call_id in ["one", "one", "two"] {
            tracker.observe(
                &ApiEvent::ToolStart {
                    session_id: "stats".into(),
                    call_id: call_id.into(),
                    name: "read".into(),
                },
                None,
            );
        }
        let stats = tracker.finish().unwrap();
        assert_eq!(stats.tool_calls, Some(2));
        assert!(stats.at_ms.is_some(), "a finished live response is stamped");
        assert_eq!(stats.input_tokens, None);
        assert_eq!(stats.detail(), [("Tools", "2".into())]);
        assert!(tracker.finish().is_none());
    }

    #[gpui::test]
    fn response_stats_history_and_reconnect_keep_one_authoritative_footer(
        cx: &mut gpui::TestAppContext,
    ) {
        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            let mut workspace =
                crate::workspace::Workspace::for_test(crate::learning::Coach::new(), cx);
            workspace.push_test_panel("stats-history", cx);
            workspace
        });
        let panel = workspace.read_with(vcx, |w, _| w.test_panel(0).unwrap());
        let history = || {
            vec![
                jcode_sdk::HistoryMessage {
                    memory: None,
                    attachments: Vec::new(),
                    role: "user".into(),
                    content: "Question".into(),
                    response_stats: None,
                    timestamp_ms: None,
                    tool: None,
                    ask: None,
                },
                jcode_sdk::HistoryMessage {
                    memory: None,
                    attachments: Vec::new(),
                    timestamp_ms: None,
                    role: "assistant".into(),
                    content: "Answer".into(),
                    tool: None,
                    response_stats: Some(jcode_sdk::ResponseStats {
                        input_tokens: Some(12_000),
                        output_tokens: Some(500),
                        tool_calls: Some(1),
                        ..Default::default()
                    }),
                    ask: None,
                },
            ]
        };
        panel.update(vcx, |panel, cx| {
            panel.items.clear();
            panel.history_loaded = false;
            panel.load_history(history(), vec![], cx);
            assert_eq!(panel.items.len(), 3);
            let Item::ResponseStats(stats) = &panel.items[2] else {
                panic!("missing saved stats")
            };
            assert_eq!(
                stats.detail(),
                [
                    ("Tools", "1".into()),
                    ("Input", "12000".into()),
                    ("Output", "500".into())
                ]
            );
            for _ in 0..2 {
                panel.load_history(history(), vec![], cx);
                panel.apply(
                    &ApiEvent::SessionStatus {
                        session_id: "stats-history".into(),
                        status: "idle".into(),
                        pending_soft_interrupts: None,
                    },
                    cx,
                );
            }
            assert_eq!(
                panel.items.len(),
                3,
                "history refresh must not append duplicate stats"
            );
            panel.items.truncate(1);
            panel.streaming_text = "Ans".into();
            panel.response_stats.observe(&usage(100, 10, None), None);
            panel.response_stats.started = Some(Instant::now() - Duration::from_secs(84));
            panel.load_history(history(), vec![], cx);
            assert_eq!(
                panel.items.len(),
                1,
                "history stats are not a completion signal"
            );
            panel.apply(
                &ApiEvent::SessionStatus {
                    session_id: "stats-history".into(),
                    status: "idle".into(),
                    pending_soft_interrupts: None,
                },
                cx,
            );
            assert_eq!(panel.items.len(), 3);
            let Item::ResponseStats(stats) = &panel.items[2] else {
                panic!("missing recovered stats")
            };
            assert_eq!(
                stats.input_tokens,
                Some(12_000),
                "authoritative history replaces partial telemetry"
            );
            assert_eq!(stats.output_tokens, Some(500));
            assert!(stats.detail().contains(&("Worked", "1m 24s".into())));
        });
        panel.update(vcx, |panel, cx| {
            panel.items.clear();
            panel.history_loaded = false;
            panel.load_history(history(), vec![], cx);
        });
        vcx.run_until_parked();
        let target = vcx.debug_bounds("response-details").unwrap().center();
        vcx.simulate_mouse_move(target, None, Default::default());
        vcx.run_until_parked();
        vcx.executor().advance_clock(Duration::from_secs(1));
        vcx.run_until_parked();
        for selector in [
            "stats-tooltip-row-0",
            "stats-tooltip-row-1",
            "stats-tooltip-row-2",
        ] {
            assert!(vcx.debug_bounds(selector).is_some(), "{selector}");
        }
    }

    #[test]
    fn response_stats_sum_rounds_and_reset_without_double_counting_cache() {
        let mut tracker = Tracker {
            started: Some(Instant::now() - Duration::from_secs(84)),
            ..Tracker::default()
        };
        tracker.observe(&usage(12_000, 500, Some(8_000)), Some("openai"));
        tracker.observe(&usage(15_000, 900, Some(10_000)), Some("openai"));
        let stats = tracker.finish().unwrap();
        assert_eq!(stats.input_tokens, Some(27_000));
        assert_eq!(stats.output_tokens, Some(1_400));
        assert_eq!(stats.cache_read_tokens, Some(18_000));
        assert!(stats.detail().contains(&("Worked", "1m 24s".into())));
        assert!(tracker.finish().is_none());
        tracker.observe(&usage(100, 20, None), Some("openai"));
        assert_eq!(tracker.finish().unwrap().input_tokens, Some(100));
    }

    #[test]
    fn response_stats_preserve_provider_counters_and_unknowns() {
        let mut tracker = Tracker::default();
        tracker.observe(&usage(2_000, 400, Some(8_000)), Some("anthropic"));
        assert_eq!(tracker.finish().unwrap().input_tokens, Some(2_000));
        tracker.observe(
            &ApiEvent::TextDelta {
                message_id: None,
                session_id: "stats".into(),
                text: "Hi".into(),
            },
            None,
        );
        let time_only = tracker
            .finish()
            .expect("plain reply has a time even without telemetry");
        assert!(time_only.at_ms.is_some());
        assert_eq!(time_only.detail(), [("Usage", "Not reported".into())]);
    }

    #[test]
    fn response_stats_format_short_long_and_invalid_durations() {
        assert_eq!(duration_label(0.1).as_deref(), Some("<1s"));
        assert_eq!(duration_label(59.8).as_deref(), Some("1m 0s"));
        assert_eq!(duration_label(3724.).as_deref(), Some("1h 2m"));
        assert_eq!(duration_label(f64::NAN), None);
        assert_eq!(duration_label(-1.), None);
    }
}
