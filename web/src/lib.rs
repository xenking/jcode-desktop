//! GPUI host for a paired Harness machine. The browser adapter owns the socket.
use std::{borrow::Cow, collections::HashMap, rc::Rc};

use gpui::{AppContext, Context, Render, Window, WindowOptions, div, prelude::*, px, rgb};
use gpui_platform_web::{CanvasFontFallback, WebBackendPreference, WebPlatform};
use serde::Deserialize;
use wasm_bindgen::prelude::*;

mod composer;
#[path = "../../crates/jcode-desktop-ui/src/workspace/remotes/machine_sessions.rs"]
mod machine_sessions;
#[path = "../../crates/jcode-desktop-ui-core/src/prompt_background.rs"]
pub mod prompt_background;
#[path = "../../crates/jcode-desktop-model/src/text/field.rs"]
pub mod text_field;
mod tool;
#[path = "../../crates/jcode-desktop-ui/src/panel/transcript/tools/streaming_fields.rs"]
mod tool_streaming;
mod transcript;

use composer::{Composer, Draft};
use transcript::{HistoryMessage, Transcript};

#[derive(Deserialize)]
struct Session {
    session_id: String,
    title: Option<String>,
    working_dir: Option<String>,
}

#[derive(Deserialize)]
#[serde(tag = "ev", rename_all = "snake_case")]
enum Event {
    History {
        session_id: String,
        messages: Vec<HistoryMessage>,
        before: Option<String>,
    },
    Earlier {
        session_id: String,
        messages: Vec<HistoryMessage>,
        before: Option<String>,
    },
    PageFailed,
    PeerUserMessage {
        session_id: String,
        content: String,
    },
    MessageAccepted {
        session_id: String,
    },
    TextDelta {
        session_id: String,
        message_id: Option<String>,
        text: String,
    },
    TextReplace {
        session_id: String,
        message_id: Option<String>,
        text: String,
    },
    Tool {
        session_id: String,
        call_id: String,
        update: tool::Update,
    },
    TextDone {
        session_id: String,
    },
    TurnDone {
        session_id: String,
        success: Option<bool>,
    },
    SessionStatus {
        session_id: String,
        status: String,
    },
    Sessions {
        sessions: Vec<Session>,
    },
    Disconnected,
    AccessDenied,
    OpenFailed,
    RequestFailed,
    #[serde(other)]
    Other,
}

enum Turn {
    Idle,
    Waiting(String),
    Active,
    Cancelling,
}

struct Conversation {
    id: String,
    transcript: gpui::Entity<Transcript>,
    before: Option<String>,
    paging: bool,
    turn: Turn,
}

struct Remote {
    sessions: Vec<Session>,
    command: js_sys::Function,
    chat: Option<Conversation>,
    drafts: HashMap<String, Draft>,
    composer: Composer,
    opening: Option<String>,
    connected: bool,
    notice: Option<&'static str>,
}

impl Remote {
    fn command(&self, name: &str, value: &str) -> bool {
        self.connected
            && self
                .command
                .call2(&JsValue::NULL, &name.into(), &value.into())
                .is_ok_and(|sent| sent.is_truthy())
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(chat) = &self.chat else { return };
        if !self.connected || !matches!(chat.turn, Turn::Idle) || self.opening.is_some() {
            return;
        }
        let content = &self.composer.draft.text;
        if content.trim().is_empty() {
            return;
        }
        if self.command("send", content) {
            let Some(chat) = &mut self.chat else { return };
            chat.turn = Turn::Waiting(content.clone());
            self.notice = None;
        } else {
            self.notice = Some("Message not sent. Your draft is still here.");
        }
        self.composer.focus.focus(window, cx);
        cx.notify();
    }

    fn receive(&mut self, event: Event, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            Event::History {
                session_id,
                messages,
                before,
            } if self.opening.as_ref() == Some(&session_id) => {
                self.opening = None;
                self.connected = true;
                self.notice = None;
                if let Some(previous) = &self.chat {
                    if matches!(previous.turn, Turn::Waiting(_)) {
                        self.notice =
                            Some("Delivery was not confirmed. Check history before sending again.");
                    }
                } else {
                    let draft = self.drafts.remove(&session_id).unwrap_or_default();
                    self.composer.replace_draft(draft, window);
                }
                self.chat = Some(Conversation {
                    id: session_id,
                    transcript: cx.new(|_| Transcript::new(messages)),
                    before,
                    paging: false,
                    turn: Turn::Idle,
                });
                self.composer.focus.focus(window, cx);
            }
            Event::Sessions { sessions } => {
                self.sessions = sessions;
                self.connected = true;
                self.notice = None;
                let selected = self
                    .chat
                    .as_ref()
                    .map(|chat| chat.id.clone())
                    .or_else(|| self.opening.take());
                if let Some(id) = selected {
                    if self.command("open", &id) {
                        self.opening = Some(id);
                        self.notice = Some("Restoring conversation…");
                    } else {
                        self.connected = false;
                    }
                }
            }
            Event::OpenFailed => {
                self.opening = None;
                if let Some(chat) = self.chat.take() {
                    let draft = self.composer.replace_draft(Draft::default(), window);
                    self.drafts.insert(chat.id, draft);
                    window.blur(cx);
                }
                self.notice = Some("Could not open the session. Your draft stays in this tab.");
            }
            Event::Disconnected => {
                self.connected = false;
                self.notice = Some("Connection lost. Reconnecting…");
            }
            Event::AccessDenied => {
                self.connected = false;
                self.notice = Some("Access denied. Copy your draft and reload to sign in again.");
            }
            Event::Other => return,
            event => {
                let Some(chat) = &mut self.chat else { return };
                match event {
                    Event::Earlier {
                        session_id,
                        messages,
                        before,
                    } if session_id == chat.id => {
                        chat.transcript.update(cx, |transcript, cx| {
                            transcript.prepend(messages);
                            cx.notify();
                        });
                        chat.before = before;
                        chat.paging = false;
                        self.notice = None;
                    }
                    Event::PageFailed => {
                        chat.paging = false;
                        self.notice = Some(
                            "Could not load earlier messages. Try again or reopen this session.",
                        );
                    }
                    Event::MessageAccepted { session_id } if session_id == chat.id => {
                        if let Turn::Waiting(sent) = std::mem::replace(&mut chat.turn, Turn::Active)
                        {
                            if self.composer.draft.text == sent {
                                self.composer.replace_draft(Draft::default(), window);
                            }
                            chat.transcript.update(cx, |transcript, cx| {
                                transcript.accept(sent);
                                cx.notify();
                            });
                        }
                    }
                    Event::PeerUserMessage {
                        session_id,
                        content,
                    } if session_id == chat.id => {
                        chat.transcript.update(cx, |transcript, cx| {
                            transcript.append("user", content);
                            cx.notify();
                        });
                    }
                    Event::TextDelta {
                        session_id,
                        message_id,
                        text,
                    } if session_id == chat.id => {
                        chat.transcript.update(cx, |transcript, cx| {
                            transcript.stream(message_id, text, false);
                            cx.notify();
                        });
                    }
                    Event::TextReplace {
                        session_id,
                        message_id,
                        text,
                    } if session_id == chat.id => {
                        chat.transcript.update(cx, |transcript, cx| {
                            transcript.stream(message_id, text, true);
                            cx.notify();
                        });
                    }
                    Event::Tool {
                        session_id,
                        call_id,
                        update,
                    } if session_id == chat.id => {
                        chat.transcript.update(cx, |transcript, cx| {
                            transcript.tool(call_id, update);
                            cx.notify();
                        });
                    }
                    Event::TextDone { session_id } if session_id == chat.id => chat
                        .transcript
                        .update(cx, |transcript, _| transcript.end_message()),
                    Event::SessionStatus { session_id, status } if session_id == chat.id => {
                        match status.as_str() {
                            "generating" | "tool_running" if matches!(chat.turn, Turn::Idle) => {
                                chat.turn = Turn::Active
                            }
                            "idle" if matches!(chat.turn, Turn::Active | Turn::Cancelling) => {
                                chat.turn = Turn::Idle
                            }
                            _ => return,
                        }
                    }
                    Event::TurnDone {
                        session_id,
                        success,
                    } if session_id == chat.id => {
                        chat.transcript.update(cx, |transcript, cx| {
                            transcript.finish_turn();
                            cx.notify();
                        });
                        chat.turn = Turn::Idle;
                        self.notice = (success == Some(false)).then_some("The turn stopped.");
                    }
                    Event::RequestFailed => {
                        if matches!(chat.turn, Turn::Cancelling) {
                            chat.turn = Turn::Active;
                            self.notice = Some("Could not stop this turn.");
                        } else {
                            chat.turn = Turn::Idle;
                            self.notice = Some("The server rejected the message.");
                        }
                    }
                    _ => return,
                }
            }
        }
        cx.notify();
    }

    fn catalog(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let colors = machine_sessions::Colors {
            text: rgb(0xa3a3a3),
            error: rgb(0xf28b8b),
            background: rgb(0x1c1c1c),
            hover: rgb(0x2f2f2f),
        };
        div()
            .id("sessions")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .child(machine_sessions::sessions(
                Some(Ok(self.sessions.as_slice())),
                colors,
                |s| (s.title.as_deref(), s.working_dir.as_deref()),
                |session| {
                    let id = session.session_id.clone();
                    cx.listener(move |this, _, _, cx| {
                        if this.opening.is_some() || this.chat.is_some() {
                            return;
                        }
                        if this.command("open", &id) {
                            this.opening = Some(id.clone());
                            this.notice = None;
                            cx.notify();
                        }
                    })
                },
            ))
    }
}

impl Render for Remote {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut root = div()
            .size_full()
            .flex()
            .flex_col()
            .font_family("IBM Plex Sans")
            .text_size(px(15.))
            .line_height(px(21.))
            .text_color(rgb(0xd6d6d6))
            .bg(rgb(0x1a1a1a))
            .p_4()
            .gap_3();
        let Some(chat) = self.chat.as_ref() else {
            return root
                .child("Sessions on this machine")
                .when_some(self.notice, |root, notice| {
                    root.child(div().text_color(rgb(0xf28b8b)).child(notice))
                })
                .child(self.catalog(cx));
        };
        let title = self
            .sessions
            .iter()
            .find(|s| s.session_id == chat.id)
            .and_then(|s| s.title.as_ref().or(s.working_dir.as_ref()))
            .cloned()
            .unwrap_or_else(|| "Untitled session".into());
        let label = match chat.turn {
            Turn::Waiting(_) => "Sending…",
            Turn::Active => "Stop",
            Turn::Cancelling => "Stopping…",
            Turn::Idle => "Send",
        };
        let can_act = self.connected
            && self.opening.is_none()
            && (matches!(chat.turn, Turn::Active)
                || (matches!(chat.turn, Turn::Idle)
                    && !self.composer.draft.text.trim().is_empty()));
        let back = div()
            .id("back")
            .cursor_pointer()
            .text_color(rgb(0xa3a3a3))
            .hover(|el| el.text_color(rgb(0xffffff)))
            .child("‹ Sessions")
            .on_click(cx.listener(|this, _, window, cx| {
                if !this.connected || this.opening.is_some() {
                    return;
                }
                if this
                    .chat
                    .as_ref()
                    .is_some_and(|c| !matches!(c.turn, Turn::Idle))
                {
                    this.notice = Some("Wait for the turn to finish or stop it first.");
                } else if let Some(chat) = this.chat.take() {
                    let draft = this.composer.replace_draft(Draft::default(), window);
                    if !draft.text.is_empty() {
                        this.drafts.insert(chat.id, draft);
                    }
                    this.command("back", "");
                    this.notice = None;
                    window.blur(cx);
                }
                cx.notify();
            }));
        let action = div()
            .id("submit")
            .px_3()
            .py_2()
            .rounded_md()
            .bg(rgb(if can_act { 0xd6d6d6 } else { 0x343434 }))
            .text_color(rgb(if can_act { 0x1a1a1a } else { 0x909090 }))
            .child(label)
            .when(can_act, |el| {
                el.cursor_pointer()
                    .on_click(cx.listener(|this, _, window, cx| {
                        if this
                            .chat
                            .as_ref()
                            .is_some_and(|c| matches!(c.turn, Turn::Active))
                        {
                            if this.command("stop", "")
                                && let Some(chat) = &mut this.chat
                            {
                                chat.turn = Turn::Cancelling;
                                cx.notify();
                            }
                        } else {
                            this.submit(window, cx);
                        }
                    }))
            });
        let header = div()
            .flex()
            .gap_4()
            .pr(px(180.))
            .child(back)
            .when_some(chat.before.clone(), |header, before| {
                header.child(
                    div()
                        .id("earlier")
                        .flex_none()
                        .text_color(rgb(0xbcbcbc))
                        .child(if chat.paging {
                            "Loading…"
                        } else {
                            "Earlier messages"
                        })
                        .when(!chat.paging && self.connected, |el| {
                            el.cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if this.command("earlier", &before)
                                        && let Some(chat) = &mut this.chat
                                    {
                                        chat.paging = true;
                                        cx.notify();
                                    }
                                }))
                        }),
                )
            })
            .child(div().truncate().child(title));
        root = root.child(header).child(chat.transcript.clone());
        if let Some(notice) = self.notice {
            root = root.child(div().text_color(rgb(0xf28b8b)).child(notice));
        }
        root.child(
            div()
                .flex()
                .w_full()
                .gap_2()
                .items_end()
                .child(self.render_composer(window, cx))
                .child(action),
        )
    }
}

#[wasm_bindgen]
pub fn mount(
    frame: &str,
    font: Vec<u8>,
    command: js_sys::Function,
    ready: js_sys::Function,
) -> Result<(), JsError> {
    #[derive(Deserialize)]
    struct Sessions {
        sessions: Vec<Session>,
    }
    let Sessions { sessions } = serde_json::from_str(frame)?;
    console_error_panic_hook::set_once();
    gpui_platform_web::init_logging();
    let platform = WebPlatform::new_with_backend_and_font_fallback(
        false,
        WebBackendPreference::Auto,
        CanvasFontFallback::EmojiAndCjk,
    );
    gpui::Application::with_platform(Rc::new(platform)).run(move |cx| {
        cx.text_system()
            .add_fonts(vec![Cow::Owned(font)])
            .expect("load the Desktop UI font");
        let handle = cx.open_window(WindowOptions::default(), move |_, cx| {
            cx.new(|cx| Remote {
                sessions,
                command,
                chat: None,
                drafts: HashMap::new(),
                opening: None,
                composer: Composer::new(cx),
                connected: true,
                notice: None,
            })
        });
        cx.spawn(async move |cx| {
            let Ok(handle) = handle.await else {
                let _ = ready.call1(&JsValue::NULL, &JsValue::NULL);
                return;
            };
            let mut app = cx.clone();
            let receive =
                Closure::<dyn FnMut(String) -> Result<(), JsError>>::new(move |frame: String| {
                    let event = serde_json::from_str(&frame)
                        .map_err(|_| JsError::new("Invalid Harness event"))?;
                    handle
                        .update(&mut app, |view, window, cx| view.receive(event, window, cx))
                        .map_err(|_| JsError::new("Window closed"))
                })
                .into_js_value();
            let _ = ready.call1(&JsValue::NULL, &receive);
        })
        .detach();
        cx.activate(true);
    });
    Ok(())
}
