//! Browser entry point for the paired machine session list.
use std::borrow::Cow;

use gpui::{AppContext, Context, Render, Window, WindowOptions, div, prelude::*, rgb};
use serde::Deserialize;
use wasm_bindgen::prelude::*;

#[path = "../../crates/jcode-desktop-ui/src/workspace/remotes/machine_sessions.rs"]
mod machine_sessions;

#[derive(Deserialize)]
struct Session {
    session_id: String,
    title: Option<String>,
    working_dir: Option<String>,
}

struct Catalog {
    sessions: Vec<Session>,
    open: js_sys::Function,
}

impl Render for Catalog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = machine_sessions::Colors {
            text: rgb(0xa3a3a3),
            error: rgb(0xf28b8b),
            background: rgb(0x1c1c1c),
            hover: rgb(0x2f2f2f),
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .font_family("IBM Plex Sans")
            .text_color(rgb(0xd6d6d6))
            .bg(rgb(0x1a1a1a))
            .p_4()
            .gap_3()
            .child("Sessions on this machine")
            .child(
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
                            cx.listener(move |this, _, _, _| {
                                let _ = this.open.call1(&JsValue::NULL, &JsValue::from_str(&id));
                            })
                        },
                    )),
            )
    }
}

#[wasm_bindgen]
pub fn mount(frame: &str, font: Vec<u8>, open: js_sys::Function) -> Result<(), JsError> {
    #[derive(Deserialize)]
    struct Sessions {
        sessions: Vec<Session>,
    }
    let Sessions { sessions } = serde_json::from_str(frame)?;
    gpui_platform::web_init();
    gpui_platform::single_threaded_web().run(move |cx| {
        cx.text_system()
            .add_fonts(vec![Cow::Owned(font)])
            .expect("load the Desktop UI font");
        cx.open_window(WindowOptions::default(), move |_, cx| {
            cx.new(|_| Catalog { sessions, open })
        })
        .detach_and_log_err(cx);
        cx.activate(true);
    });
    Ok(())
}
