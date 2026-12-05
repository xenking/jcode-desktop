use super::*;
use crate::components::{Pill, PillVariant, Tooltip};

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Sort {
    #[default]
    Recent,
    AgentActivity,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum OriginFilter {
    #[default]
    All,
    Mine,
    Agents,
}

impl OriginFilter {
    pub(super) fn matches(self, session: &jcode_sdk::SessionInfo) -> bool {
        match self {
            Self::All => true,
            Self::Mine => !session.is_agent_started(),
            Self::Agents => session.is_agent_started(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(default)]
pub(super) struct Preferences {
    pub(super) sort: Sort,
    pub(super) origin: OriginFilter,
}

fn pill(id: &'static str, label: &'static str, tooltip: &'static str, selected: bool) -> Pill {
    Pill::unlabeled(
        PillVariant::Ghost,
        gpui::SharedString::from(format!("resume-{id}")),
        label,
    )
    .selected(selected)
    .tab_index(3)
    .relative()
    .debug_selector(format!("resume-{id}"))
    .children(crate::fixture_control_targets::marker(
        || format!("resume-{id}"),
        || None,
    ))
    .min_w_0()
    .flex_shrink(1.0)
    .gap_0()
    .px_1()
    .h(px(22.0))
    .tooltip(Tooltip::text(tooltip))
    .child(
        div()
            .min_w_0()
            .truncate()
            .debug_selector(move || {
                if selected {
                    format!("resume-{id}-selected")
                } else {
                    format!("resume-{id}-label")
                }
            })
            .child(label),
    )
}

pub(super) fn agent_badge() -> gpui::Div {
    div()
        .flex_none()
        .text_size(px(10.0))
        .text_color(Theme::global().TEXT_DIM)
        .whitespace_nowrap()
        .child("Agent")
}

impl Workspace {
    pub(super) fn session_catalog_controls(&self, cx: &Context<Self>) -> gpui::Div {
        let theme = Theme::global();
        let selected = self.session_catalog;
        div()
            .debug_selector(|| "resume-session-catalog-controls".into())
            .flex_none()
            .min_w_0()
            .flex()
            .items_center()
            .gap_2()
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .min_w_0()
                    .rounded_full()
                    .bg(theme.PANEL_BG)
                    .children(
                        [
                            (Sort::Recent, "sort-recent", "Recent", "Use the usual order"),
                            (
                                Sort::AgentActivity,
                                "sort-agent-activity",
                                "Agent activity",
                                "Latest assistant reply first",
                            ),
                        ]
                        .map(|(value, id, label, tooltip)| {
                            pill(id, label, tooltip, selected.sort == value).on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.session_catalog.sort = value;
                                    cx.notify();
                                },
                            ))
                        }),
                    ),
            )
            .child(
                div()
                    .flex()
                    .min_w_0()
                    .rounded_full()
                    .bg(theme.PANEL_BG)
                    .children(
                        [
                            (
                                OriginFilter::All,
                                "origin-all",
                                "All",
                                "Show all session origins",
                            ),
                            (
                                OriginFilter::Mine,
                                "origin-mine",
                                "Mine",
                                "Show user-started sessions",
                            ),
                            (
                                OriginFilter::Agents,
                                "origin-agents",
                                "Agents",
                                "Show agent-started sessions",
                            ),
                        ]
                        .map(|(value, id, label, tooltip)| {
                            pill(id, label, tooltip, selected.origin == value).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    this.session_catalog.origin = value;
                                    cx.notify();
                                }),
                            )
                        }),
                    ),
            )
    }
}
