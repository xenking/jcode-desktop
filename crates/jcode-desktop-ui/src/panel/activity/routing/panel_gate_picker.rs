use super::*;
use crate::components::{Button, ButtonStyle};
use gpui::AnyElement;
use jcode_sdk::RoutingGateChoice;
use jcode_session_types::routing_gate::GateKey;

pub(super) struct GatePicker {
    search: Option<Entity<PromptInput>>,
    selected: Option<usize>,
    trigger: FocusHandle,
    confirm: FocusHandle,
}

impl GatePicker {
    pub(super) fn new(cx: &mut App) -> Self {
        Self {
            search: None,
            selected: None,
            trigger: cx.focus_handle(),
            confirm: cx.focus_handle(),
        }
    }

    pub(super) fn clear(&mut self) {
        self.search = None;
        self.selected = None;
    }

    pub(super) fn is_open(&self) -> bool {
        self.search.is_some()
    }

    pub(super) fn confirm_has_focus(&self, window: &Window) -> bool {
        self.confirm.is_focused(window)
    }

    pub(super) fn overlay(&self) -> Option<AnyElement> {
        Some(
            div()
                .debug_selector(|| "routing-gate-model-picker".into())
                .occlude()
                .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
                .child(self.search.as_ref()?.clone())
                .into_any_element(),
        )
    }
}

impl Panel {
    fn open_gate_model_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(gate) = self.routing_gate.as_ref() else {
            return;
        };
        let view = gate.view();
        if view.submitting || gate.selectable_models().next().is_none() {
            return;
        }
        if self.gate_picker.search.take().is_some() {
            window.focus(&self.gate_picker.trigger, cx);
            cx.notify();
            return;
        }
        let gate_id = view.gate_id.to_owned();
        let revision = view.options_revision;
        let select = cx.weak_entity();
        let escape = cx.weak_entity();
        let outside = cx.weak_entity();
        let search = cx.new(|cx| {
            let mut input =
                PromptInput::new(cx, "Select a model...", move |command, _, window, cx| {
                    let Some(route_id) = command
                        .strip_prefix("/model ")
                        .and_then(|id| id.parse().ok())
                    else {
                        return;
                    };
                    let _ = select.update(cx, |panel, cx| {
                        let Some(gate) = &panel.routing_gate else {
                            return;
                        };
                        if gate.view().gate_id != gate_id
                            || gate.choose_model(route_id, revision).is_none()
                            || !panel.gate_picker.is_open()
                        {
                            return;
                        }
                        panel.gate_picker.search = None;
                        panel.gate_picker.selected = Some(route_id);
                        window.focus(&panel.gate_picker.confirm, cx);
                        cx.notify();
                    });
                })
                .with_on_overlay_cancel(move |cx| {
                    escape
                        .update(cx, |panel, cx| {
                            let was_open = panel.gate_picker.search.take().is_some();
                            cx.notify();
                            was_open
                        })
                        .unwrap_or(false)
                })
                .with_on_picker_outside(move |focus, _, cx| {
                    let _ = outside.update(cx, |panel, cx| {
                        if panel
                            .gate_picker
                            .search
                            .as_ref()
                            .is_some_and(|search| search.read(cx).editor_focus() == *focus)
                        {
                            panel.gate_picker.search = None;
                            cx.notify();
                        }
                    });
                });
            input.scope_account_usage_to(&self.session_id);
            input.start_gate_model_search(gate.selectable_models(), cx);
            input
        });
        window.focus(&search.read(cx).editor_focus(), cx);
        self.gate_picker.search = Some(search);
        self.picker_search = None;
        self.model_picker_open = false;
        cx.notify();
    }

    pub(super) fn take_gate_model_answer(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<RoutingGateChoice> {
        if self.gate_picker.is_open() {
            return None;
        }
        let gate = self.routing_gate.as_ref()?;
        let route_id = self.gate_picker.selected?;
        let choice = gate.choose_model(route_id, gate.view().options_revision)?;
        self.gate_picker.clear();
        window.focus(&self.focus_handle, cx);
        Some(choice)
    }

    pub(super) fn press_gate_model_picker(
        &mut self,
        key: GateKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if key == GateKey::Tab
            && self.focus_handle.is_focused(window)
            && self.routing_gate.as_ref().is_some_and(|gate| {
                !gate.view().submitting && gate.selectable_models().next().is_some()
            })
        {
            window.focus(&self.gate_picker.trigger, cx);
            return true;
        }
        if self.gate_picker.trigger.is_focused(window) && key == GateKey::Enter {
            self.open_gate_model_search(window, cx);
            return true;
        }
        if self.gate_picker.confirm_has_focus(window) && key == GateKey::Esc {
            self.gate_picker.selected = None;
            window.focus(&self.gate_picker.trigger, cx);
            cx.notify();
            return true;
        }
        false
    }

    pub(super) fn render_gate_model_choice(
        &self,
        on_confirm: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        let gate = self.routing_gate.as_ref()?;
        if gate.selectable_models().next().is_none() {
            return None;
        }
        let selected = self.gate_picker.selected.and_then(|id| {
            gate.selectable_models()
                .find(|(_, choice)| choice.route_id == id)
        });
        let label = selected.map_or_else(
            || "Choose model…".to_owned(),
            |(account, model)| {
                let title =
                    jcode_provider_core::model_names::pretty_picker_model_name(&model.model);
                format!(
                    "{title} · {account}{}",
                    if model.paid { " · Paid" } else { "" }
                )
            },
        );
        let submitting = gate.view().submitting;
        Some(
            div()
                .flex()
                .flex_wrap()
                .gap_2()
                .items_center()
                .child(
                    Button::new("routing-gate-model", label)
                        .debug_selector("routing-gate-model")
                        .relative()
                        .children(crate::fixture_control_targets::marker(
                            || "routing-gate-model".into(),
                            || Some(self.session_id.clone()),
                        ))
                        .button_style(ButtonStyle::Outlined)
                        .track_focus(&self.gate_picker.trigger)
                        .disabled(submitting)
                        .on_click(cx.listener(|panel, _, window, cx| {
                            panel.open_gate_model_search(window, cx)
                        })),
                )
                .child(
                    Button::new("routing-gate-confirm-model", "Switch and continue")
                        .debug_selector("routing-gate-confirm-model")
                        .button_style(ButtonStyle::Primary)
                        .track_focus(&self.gate_picker.confirm)
                        .disabled(submitting || selected.is_none() || self.gate_picker.is_open())
                        .on_click(on_confirm),
                ),
        )
    }
}
