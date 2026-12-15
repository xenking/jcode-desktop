use gpui::{Context, Div, Window, div, prelude::*, px, rgb};
use serde::Deserialize;

use crate::Remote;

#[derive(Deserialize)]
pub(super) struct Entry {
    path: String,
    is_dir: bool,
}

#[derive(Deserialize)]
#[serde(tag = "ev", rename_all = "snake_case")]
pub(super) enum View {
    DirectoryEntries {
        path: String,
        entries: Vec<Entry>,
        #[serde(default)]
        truncated: bool,
    },
    FileContent {
        path: String,
        content: String,
        truncated: bool,
        size: u64,
    },
    FileFailed {
        path: String,
    },
    #[serde(skip)]
    Loading,
}

fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(parent, _)| parent)
}

impl View {
    fn path(&self) -> &str {
        match self {
            Self::DirectoryEntries { path, .. }
            | Self::FileContent { path, .. }
            | Self::FileFailed { path } => path,
            Self::Loading => "",
        }
    }

    fn body<F>(&self, open: &impl Fn(&'static str, String) -> F) -> gpui::Stateful<Div>
    where
        F: Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
    {
        let body = div().id("file-body").flex_1().min_h_0().overflow_y_scroll();
        match self {
            Self::Loading => body.child("Loading…"),
            Self::FileFailed { .. } => {
                body.child("Cannot preview this path. Check access and file type.")
            }
            Self::DirectoryEntries {
                entries, truncated, ..
            } => body
                .when(entries.is_empty(), |el| el.child("Empty directory"))
                .children(entries.iter().enumerate().map(|(index, entry)| {
                    let path = entry.path.clone();
                    let name = path.rsplit('/').next().unwrap_or_default();
                    let command = if entry.is_dir { "directory" } else { "file" };
                    let label = if entry.is_dir {
                        format!("› {name}/")
                    } else {
                        name.to_string()
                    };
                    div()
                        .id(("entry", index))
                        .px_2()
                        .py_1()
                        .rounded_sm()
                        .cursor_pointer()
                        .hover(|el| el.bg(rgb(0x303030)))
                        .truncate()
                        .child(label)
                        .on_click(open(command, path))
                }))
                .when(*truncated, |el| el.child("Directory listing truncated")),
            Self::FileContent {
                content,
                truncated,
                size,
                ..
            } => {
                body.child(div().text_color(rgb(0xaaaaaa)).text_size(px(13.)).child(
                    if *truncated {
                        format!("Read only · Preview truncated · {size} bytes total")
                    } else {
                        format!("Read only · {size} bytes")
                    },
                ))
                .child(div().pt_2().child(content.clone()))
            }
        }
    }

    pub(super) fn render<F>(&self, open: impl Fn(&'static str, String) -> F) -> Div
    where
        F: Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
    {
        let path = self.path();
        let up = parent(path).to_owned();
        let location = if path.is_empty() {
            "Project files"
        } else {
            path
        };
        let header = div()
            .flex()
            .items_center()
            .gap_3()
            .when(!path.is_empty(), |row| {
                row.child(
                    div()
                        .id("file-up")
                        .cursor_pointer()
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .bg(rgb(0x303030))
                        .child("Up")
                        .on_click(open("directory", up)),
                )
            })
            .child(div().truncate().child(location.to_owned()));
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap_2()
            .child(header)
            .child(self.body(&open))
    }
}

impl Remote {
    pub(super) fn browse(&mut self, command: &str, path: &str, cx: &mut Context<Self>) {
        if self.command(command, path)
            && let Some(chat) = &mut self.chat
        {
            chat.files = Some(View::Loading);
            cx.notify();
        }
    }

    pub(super) fn files_button(
        &self,
        open: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        div()
            .id("browse-files")
            .cursor_pointer()
            .flex_none()
            .text_color(rgb(0xbcbcbc))
            .hover(|el| el.text_color(rgb(0xffffff)))
            .child(if open { "Chat" } else { "Files" })
            .on_click(cx.listener(move |this, _, window: &mut Window, cx| {
                if open {
                    this.command("close-file", "");
                    if let Some(chat) = &mut this.chat {
                        chat.files = None;
                    }
                    this.composer.focus.focus(window, cx);
                    cx.notify();
                } else {
                    this.browse("directory", "", cx);
                }
            }))
    }
}
