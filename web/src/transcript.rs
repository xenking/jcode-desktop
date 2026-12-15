use gpui::{
    AnyElement, FollowMode, ListAlignment, ListState, StyledText, div, prelude::*, px, rgb,
};
use serde::Deserialize;

use crate::{
    prompt_background,
    tool::{SavedTool, Tool, Update},
};

#[derive(Deserialize)]
pub(crate) struct HistoryMessage {
    role: String,
    content: String,
    tool: Option<SavedTool>,
}

#[derive(Default)]
struct Row {
    tool: Option<Tool>,
    kind: String,
    id: Option<String>,
    content: String,
}

pub(crate) struct Transcript {
    rows: Vec<Row>,
    list: ListState,
    current: Option<usize>,
}

impl From<HistoryMessage> for Row {
    fn from(msg: HistoryMessage) -> Self {
        if let Some(tool) = msg.tool {
            Self {
                tool: Some(Tool::saved(tool, msg.content)),
                ..Default::default()
            }
        } else {
            Self {
                kind: msg.role,
                content: msg.content,
                ..Default::default()
            }
        }
    }
}

impl Transcript {
    pub fn new(messages: Vec<HistoryMessage>) -> Self {
        let rows = messages.into_iter().map(Row::from).collect::<Vec<_>>();
        let list = ListState::new(rows.len(), ListAlignment::Bottom, px(250.));
        list.set_follow_mode(FollowMode::Tail);
        Self {
            rows,
            list,
            current: None,
        }
    }

    pub fn prepend(&mut self, messages: Vec<HistoryMessage>) {
        let count = messages.len();
        self.rows.splice(..0, messages.into_iter().map(Row::from));
        self.current = self.current.map(|index| index + count);
        self.list.splice(0..0, count);
        self.list.scroll_to_reveal_item(count.saturating_sub(1));
    }

    pub fn accept(&mut self, text: String) {
        self.append("user", text);
        self.list.scroll_to_end();
    }

    pub fn append(&mut self, kind: &str, text: String) {
        self.current = None;
        let index = self.rows.len();
        self.rows.push(Row {
            kind: kind.to_owned(),
            content: text,
            ..Default::default()
        });
        self.list.splice(index..index, 1);
    }

    pub fn stream(&mut self, id: Option<String>, text: String, replace: bool) {
        let index = match &id {
            Some(key) => self.rows.iter().rposition(|r| r.id.as_ref() == Some(key)),
            None => self.current,
        };
        if let Some(index) = index {
            if replace {
                self.rows[index].content = text;
            } else {
                self.rows[index].content.push_str(&text);
            }
            self.list.remeasure_items(index..index + 1);
            self.current = Some(index);
        } else if !text.is_empty() {
            self.append("assistant", text);
            let index = self.rows.len() - 1;
            self.rows[index].id = id;
            self.current = Some(index);
        }
    }

    pub fn end_message(&mut self) {
        self.current = None;
    }

    pub fn tool(&mut self, id: String, update: Update) {
        let index = self
            .rows
            .iter()
            .rposition(|r| r.tool.as_ref().is_some_and(|t| t.matches(&id)));
        let index = index.unwrap_or_else(|| {
            self.current = None;
            let index = self.rows.len();
            self.rows.push(Row {
                tool: Some(Tool::pending(id)),
                ..Default::default()
            });
            self.list.splice(index..index, 1);
            index
        });
        if let Some(tool) = &mut self.rows[index].tool {
            tool.advance(update);
            self.list.remeasure_items(index..index + 1);
        }
    }

    pub fn finish_turn(&mut self) {
        self.end_message();
        for tool in self.rows.iter_mut().filter_map(|r| r.tool.as_mut()) {
            tool.stop();
        }
    }

    fn render_row(&self, index: usize, entity: gpui::Entity<Self>) -> AnyElement {
        let row = &self.rows[index];
        if let Some(tool) = &row.tool {
            return tool.render(index, move |_, _, cx| {
                entity.update(cx, |this, cx| {
                    if let Some(tool) = this.rows.get_mut(index).and_then(|row| row.tool.as_mut()) {
                        tool.toggle();
                        this.list.remeasure_items(index..index + 1);
                        cx.notify();
                    }
                });
            });
        }
        let text = StyledText::new(row.content.clone());
        let layout = text.layout().clone();
        let body = match row.kind.as_str() {
            "user" => prompt_background::wrap(text.into_any_element(), layout, rgb(0x303030)),
            "assistant" => text.into_any_element(),
            _ => div()
                .text_color(rgb(0xa3a3a3))
                .child(row.kind.clone())
                .child(prompt_background::wrap_block(
                    text.into_any_element(),
                    rgb(0x212121),
                ))
                .into_any_element(),
        };
        div().w_full().px_3().py_2().child(body).into_any_element()
    }
}

impl gpui::Render for Transcript {
    fn render(&mut self, _: &mut gpui::Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        gpui::list(self.list.clone(), move |index, _, cx| {
            view.read(cx).render_row(index, view.clone())
        })
        .flex_1()
        .min_h_0()
        .w_full()
    }
}
