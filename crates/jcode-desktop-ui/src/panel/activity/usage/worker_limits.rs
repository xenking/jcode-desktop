use super::*;
use crate::components::Tooltip;
use crate::components::styles::Radius;
use crate::input::popup::Popup;
use gpui::AnyElement;
use jcode_sdk::api::RuntimeCommand;
use serde::Deserialize;

const WRENCH: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linejoin="round"><path d="M14 3a6 6 0 0 0-3.7 7.4L3 17.7A2.35 2.35 0 0 0 6.3 21l7.3-7.3A6 6 0 0 0 21 6l-4.4 4.4-3-3L18 3a6 6 0 0 0-4 0Z"/></svg>"#;

#[derive(Deserialize, Clone, Copy)]
struct Meter {
    used: u64,
    limit: Option<u64>,
}

#[derive(Deserialize)]
struct Budget {
    tool_calls: Meter,
    requests: Meter,
    runtime_secs: Meter,
}

#[derive(Default)]
pub(super) struct WorkerLimits {
    budget: Option<Budget>,
    pub(super) focus: Option<FocusHandle>,
    pending: bool,
    error: Option<String>,
}

impl WorkerLimits {
    pub(super) fn receive(&mut self, data: &serde_json::Value, message: &str) {
        if data["extension"].as_bool() == Some(true) {
            self.pending = false;
        }
        if data["failed"] == true {
            self.error = Some(message.to_owned());
            return;
        }
        self.budget = serde_json::from_value(data["budget"].clone()).ok();
        if self.budget.is_none() {
            *self = Self::default();
        } else if !self.pending {
            self.error = None;
        }
    }
}

impl Panel {
    fn budget_request(&self, args: Vec<String>) {
        self.bridge.send(Command::RuntimeCommand {
            session_id: self.session_id.clone(),
            command: RuntimeCommand::WorkerBudget,
            args,
        });
    }

    fn toggle_limits(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(focus) = self.worker_limits.focus.clone() {
            self.dismiss(&focus, true, window, cx);
            return;
        }
        if let Some(focus) = self.composer_popover_focus(cx) {
            self.dismiss(&focus, false, window, cx);
        }
        self.close_context_usage(cx);
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        self.worker_limits.focus = Some(focus);
        self.budget_request(Vec::new());
        cx.notify();
    }

    pub(super) fn limits_trigger(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let budget = self.worker_limits.budget.as_ref()?;
        let theme = Theme::global();
        let mut color = theme.composer_secondary();
        let mut tip = Vec::new();
        for (label, meter) in [
            ("Tools", budget.tool_calls),
            ("Requests", budget.requests),
            ("Seconds", budget.runtime_secs),
        ] {
            let Some(limit) = meter.limit else { continue };
            tip.push(format!("{label} {}/{limit}", meter.used));
            if meter.used >= limit {
                color = theme.ERROR;
            } else if meter.used >= limit - limit / 5 && color != theme.ERROR {
                color = theme.WARN;
            }
        }
        if tip.is_empty() {
            return None;
        }
        let tip = tip.join(" · ");
        Some(
            chrome::bar_icon_button("worker-limits", self.worker_limits.focus.is_some())
                .relative()
                .children(crate::fixture_control_targets::marker(
                    || "worker-limits".into(),
                    || Some(self.session_id.clone()),
                ))
                .child(
                    gpui::svg()
                        .data(WRENCH)
                        .size(px(chrome::BAR_ICON))
                        .text_color(color),
                )
                .tooltip(move |_, cx| cx.new(|_| Tooltip::text(tip.clone())).into())
                .on_click(cx.listener(|this, _, window, cx| this.toggle_limits(window, cx)))
                .into_any_element(),
        )
    }

    pub(super) fn limits_popup(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let state = &self.worker_limits;
        let focus = state.focus.clone()?;
        let budget = state.budget.as_ref()?;
        let theme = Theme::global();
        let owner = cx.weak_entity();
        let mut body = div()
            .id("limits-panel")
            .debug_selector(|| "limits-panel".into())
            .track_focus(&focus)
            .key_context(crate::menu::CONTEXT)
            .w(px(332.))
            .max_w_full()
            .max_h_full()
            .overflow_y_scroll()
            .p_3()
            .flex()
            .flex_col()
            .gap_2()
            .rounded(Radius::LG)
            .border_1()
            .border_color(theme.INPUT_BORDER)
            .bg(theme.popover_background())
            .shadow_lg()
            .occlude()
            .font_family(theme.FONT_UI)
            .text_size(px(13.))
            .text_color(theme.TEXT)
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Agent limits"),
            );
        for (id, name, meter, arg, action) in [
            (
                "extend-tools",
                "Tool calls",
                budget.tool_calls,
                "tool_calls=150",
                "+150",
            ),
            (
                "extend-requests",
                "Requests",
                budget.requests,
                "requests=25",
                "+25",
            ),
            (
                "extend-time",
                "Active time",
                budget.runtime_secs,
                "runtime_secs=1800",
                "+30 min",
            ),
        ] {
            let Some(limit) = meter.limit else { continue };
            let value = if id == "extend-time" {
                let clock = |s: u64| format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60);
                format!("{} / {}", clock(meter.used), clock(limit))
            } else {
                format!("{} / {limit}", meter.used)
            };
            let button = chrome::bar_button(id, false)
                .relative()
                .children(crate::fixture_control_targets::marker(
                    || id.into(),
                    || Some(self.session_id.clone()),
                ))
                .text_color(theme.ACCENT)
                .child(action)
                .when(state.pending, |b| b.opacity(0.45))
                .when(!state.pending, |b| {
                    b.on_click(cx.listener(move |this, _, _, cx| {
                        if this.worker_limits.pending {
                            return;
                        }
                        this.worker_limits.pending = true;
                        this.worker_limits.error = None;
                        this.budget_request(vec!["extend".into(), arg.into()]);
                        cx.notify();
                    }))
                });
            body = body.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .flex_none()
                    .child(div().flex_1().child(name))
                    .child(
                        div()
                            .text_size(px(12.))
                            .when(meter.used >= limit, |el| el.text_color(theme.ERROR))
                            .child(value),
                    )
                    .child(button),
            );
        }
        if let Some(error) = &state.error {
            body = body.child(div().text_color(theme.ERROR).child(error.clone()));
        }
        Some(
            gpui::deferred(
                Popup::new(body, px(5.))
                    .at_composer_right()
                    .dismiss_outside(Some(std::rc::Rc::new(move |window, cx| {
                        let _ =
                            owner.update(cx, |panel, cx| panel.dismiss(&focus, true, window, cx));
                    }))),
            )
            .with_priority(1)
            .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jcode_sdk::ApiEvent;
    use serde_json::json;

    #[gpui::test]
    fn worker_limits_in_reopened_panels_target_only_the_attached_worker(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(crate::bind_workspace_keys);
        for id in [
            String::from("bear"),
            crate::harness::remote_session_id("paired:0123456789abcdef0123456789abcdef", "bear"),
        ] {
            let (bridge, commands) = crate::harness::spawn_recording();
            let (panel, vcx) =
                cx.add_window_view(|_, cx| Panel::new(id.clone(), None, None, bridge, cx));
            let window = vcx.update(|window, _| window.window_handle());
            vcx.simulate_window_resize(window, gpui::size(px(520.), px(800.)));
            let snapshot = |session: &str, limit| ApiEvent::RuntimeCommandResult {
                session_id: session.to_owned(),
                command: RuntimeCommand::WorkerBudget,
                data: json!({"extension":limit>850,"budget":{"tool_calls":{"used":850,"limit":limit},"requests":{"used":12,"limit":null},"runtime_secs":{"used":70,"limit":300}}}),
                message: String::new(),
            };
            panel.update(vcx, |p, cx| p.apply(&snapshot("other", 850), cx));
            vcx.run_until_parked();
            assert!(vcx.debug_bounds("worker-limits").is_none());
            panel.update(vcx, |p, cx| p.apply(&snapshot(&id, 850), cx));
            vcx.run_until_parked();
            let trigger = vcx
                .debug_bounds("worker-limits")
                .expect("exhausted worker needs a control");
            vcx.simulate_click(trigger.center(), Default::default());
            vcx.run_until_parked();
            assert!(vcx.debug_bounds("extend-requests").is_none());
            let plus = vcx
                .debug_bounds("extend-tools")
                .expect("extend exhausted calls");
            let popup = vcx.debug_bounds("limits-panel").unwrap();
            let time = vcx.debug_bounds("extend-time").unwrap();
            assert!(popup.contains(&time.center()) && popup.contains(&plus.center()));
            assert!(time.bottom() <= popup.bottom() && time.right() <= popup.right());
            vcx.simulate_click(plus.center(), Default::default());
            vcx.run_until_parked();
            vcx.simulate_click(plus.center(), Default::default());
            vcx.run_until_parked();
            let extensions: Vec<_> = commands
                .try_iter()
                .filter_map(|cmd| match cmd {
                    Command::RuntimeCommand {
                        session_id,
                        command: RuntimeCommand::WorkerBudget,
                        args,
                    } if !args.is_empty() => Some((session_id, args)),
                    _ => None,
                })
                .collect();
            assert_eq!(
                extensions,
                [(
                    id.clone(),
                    vec!["extend".to_owned(), "tool_calls=150".to_owned()]
                )]
            );
            panel.update(vcx, |p, cx| p.apply(&snapshot(&id, 1000), cx));
            vcx.run_until_parked();
            assert!(vcx.debug_bounds("extend-tools").is_some());
            vcx.simulate_keystrokes("escape");
            vcx.run_until_parked();
            assert!(vcx.debug_bounds("extend-tools").is_none());
            panel.update(vcx, |p, cx| p.set_status("connected", cx));
            vcx.run_until_parked();
            assert!(vcx.debug_bounds("worker-limits").is_none());
            panel.update(vcx, |p, cx| p.apply(&snapshot(&id, 1000), cx));
            vcx.run_until_parked();
            assert!(vcx.debug_bounds("worker-limits").is_some());
            panel.update(vcx, |p, cx| {
                p.apply(
                    &ApiEvent::RuntimeCommandResult {
                        session_id: id.clone(),
                        command: RuntimeCommand::WorkerBudget,
                        data: json!({"budget":null}),
                        message: String::new(),
                    },
                    cx,
                )
            });
            vcx.run_until_parked();
            assert!(vcx.debug_bounds("worker-limits").is_none());
        }
    }
}
