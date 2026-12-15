use crate::{Draft, Remote, Session, Turn, machine_sessions};
use gpui::{Context, Div, Render, Window, div, prelude::*, px, rgb};

impl Remote {
    pub(super) fn update_catalog(&mut self, mut sessions: Vec<Session>) {
        // The daemon doesn't persist a fresh session until its first message.
        for row in self.sessions.drain(..) {
            let local = self
                .chat
                .as_ref()
                .is_some_and(|chat| chat.id == row.session_id)
                || self.drafts.contains_key(&row.session_id);
            if local && !sessions.iter().any(|s| s.session_id == row.session_id) {
                sessions.push(row);
            }
        }
        self.sessions = sessions;
    }

    pub(super) fn leave(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.connected || self.creating || self.opening.is_some() {
            return false;
        }
        if self
            .chat
            .as_ref()
            .is_some_and(|c| !matches!(c.turn, Turn::Idle))
        {
            self.notice = Some("Wait for the turn to finish or stop it first.");
            return false;
        }
        if self.voice.busy() {
            self.command("discard", "");
            self.voice = crate::Voice::Ready;
        }
        if let Some(chat) = self.chat.take() {
            let draft = self.composer.replace_draft(Draft::default(), window);
            if !draft.text.is_empty() {
                self.drafts.insert(chat.id, draft);
            }
            window.blur(cx);
        }
        self.notice = None;
        true
    }

    fn select(&mut self, action: &str, value: &str, window: &mut Window, cx: &mut Context<Self>) {
        if action == "open" && self.chat.as_ref().is_some_and(|c| c.id == value) {
            return;
        }
        if self.leave(window, cx) {
            if self.command(action, value) {
                if action == "new" {
                    self.creating = true;
                } else {
                    self.opening = Some(value.to_owned());
                }
            } else {
                self.notice = Some("Could not open the session.");
            }
        }
        cx.notify();
    }

    fn project(
        &self,
        number: usize,
        path: &str,
        sessions: &[&Session],
        cx: &mut Context<Self>,
    ) -> Div {
        let title = if path.is_empty() {
            "Other sessions"
        } else {
            path.trim_end_matches(['/', '\\'])
                .rsplit(['/', '\\'])
                .next()
                .filter(|s| !s.is_empty())
                .unwrap_or(path)
        };
        let folded = self.collapsed.contains(path);
        let key = path.to_owned();
        let directory = path.to_owned();
        let header = div()
            .flex()
            .gap_1()
            .items_center()
            .child(
                div()
                    .id(("project", number))
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .cursor_pointer()
                    .text_color(rgb(0xbfbfbf))
                    .child(format!("{} {title}", if folded { "+" } else { "−" }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.collapsed.remove(&key) {
                            this.collapsed.insert(key.clone());
                        }
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .id(("new-in", number))
                    .px_2()
                    .rounded_md()
                    .cursor_pointer()
                    .hover(|el| el.bg(rgb(0x353535)))
                    .child("+")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.select("new", &directory, window, cx)
                    })),
            );
        let mut section = div().flex().flex_col().gap_1().child(header);
        if !folded {
            let colors = machine_sessions::Colors {
                text: rgb(0xc3c3c3),
                error: rgb(0xf28b8b),
                background: rgb(0x202020),
                hover: rgb(0x313131),
            };
            let labels: Vec<_> = sessions
                .iter()
                .map(|s| {
                    let title = s.label();
                    let label = if self.chat.as_ref().is_some_and(|c| c.id == s.session_id) {
                        format!("› {title}")
                    } else if self.drafts.contains_key(&s.session_id) {
                        format!("Draft · {title}")
                    } else {
                        title
                    };
                    (s.session_id.clone(), label)
                })
                .collect();
            section = section.child(machine_sessions::sessions(
                Some(Ok(labels.as_slice())),
                colors,
                |(_, label)| (Some(label.as_str()), None),
                |(id, _)| {
                    let id = id.clone();
                    cx.listener(move |this, _, window, cx| this.select("open", &id, window, cx))
                },
            ));
        }
        section
    }

    fn sidebar(&self, cx: &mut Context<Self>) -> Div {
        let mut projects = Vec::<(&str, Vec<&Session>)>::new();
        for session in &self.sessions {
            let path = session.working_dir.as_deref().unwrap_or_default();
            if let Some((_, rows)) = projects.iter_mut().find(|(dir, _)| *dir == path) {
                rows.push(session);
            } else {
                projects.push((path, vec![session]));
            }
        }
        let toolbar = div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .id("new-session")
                    .flex_1()
                    .cursor_pointer()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .bg(rgb(0x303030))
                    .hover(|el| el.bg(rgb(0x393939)))
                    .child("+ New session")
                    .on_click(
                        cx.listener(|this, _, window, cx| this.select("new", "", window, cx)),
                    ),
            )
            .child(
                div()
                    .id("refresh")
                    .cursor_pointer()
                    .text_color(rgb(0xaaaaaa))
                    .child("Refresh")
                    .on_click(cx.listener(|this, _, _, _| {
                        this.command("refresh", "");
                    })),
            );
        div()
            .h_full()
            .w(px(248.))
            .flex_none()
            .p_3()
            .flex()
            .flex_col()
            .gap_3()
            .bg(rgb(0x202020))
            .child(toolbar)
            .child(
                div()
                    .id("sessions")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .children(
                        projects
                            .iter()
                            .enumerate()
                            .map(|(ix, (dir, rows))| self.project(ix, dir, rows, cx)),
                    ),
            )
    }
}

impl Render for Remote {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let narrow = window.viewport_size().width < px(720.);
        let show = !narrow || self.chat.is_none();
        div()
            .size_full()
            .flex()
            .font_family("IBM Plex Sans")
            .text_size(px(15.))
            .line_height(px(21.))
            .text_color(rgb(0xd6d6d6))
            .bg(rgb(0x1a1a1a))
            .when(show, |row| {
                row.child(self.sidebar(cx).when(narrow, |sidebar| sidebar.w_full()))
            })
            .when(!narrow || self.chat.is_some(), |row| {
                row.child(self.conversation(window, cx))
            })
    }
}
