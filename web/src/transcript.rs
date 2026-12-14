use gpui::{
    AnyElement, FollowMode, ListAlignment, ListState, StyledText, div, prelude::*, px, rgb,
};
use serde::Deserialize;

use crate::prompt_background;

#[derive(Deserialize)]
pub(crate) struct HistoryMessage {
    role: String,
    content: String,
    tool: Option<Tool>,
}

#[derive(Deserialize)]
struct Tool {
    name: String,
}

#[derive(Default)]
struct Row {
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
        Self {
            kind: msg
                .tool
                .map_or(msg.role, |tool| format!("tool · {}", tool.name)),
            content: msg.content,
            id: None,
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

    fn render_row(&self, index: usize) -> AnyElement {
        let row = &self.rows[index];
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
            view.read(cx).render_row(index)
        })
        .flex_1()
        .min_h_0()
        .w_full()
    }
}
