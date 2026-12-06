use super::chrome::{BAR_ICON, TAB_HEIGHT};
use super::turn::TurnOutcome;
use super::*;
use crate::components::styles::{Radius, TextSize};
use crate::swarm_glyph::{Icon, Mark, Motion};
use gpui::Rgba;

/// Widest the live status chip grows before its label truncates.
const STATUS_CHIP_MAX: f32 = 150.;

struct FooterStatus {
    selector: &'static str,
    label: String,
    detail: Option<String>,
    hover: Option<&'static str>,
    mark: Mark,
    /// Live or failing work: drawn as a tinted chip with its label instead of
    /// a quiet icon, so it reads at a glance.
    loud: bool,
}

impl FooterStatus {
    fn new(selector: &'static str, label: impl Into<String>, mark: Mark) -> Self {
        Self {
            selector,
            label: label.into(),
            detail: None,
            hover: None,
            mark,
            loud: false,
        }
    }

    fn loud(mut self) -> Self {
        self.loud = true;
        self
    }

    fn detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    fn waiting(detail: impl Into<String>) -> Self {
        Self::new(
            "session-status-waiting",
            "Waiting",
            Mark {
                icon: Icon::Waiting,
                color: Theme::global().WARN,
                size: BAR_ICON,
                motion: Motion::Pulse(Duration::from_millis(2200)),
            },
        )
        .detail(detail)
        .loud()
    }
}

impl Panel {
    pub(super) fn render_egress_wait(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if !jcode_sdk::api::is_waiting_for_egress_phase(&self.connection_phase)
            || self.has_unconfirmed_stop()
        {
            return None;
        }
        let theme = Theme::global();
        Some(
            div()
                .id("egress-wait")
                .debug_selector(|| "egress-wait".into())
                .role(gpui::Role::Status)
                .flex()
                .min_w_0()
                .items_center()
                .gap_2()
                .py_1()
                .text_size(px(12.))
                .text_color(theme.composer_secondary())
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .child(self.connection_phase.clone()),
                )
                .child(
                    div()
                        .id("retry-egress")
                        .debug_selector(|| "retry-egress".into())
                        .role(gpui::Role::Button)
                        .flex_none()
                        .px_2()
                        .py_1()
                        .rounded_full()
                        .bg(theme.chip_background())
                        .hover(|el| el.bg(theme.chip_active_background()))
                        .cursor_pointer()
                        .child("Retry now")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.bridge.send(Command::RetryEgress {
                                session_id: this.session_id.clone(),
                            });
                            cx.stop_propagation();
                        })),
                )
                .into_any_element(),
        )
    }

    pub(super) fn finished_turn_outcome(&self) -> TurnOutcome {
        if let Some(outcome @ (TurnOutcome::Stopped | TurnOutcome::Error)) = self.turn_outcome {
            return outcome;
        }
        // A cancel from another client can reach this panel as a cancelled
        // tool followed by a generic TurnDone, with no explicit TurnStopped.
        // A subsequent assistant reply is still a successful final response.
        let cancelled = self
            .items
            .iter()
            .rev()
            .take_while(|item| {
                !matches!(item, Item::User(_))
                    && !item
                        .assistant_text()
                        .is_some_and(|text| !text.trim().is_empty())
            })
            .any(|item| {
                matches!(item, Item::Tool { error: Some(error), .. }
                if error == "cancelled by the user")
            });
        if cancelled {
            TurnOutcome::Stopped
        } else {
            TurnOutcome::Done
        }
    }

    fn footer_status(&self) -> FooterStatus {
        let theme = Theme::global();
        let idle = Mark::still(Icon::Idle, theme.composer_secondary(), BAR_ICON);
        let thinking = Mark::thinking(BAR_ICON);
        let error = Mark::still(Icon::Cross, theme.ERROR, BAR_ICON);
        let arrive = |icon, color| Mark {
            icon,
            color,
            size: BAR_ICON,
            motion: Motion::Arrive(Duration::from_millis(350)),
        };
        let status = self.lowercase_status();
        if self.waiting_for_gateway_slot() {
            return FooterStatus::waiting(format!("{}. Retrying automatically.", self.status));
        }
        if status.starts_with("lost:") || status == "disconnected" {
            return FooterStatus::new(
                "session-status-disconnected",
                "Disconnected",
                Mark::still(Icon::Cross, theme.WARN, BAR_ICON),
            )
            .detail(self.status.as_str())
            .loud();
        }
        if self.has_unconfirmed_stop() {
            return FooterStatus::new(
                "session-status-working",
                "Stopping",
                Mark {
                    color: theme.WARN,
                    ..thinking
                },
            )
            .loud();
        }
        if let Some(card) = &self.ask_card {
            return if card.submitting() {
                FooterStatus::new("session-status-working", "Submitting answer", thinking).loud()
            } else {
                FooterStatus::new(
                    "session-status-ask",
                    "Ask",
                    Mark {
                        icon: Icon::Ask,
                        color: theme.WARN,
                        size: BAR_ICON,
                        motion: Motion::Pulse(Duration::from_millis(1200)),
                    },
                )
                .detail("Waiting for your answer")
                .loud()
            };
        }
        if self.status == "running_tools" && self.waits_for_owner() {
            return FooterStatus::new(
                "session-status-owner",
                "Waiting for you",
                Mark {
                    icon: Icon::Ask,
                    color: theme.WARN,
                    size: BAR_ICON,
                    motion: Motion::Pulse(Duration::from_millis(1200)),
                },
            )
            .detail("Answer the card to continue")
            .loud();
        }
        if self.activity_active() {
            if self.has_live_wait_tool() {
                return FooterStatus::waiting("Waiting for background work");
            }
            return match status.as_ref() {
                "running_tools" if self.connection_phase.is_empty() => FooterStatus::new(
                    "session-status-tools",
                    "Running tool",
                    Mark {
                        icon: Icon::Tool,
                        color: theme.ACCENT,
                        size: BAR_ICON,
                        motion: Motion::Spin(Duration::from_millis(3200)),
                    },
                )
                .loud(),
                _ => {
                    let label = self.status_line();
                    let mut status =
                        FooterStatus::new("session-status-working", label, thinking).loud();
                    if matches!(status.label.as_str(), "Responding" | "Working") {
                        status.hover = Some("Thinking");
                    }
                    status
                }
            };
        }
        if self.turn_outcome != Some(TurnOutcome::Error) {
            if let Some(line) = self.await_line() {
                return FooterStatus::waiting(line);
            }
            if self.tab_dependency_waiting {
                return FooterStatus::waiting("Waiting for a dependency");
            }
        }
        match self.turn_outcome {
            Some(TurnOutcome::Done) => {
                FooterStatus::new("session-status-done", "Done", arrive(Icon::Check, theme.OK))
            }
            Some(TurnOutcome::Stopped) => FooterStatus::new(
                "session-status-stopped",
                "Stopped",
                arrive(Icon::Stop, theme.WARN),
            ),
            Some(TurnOutcome::Error) => {
                FooterStatus::new("session-status-error", "Error", error).loud()
            }
            None if matches!(status.as_ref(), "idle" | "connected" | "attached") => {
                FooterStatus::new("session-status-idle", "Idle", idle)
            }
            None if status.contains("error") || status.contains("crash") => {
                FooterStatus::new("session-status-error", "Error", error)
                    .detail(self.status.as_str())
                    .loud()
            }
            None => FooterStatus::new("session-status-other", self.status_line(), idle),
        }
    }

    /// The footer's session status. Live, waiting and failing states are a
    /// compact tinted chip (mark and short label in the state's ink); idle and
    /// settled turns keep a quiet square mark that says the rest on hover.
    pub(super) fn render_session_status(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let FooterStatus {
            selector,
            label,
            detail,
            mark,
            hover,
            loud,
        } = self.footer_status();
        let tone = mark.color;
        let icon = self.swarm_marks.retained_element("activity", mark, cx);
        let tooltip = hover.or(detail.as_deref()).unwrap_or(&label).to_owned();
        let chip_label = loud.then(|| label.clone());
        div()
            .id("composer-activity")
            .debug_selector(|| "session-status".into())
            .relative()
            .flex_none()
            .h(px(TAB_HEIGHT))
            .flex()
            .items_center()
            .role(gpui::Role::Status)
            .aria_label(label)
            .when_some(detail, |el, detail| el.aria_description(detail))
            .children(crate::fixture_control_targets::marker(
                || selector.into(),
                || Some(self.session_id.clone()),
            ))
            .tooltip(move |_, cx| {
                cx.new(|_| super::meter::MeterTooltip(tooltip.clone()))
                    .into()
            })
            .map(|el| match chip_label {
                Some(label) => el
                    .min_w_0()
                    .max_w(px(STATUS_CHIP_MAX))
                    .px(px(6.))
                    .gap(px(4.))
                    .rounded(Radius::MD)
                    .bg(Rgba { a: 0.14, ..tone })
                    .text_color(tone)
                    .text_size(TextSize::Small.px())
                    .child(
                        div()
                            .debug_selector(move || selector.into())
                            .flex_none()
                            .child(icon),
                    )
                    .child(
                        div()
                            .debug_selector(|| "session-status-label".into())
                            .min_w_0()
                            .truncate()
                            .child(label),
                    ),
                None => el
                    .w(px(TAB_HEIGHT))
                    .justify_center()
                    .child(div().debug_selector(move || selector.into()).child(icon)),
            })
            .into_any_element()
    }
}
