use super::*;
use crate::components::Divider;
use crate::components::styles::{Elevation, Radius, TextSize};
use jcode_base::skill::SkillSource;
use std::path::Path;

struct PickerDetail<'a> {
    name: &'a str,
    description: &'a str,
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
                description: &row.help,
                kind: if mode { "Mode" } else { "Skill" },
                source: metadata.and_then(|item| item.source),
                path: metadata.and_then(|item| item.path.as_deref()),
                active: Some(self.current_modes.contains(name)),
            });
        }
        let (source, path, description) = match action {
            Action::File(path) => (
                Some(SkillSource::Project),
                Some(path.as_path()),
                "Reference this file in the next message.",
            ),
            Action::McpServer(_) => (None, None, row.help.as_str()),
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
            Action::Mcp => (
                Some(SkillSource::Bundled),
                None,
                "Browse configured Model Context Protocol servers.",
            ),
            Action::McpBack => (
                Some(SkillSource::Bundled),
                None,
                "Return to skills and context.",
            ),
            Action::Skill(_) => return None,
        };
        Some(PickerDetail {
            name: &row.value,
            description,
            kind: "Context",
            source,
            path,
            active: None,
        })
    }

    pub(super) fn render_context_detail(
        &self,
        row: &CommandSuggestion,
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
        let source = match detail.source {
            Some(SkillSource::User) => "User",
            Some(SkillSource::Project) => "Project",
            Some(SkillSource::Bundled) => "Bundled",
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
                                .child(label(detail.kind, theme.TEXT_DIM))
                                .child(label(source, theme.TEXT_DIM))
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
                                            label("Active", theme.OK)
                                        } else {
                                            label("Not active", theme.TEXT_DIM)
                                        })
                                })),
                        )
                        .when(has_body, |card| card.child(Divider::horizontal()))
                        .when(!detail.description.is_empty(), |card| {
                            card.child(
                                div()
                                    .debug_selector(|| "context-picker-detail-description".into())
                                    .text_size(TextSize::Small.px())
                                    .line_height(px(18.))
                                    .text_color(theme.TEXT_DIM)
                                    .child(detail.description.to_owned()),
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
