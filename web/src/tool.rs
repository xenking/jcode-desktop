use gpui::{AnyElement, App, div, prelude::*, px, rgb};
use serde::Deserialize;

use crate::tool_streaming;

#[derive(Deserialize)]
pub(crate) struct SavedTool {
    id: String,
    name: String,
    #[serde(default)]
    input: serde_json::Value,
    #[serde(default)]
    is_error: bool,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum Update {
    Start {
        name: String,
    },
    InputDelta {
        delta: String,
    },
    Exec {
        name: String,
    },
    OutputDelta {
        delta: String,
    },
    Done {
        name: String,
        output: String,
        error: Option<String>,
    },
}

enum Phase {
    Preparing,
    Running,
    Done,
    Failed,
    Stopped,
}

pub(crate) struct Tool {
    id: String,
    name: String,
    input: String,
    output: String,
    phase: Phase,
    expanded: bool,
}

impl Tool {
    pub fn saved(tool: SavedTool, output: String) -> Self {
        Self {
            id: tool.id,
            name: tool.name,
            input: if tool.input.is_null() {
                String::new()
            } else {
                tool.input.to_string()
            },
            output,
            phase: if tool.is_error {
                Phase::Failed
            } else {
                Phase::Done
            },
            expanded: false,
        }
    }

    pub fn pending(id: String) -> Self {
        Self {
            id,
            name: String::new(),
            input: String::new(),
            output: String::new(),
            phase: Phase::Preparing,
            expanded: false,
        }
    }

    pub fn matches(&self, id: &str) -> bool {
        (id.is_empty() || self.id == id) && matches!(self.phase, Phase::Preparing | Phase::Running)
    }

    pub fn advance(&mut self, event: Update) {
        match event {
            Update::Start { name } => self.name = name,
            Update::InputDelta { delta } => self.input.push_str(&delta),
            Update::Exec { name } => {
                self.name = name;
                self.phase = Phase::Running;
            }
            Update::OutputDelta { delta } => self.output.push_str(&delta),
            Update::Done {
                name,
                output,
                error,
            } => {
                self.name = name;
                self.output.push_str(&output);
                self.phase = if let Some(error) = error {
                    if !self.output.contains(&error) {
                        if !self.output.is_empty() {
                            self.output.push('\n');
                        }
                        self.output.push_str(&error);
                    }
                    Phase::Failed
                } else {
                    Phase::Done
                };
            }
        }
    }

    pub fn stop(&mut self) {
        if self.matches("") {
            self.phase = Phase::Stopped;
        }
    }

    pub fn toggle(&mut self) {
        self.expanded = !self.expanded;
    }

    pub fn render(
        &self,
        index: usize,
        toggle: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut App) + 'static,
    ) -> AnyElement {
        let (label, color) = match self.phase {
            Phase::Preparing => ("Preparing", 0xc4c4c4),
            Phase::Running => ("Running", 0xaecdf8),
            Phase::Done => ("Done", 0x9fc5a9),
            Phase::Failed => ("Failed", 0xf28b8b),
            Phase::Stopped => ("Stopped", 0xc4c4c4),
        };
        let summary = tool_streaming::summary(&self.input).unwrap_or_default();
        let header = div()
            .id(("tool", index))
            .flex()
            .items_center()
            .gap_2()
            .cursor_pointer()
            .hover(|el| el.bg(rgb(0x303030)))
            .child(if self.expanded { "−" } else { "+" })
            .child(self.name.clone())
            .child(
                div()
                    .flex_1()
                    .truncate()
                    .text_color(rgb(0xb5b5b5))
                    .child(summary),
            )
            .child(div().text_color(rgb(color)).child(label))
            .on_click(toggle);

        let mut card = div()
            .w_full()
            .rounded_md()
            .bg(rgb(0x232323))
            .px_3()
            .py_2()
            .flex()
            .flex_col()
            .gap_1()
            .text_size(px(14.))
            .line_height(px(20.))
            .child(header);
        if self.expanded {
            let mut body = div()
                .id(("tool-body", index))
                .max_h(px(320.))
                .overflow_y_scroll();
            if !self.input.is_empty() {
                body = body.child(div().text_color(rgb(0xa8a8a8)).child(self.input.clone()));
            }
            card = card.child(body.child(self.output.clone()));
        } else if let Some(line) = self.output.lines().find(|line| !line.trim().is_empty()) {
            card = card.child(
                div()
                    .truncate()
                    .text_color(rgb(0xbebebe))
                    .child(line.chars().take(200).collect::<String>()),
            );
        }
        div().w_full().px_3().py_1().child(card).into_any_element()
    }
}
