use super::*;
use crate::components::styles::{Elevation, Radius, TextSize};
use crate::components::{Button, ButtonStyle, Divider};
use std::path::Path;

struct PickerDetail<'a> {
    name: &'a str,
    description: String,
    path: Option<&'a Path>,
    active: Option<bool>,
    primary: Option<&'static str>,
    alternate: Option<&'static str>,
}

impl PromptInput {
    fn context_detail<'a>(&'a self, row: &'a CommandSuggestion) -> Option<PickerDetail<'a>> {
        let mut detail = PickerDetail {
            name: &row.value,
            description: row.help.clone(),
            path: None,
            active: None,
            primary: None,
            alternate: None,
        };
        match row.context_action.as_ref()? {
            Action::Skill(name) => {
                let metadata = self.mode_catalog.get(name);
                let pinned = self.current_modes.contains(name);
                let mode = crate::mode_catalog::is_mode(name, metadata);
                detail.name = name;
                detail.path = metadata.and_then(|item| item.path.as_deref());
                detail.active = (mode || pinned).then_some(pinned);
                detail.primary = Some(if pinned {
                    "Unpin"
                } else if jcode_base::skill::is_workflow_mode(name)
                    && self
                        .current_modes
                        .iter()
                        .any(|name| jcode_base::skill::is_workflow_mode(name))
                {
                    "Switch mode"
                } else if mode {
                    "Activate"
                } else {
                    "Use once"
                });
                detail.alternate = Some(if mode || pinned { "Use once" } else { "Pin" });
            }
            Action::File(path) => {
                detail.path = Some(path);
                detail.description = "Reference this file in the next message.".into();
            }
            Action::McpRun(operation) => {
                detail.description = match operation {
                    mcp_servers::Operation::SetEnabled(_) => "Applies when a session starts in this project. Existing connections stay open.".into(),
                    mcp_servers::Operation::Lookup(uri) => uri.clone(),
                    _ => "Connect to list tools and skills. To find an unlisted skill, paste its SKILL.md URI into search.".into(),
                };
            }
            Action::McpSkill(uri) => {
                let server = self.mcp_selected()?;
                let skill = server.skills.iter().find(|s| s.uri() == uri)?;
                if skill.is_dynamic() {
                    detail
                        .description
                        .push_str("\n\nThis dynamic skill has no verifiable resource manifest.");
                } else if server.enabled {
                    detail.primary = Some(
                        if let Some((_, text)) =
                            server.preview.as_ref().filter(|(key, _)| key == uri)
                        {
                            detail.description.push_str("\n\n");
                            detail.description.push_str(text);
                            "Use once"
                        } else {
                            "Preview"
                        },
                    );
                }
            }
            Action::Mcp | Action::McpServer(_) | Action::McpTool(_) => {}
            Action::Attach
            | Action::Browse
            | Action::McpBack
            | Action::McpNotice
            | Action::IncludeMcpSkill { .. } => return None,
        }
        Some(detail)
    }

    pub(super) fn render_context_detail(
        &self,
        row: &CommandSuggestion,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Stateful<gpui::Div>> {
        let detail = self.context_detail(row)?;
        let theme = Theme::global();
        let action = row.context_action.as_ref()?;
        let pending = matches!(action, Action::McpSkill(_)) && self.mcp_busy();
        let button = |id: &'static str, title, alternate| {
            let action = action.clone();
            Button::new(id, if pending { "Loading…" } else { title })
                .disabled(pending)
                .button_style(if alternate {
                    ButtonStyle::Ghost
                } else {
                    ButtonStyle::Accent
                })
                .debug_selector(id)
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.apply_context_action(action.clone(), alternate, window, cx);
                }))
        };
        let selector = format!("context-picker-detail-name:{}", detail.name);
        let phase = detail
            .active
            .filter(|active| *active)
            .and_then(|_| self.mode_catalog.get(detail.name))
            .and_then(|info| info.mode_phase(detail.name, theme.OK));
        let has_body = !detail.description.is_empty() || detail.path.is_some();
        Some(
            div()
                .id(format!("context-picker-detail:{}", row.value))
                .debug_selector(|| "context-picker-detail".into())
                .w_full()
                .max_h_full()
                .overflow_y_scroll()
                .on_scroll(|_, _, cx| cx.stop_propagation())
                .rounded(Radius::LG)
                .border_1()
                .border_color(Elevation::Elevated.border(theme))
                .bg(Elevation::Elevated.bg(theme))
                .shadow(Elevation::Elevated.shadow())
                .occlude()
                .font_family(theme.FONT_UI)
                .text_color(theme.TEXT)
                .whitespace_normal()
                .child(
                    div()
                        .p_3()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .min_w_0()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(
                                    div()
                                        .debug_selector(move || selector.clone())
                                        .min_w_0()
                                        .text_size(TextSize::Default.px())
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .child(detail.name.to_owned()),
                                )
                                .children(detail.active.map(|active| {
                                    div()
                                        .debug_selector(move || {
                                            if active {
                                                "context-picker-detail-active".into()
                                            } else {
                                                "context-picker-detail-inactive".into()
                                            }
                                        })
                                        .flex_none()
                                        .text_size(TextSize::Small.px())
                                        .text_color(if active { theme.OK } else { theme.TEXT_DIM })
                                        .child(if active { "Active" } else { "Not active" })
                                })),
                        )
                        .children(phase)
                        .when_some(detail.primary, |el, primary| {
                            el.child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap_1()
                                    .child(button("context-primary", primary, false))
                                    .children(
                                        detail
                                            .alternate
                                            .map(|label| button("context-alternate", label, true)),
                                    ),
                            )
                        })
                        .when(has_body, |card| card.child(Divider::horizontal()))
                        .when_some(
                            match action {
                                Action::McpSkill(uri) => Some(uri.clone()),
                                _ => None,
                            },
                            |card, uri| {
                                card.child(
                                    div()
                                        .text_size(TextSize::XSmall.px())
                                        .text_color(theme.TEXT_FAINT)
                                        .child(uri),
                                )
                            },
                        )
                        .when(!detail.description.is_empty(), |card| {
                            card.child(
                                div()
                                    .debug_selector(|| "context-picker-detail-description".into())
                                    .text_size(TextSize::Small.px())
                                    .line_height(px(18.))
                                    .text_color(theme.TEXT_DIM)
                                    .child(detail.description),
                            )
                        })
                        .children(detail.path.map(|path| {
                            div()
                                .debug_selector(|| "context-picker-detail-path".into())
                                .flex()
                                .flex_col()
                                .gap_1()
                                .text_color(theme.TEXT_FAINT)
                                .text_size(TextSize::XSmall.px())
                                .child(if matches!(action, Action::Skill(_)) {
                                    "Skill file"
                                } else {
                                    "File"
                                })
                                .child(
                                    div()
                                        .font_family(theme.FONT_MONO)
                                        .text_color(theme.TEXT_DIM)
                                        .child(path.display().to_string()),
                                )
                        })),
                ),
        )
    }
}
