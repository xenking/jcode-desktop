use super::*;
use crate::components::styles::{Elevation, Radius, TextSize};
use crate::components::{Button, Divider};
use jcode_base::skill::SkillSource;
use std::path::Path;

struct PickerDetail<'a> {
    name: &'a str,
    description: String,
    kind: &'static str,
    source: Option<SkillSource>,
    path: Option<&'a Path>,
    active: Option<bool>,
}

impl PromptInput {
    fn context_detail<'a>(&'a self, row: &'a CommandSuggestion) -> Option<PickerDetail<'a>> {
        let action = row.context_action.as_ref()?;
        if let Action::Skill(name) = action {
            let metadata = self.mode_catalog.get(name);
            let mode = crate::mode_catalog::is_mode(name, metadata);
            return Some(PickerDetail {
                name,
                description: row.help.clone(),
                kind: if mode { "Mode" } else { "Skill" },
                source: metadata.and_then(|item| item.source),
                path: metadata.and_then(|item| item.path.as_deref()),
                active: Some(self.current_modes.contains(name)),
            });
        }
        let server = self.mcp_selected();
        let mut kind = "Context";
        let (source, path, description) = match action {
            Action::File(path) => (
                Some(SkillSource::Project),
                Some(path.as_path()),
                "Reference this file in the next message.",
            ),
            Action::McpServer(_) => {
                kind = "MCP server";
                (None, None, row.help.as_str())
            }
            Action::McpRun(mcp_servers::Operation::SetEnabled(_)) => {
                kind = "MCP";
                (
                    None,
                    None,
                    "Applies when a session starts in this project. Existing connections stay open.",
                )
            }
            Action::McpRun(mcp_servers::Operation::Lookup(uri)) => {
                kind = "MCP skill";
                (None, None, uri.as_str())
            }
            Action::McpRun(_) => {
                kind = "MCP";
                (
                    None,
                    None,
                    "Connect to list tools and skills. To find an unlisted skill, paste its SKILL.md URI into search.",
                )
            }
            Action::McpTool(_) => {
                kind = "MCP tool";
                (None, None, row.help.as_str())
            }
            Action::McpSkill(uri) => {
                let server = server?;
                let skill = server.skills.iter().find(|s| s.uri() == uri)?;
                let description = if skill.is_dynamic() {
                    format!(
                        "{}\n\nThis dynamic skill has no verifiable resource manifest.",
                        row.help
                    )
                } else if let Some((_, text)) =
                    server.preview.as_ref().filter(|(key, _)| key == uri)
                {
                    format!("{}\n\n{}", row.help, text)
                } else {
                    row.help.clone()
                };
                return Some(PickerDetail {
                    name: &row.value,
                    description,
                    kind: "MCP skill",
                    source: None,
                    path: None,
                    active: None,
                });
            }
            Action::McpNotice => return None,
            Action::IncludeMcpSkill { .. } => return None,
            Action::Attach => (
                Some(SkillSource::Bundled),
                None,
                "Attach images or files to the next message.",
            ),
            Action::Browse => (
                Some(SkillSource::Bundled),
                None,
                "Find files in this session's working directory.",
            ),
            Action::Mcp => {
                kind = "Servers";
                (None, None, row.help.as_str())
            }
            Action::McpBack => {
                kind = "MCP";
                (
                    None,
                    None,
                    if server.is_some() {
                        "Return to servers."
                    } else {
                        "Return to skills and context."
                    },
                )
            }
            Action::Skill(_) => return None,
        };
        Some(PickerDetail {
            name: &row.value,
            description: description.to_owned(),
            kind,
            source,
            path,
            active: None,
        })
    }

    pub(super) fn render_context_detail(
        &self,
        row: &CommandSuggestion,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Stateful<gpui::Div>> {
        let detail = self.context_detail(row)?;
        let theme = Theme::global();
        let label = |text, ink: gpui::Rgba| {
            div()
                .rounded(Radius::SM)
                .px(px(6.))
                .py(px(1.))
                .bg(ink.opacity(0.10))
                .border_1()
                .border_color(ink.opacity(0.14))
                .text_color(ink)
                .text_size(TextSize::XSmall.px())
                .child(text)
        };
        let metadata = detail
            .active
            .and_then(|_| self.mode_catalog.get(detail.name));
        let package = metadata.and_then(|item| item.package.clone());
        let action = row.context_action.clone()?;
        let pinned = detail.active == Some(true);
        let mode = detail.kind == "Mode" || pinned;
        let switch = !pinned
            && jcode_base::skill::is_workflow_mode(detail.name)
            && self
                .current_modes
                .iter()
                .any(|name| jcode_base::skill::is_workflow_mode(name));
        let server = self.mcp_selected();
        let pending = matches!(action, Action::McpRun(_) | Action::McpSkill(_)) && self.mcp_busy();
        let primary = match &action {
            _ if pending => "Loading…",
            Action::Skill(_) if pinned => "Unpin",
            Action::Skill(_) if switch => "Switch mode",
            Action::Skill(_) if mode => "Activate",
            Action::Skill(_) => "Use once",
            Action::McpBack => "Back",
            Action::McpTool(_) => "Copy name",
            Action::McpRun(mcp_servers::Operation::SetEnabled(true)) => "Enable",
            Action::McpRun(mcp_servers::Operation::SetEnabled(false)) => "Disable",
            Action::McpRun(mcp_servers::Operation::Lookup(_)) => "Find skill",
            Action::McpRun(_) => "Refresh",
            Action::McpSkill(uri) => {
                if server.is_some_and(|s| {
                    !s.enabled || s.skills.iter().any(|v| v.uri() == uri && v.is_dynamic())
                }) {
                    ""
                } else if server
                    .and_then(|s| s.preview.as_ref())
                    .is_some_and(|(key, _)| key == uri)
                {
                    "Use once"
                } else {
                    "Preview"
                }
            }
            Action::Attach | Action::File(_) => "Attach",
            _ => "Browse",
        };
        let button = |id: &'static str, title, alternate| {
            let action = action.clone();
            Button::new(id, title)
                .disabled(pending)
                .button_style(if alternate {
                    crate::components::ButtonStyle::Ghost
                } else {
                    crate::components::ButtonStyle::Accent
                })
                .debug_selector(id)
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.apply_context_action(action.clone(), alternate, window, cx);
                }))
        };
        let source = match detail.source {
            Some(SkillSource::User) => "User",
            Some(SkillSource::Project) => "Project",
            Some(SkillSource::Bundled) => "Bundled",
            None if detail.active.is_none() => server.map_or("MCP", |s| s.name.as_str()),
            None => "Unknown source",
        };
        let selector = format!("context-picker-detail-name:{}", detail.name);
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
                                .debug_selector(move || selector.clone())
                                .text_size(TextSize::Default.px())
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(detail.name.to_owned()),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap_1()
                                .child(label(detail.kind.to_owned(), theme.TEXT_DIM))
                                .when(source != detail.kind, |el| {
                                    el.child(label(source.to_owned(), theme.TEXT_DIM))
                                })
                                .children(package.map(|name| {
                                    div()
                                        .text_size(TextSize::XSmall.px())
                                        .text_color(theme.ACCENT)
                                        .child(name)
                                }))
                                .children(detail.active.map(|active| {
                                    div()
                                        .debug_selector(move || {
                                            if active {
                                                "context-picker-detail-active".into()
                                            } else {
                                                "context-picker-detail-inactive".into()
                                            }
                                        })
                                        .child(if active {
                                            label("Active".to_owned(), theme.OK)
                                        } else {
                                            label("Not active".to_owned(), theme.TEXT_DIM)
                                        })
                                })),
                        )
                        .children(metadata.and_then(|info| info.mode_phase(detail.name, theme.OK)))
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap_1()
                                .when(!primary.is_empty(), |el| {
                                    el.child(button("context-primary", primary, false))
                                })
                                .when(detail.active.is_some(), |el| {
                                    el.child(button(
                                        "context-alternate",
                                        if mode { "Use once" } else { "Pin" },
                                        true,
                                    ))
                                }),
                        )
                        .when(has_body, |card| card.child(Divider::horizontal()))
                        .when_some(
                            match &action {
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
                                .child(if detail.active.is_some() {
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
