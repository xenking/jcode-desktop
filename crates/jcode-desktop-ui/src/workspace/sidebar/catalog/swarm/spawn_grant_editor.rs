use super::*;
use gpui::DismissEvent;
use jcode_desktop_harness::swarm_grants::{GRANT_FIELD_LABELS as LABELS, parse_grant};
use jcode_session_types::SpawnGrant;

#[derive(Clone)]
pub(super) struct GrantTarget {
    pub owner: String,
    pub session: String,
    pub name: String,
    pub grant: SpawnGrant,
}

struct SpawnGrantEditor {
    bridge: harness::Bridge,
    target: GrantTarget,
    inputs: [Entity<PromptInput>; 6],
    saving: bool,
    error: Option<String>,
}

impl SpawnGrantEditor {
    fn new(bridge: harness::Bridge, target: GrantTarget, cx: &mut Context<Self>) -> Self {
        let rights = target.grant.spawn.as_ref();
        let limits = target.grant.limits;
        let values = [
            rights.map_or(0, |rights| rights.max_agents).to_string(),
            rights.map_or(0, |rights| rights.depth).to_string(),
            limits
                .tool_calls
                .map_or_else(String::new, |value| value.to_string()),
            limits
                .runtime_secs
                .map_or_else(String::new, |value| value.to_string()),
            rights.map_or_else(String::new, |rights| rights.models.join(", ")),
            rights.map_or_else(String::new, |rights| rights.profiles.join(", ")),
        ];
        let inputs = std::array::from_fn(|index| {
            let modal = cx.weak_entity();
            cx.new(|cx| {
                let mut input = PromptInput::new(cx, LABELS[index], |_, _, _, _| {})
                    .text_only()
                    .without_command_completion()
                    .with_on_overlay_cancel(move |cx| {
                        let _ = modal.update(cx, |_, cx| cx.emit(DismissEvent));
                        true
                    });
                input.set_content(values[index].clone(), cx);
                if index == 0 {
                    let mut snapshot = input.snapshot();
                    snapshot.selection_start = 0;
                    snapshot.selection_end = snapshot.content.len();
                    input.restore(snapshot, cx);
                }
                input
            })
        });
        Self {
            bridge,
            target,
            inputs,
            saving: false,
            error: None,
        }
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        let values = self
            .inputs
            .each_ref()
            .map(|input| input.read(cx).text_owned());
        let grant = match parse_grant(values.each_ref().map(String::as_str)) {
            Ok(grant) => grant,
            Err(error) => {
                self.error = Some(error);
                cx.notify();
                return;
            }
        };
        let (reply, response) = async_channel::bounded(1);
        self.bridge.send(Command::SessionOperation {
            session_id: self.target.owner.clone(),
            operation: harness::SessionOperation::SetSpawnGrant {
                target_session_id: self.target.session.clone(),
                grant,
                reply,
            },
        });
        self.error = None;
        self.saving = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = response.recv().await.unwrap_or_else(|_| {
                Err("The attached runtime did not accept the grant update.".into())
            });
            let _ = this.update(cx, |this, cx| {
                this.saving = false;
                match result {
                    Ok(()) => cx.emit(DismissEvent),
                    Err(error) => {
                        this.error = Some(error);
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn field(&self, index: usize) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap_1()
            .text_size(px(12.0))
            .child(LABELS[index])
            .child(self.inputs[index].clone())
    }
}

impl gpui::EventEmitter<DismissEvent> for SpawnGrantEditor {}
impl ModalView for SpawnGrantEditor {}

impl Focusable for SpawnGrantEditor {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.inputs[0].read(cx).editor_focus()
    }
}

impl Render for SpawnGrantEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::global();
        div()
            .id("spawn-grant-overlay")
            .absolute()
            .inset_0()
            .key_context(crate::menu::CONTEXT)
            .on_action(cx.listener(|_, _: &crate::menu::Cancel, _, cx| cx.emit(DismissEvent)))
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui::black().opacity(0.45))
            .occlude()
            .child(
                div()
                    .id("spawn-grant-dialog")
                    .debug_selector(|| "spawn-grant-dialog".into())
                    .w(px(440.0))
                    .max_w_full()
                    .max_h_full()
                    .mx_4()
                    .p_4()
                    .rounded_xl()
                    .border_1()
                    .border_color(theme.PANEL_BORDER)
                    .bg(theme.PANEL_BG)
                    .flex()
                    .flex_col()
                    .gap_2()
                    .overflow_y_scroll()
                    .occlude()
                    .capture_action(cx.listener(|this, _: &crate::input::Submit, _, cx| {
                        cx.stop_propagation();
                        this.save(cx);
                    }))
                    .child(div().text_size(px(16.0)).child("Spawn grant"))
                    .child(
                        div()
                            .text_color(theme.TEXT_DIM)
                            .text_size(px(12.0))
                            .truncate()
                            .child(self.target.name.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(self.field(0))
                            .child(self.field(1)),
                    )
                    .child(
                        div()
                            .text_color(theme.TEXT_DIM)
                            .text_size(px(11.0))
                            .child("Set max agents or depth to 0 to disable spawning."),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(self.field(2))
                            .child(self.field(3)),
                    )
                    .child(div().text_color(theme.TEXT_DIM).text_size(px(11.0)).child(
                        if self.target.owner == self.target.session {
                            "Budgets apply to new workers. Blank uses host defaults."
                        } else {
                            "Budgets are totals. Leave blank for no grant limit."
                        },
                    ))
                    .child(self.field(4))
                    .child(self.field(5))
                    .child(
                        div()
                            .text_color(theme.TEXT_DIM)
                            .text_size(px(11.0))
                            .child("Separate names with commas. Empty lists use host policy."),
                    )
                    .children(self.error.clone().map(|error| {
                        div()
                            .text_size(px(12.0))
                            .text_color(theme.ERROR)
                            .child(error)
                    }))
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap_2()
                            .child(
                                div()
                                    .id("spawn-grant-cancel")
                                    .relative()
                                    .children(crate::fixture_control_targets::marker(
                                        || "spawn-grant:cancel".into(),
                                        || None,
                                    ))
                                    .px_3()
                                    .py_1()
                                    .rounded_full()
                                    .bg(theme.TOOL_BG)
                                    .cursor_pointer()
                                    .on_click(cx.listener(|_, _, _, cx| cx.emit(DismissEvent)))
                                    .child("Cancel"),
                            )
                            .child(
                                div()
                                    .id("spawn-grant-save")
                                    .relative()
                                    .children(crate::fixture_control_targets::marker(
                                        || "spawn-grant:save".into(),
                                        || None,
                                    ))
                                    .px_3()
                                    .py_1()
                                    .rounded_full()
                                    .bg(theme.ACCENT)
                                    .text_color(theme.BG)
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| this.save(cx)))
                                    .child(if self.saving { "Saving…" } else { "Save" }),
                            ),
                    ),
            )
    }
}

impl Workspace {
    pub(super) fn open_spawn_grant(
        &mut self,
        target: GrantTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.active_modal::<SpawnGrantEditor>(cx).is_some() {
            return;
        }
        let bridge = self.bridge.clone();
        self.modal_layer.update(cx, |layer, cx| {
            layer.toggle(window, cx, |_, cx| {
                SpawnGrantEditor::new(bridge, target, cx)
            })
        });
    }
}
