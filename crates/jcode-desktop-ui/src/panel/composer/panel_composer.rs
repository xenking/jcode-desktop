//! Composer chrome: the input with a compact Delta-style bottom bar below it.
//!
//! Every bar control shares one geometry ([`super::chrome::bar_button`]): 22px tall,
//! `Radius::MD`, ghost until hovered, accent-tinted while its popover is open,
//! square when icon-only. Thin vertical dividers separate the groups:
//!
//! Left: project + git branch trigger (anchored popover with branch/commit
//! metadata, View Files, Copy path/branch, and folder switching) | transcript
//! display modes (Full transcript / Clean chat).
//! Right: session status, workers and background jobs | context meter and
//! prompt cache | Mode & Skills, Thinking Effort, model, speed | Send / Stop.
use super::branch_popover::{BRANCH_ICON, FOLDER_ICON};
use super::chrome::{
    BAR_ICON, EffortTooltip, OVERLAY_GAP, TAB_HEIGHT, bar_button, pretty_model_label,
};
use super::*;
use crate::components::styles::{IconSize, Radius, TextSize};
use crate::components::{ButtonStyle, Divider, IconButton, Tooltip, anchored_popover};
use gpui::svg;
use jcode_desktop_model::git_head::location_label;

/// Gap between the input and the bottom bar below it.
const PILL_GAP: f32 = 4.;
/// Distance from the input's right edge to the in-box voice button.
const VOICE_INSET: f32 = 8.;
/// Height of the soft ramp above the floating composer.
const DOCK_FADE: f32 = 28.;
/// Opacity of the veil behind the composer. High enough that history behind
/// the controls is a quiet hint, never competing with the draft.
const DOCK_VEIL_ALPHA: f32 = 0.86;
/// Sliders icon for the composer's Mode & Skills trigger.
const PLUS_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M12 5v14M5 12h14" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"/></svg>"#;
/// Up-arrow send icon for the compact Send button.
const SEND_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M4.5 4.2 20.5 12 4.5 19.8 7.2 12zM7.2 12h6.3" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/></svg>"#;
/// Neutral gauge shown when the session has no effort level yet.
const EFFORT_UNSET_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><circle cx="12" cy="12" r="8.5"/><path d="M12 12 16 8"/></g></svg>"#;
/// Split arrows for the model trigger's routing control.
const ROUTE_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M16 3h5v5M8 3H3v5"/><path d="M12 22v-8.3a4 4 0 0 0-1.17-2.87L3 3M15 9l6-6"/></g></svg>"#;
/// Filled square for the Stop button, drawn inside its spinning ring.
const STOP_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><rect x="6" y="6" width="12" height="12" rx="2" fill="currentColor"/></svg>"#;
/// Space between controls inside one bar group.
const BAR_GAP: f32 = 2.;
/// Width a [`bar_divider`] takes: the 1px rule and its margins.
const BAR_DIVIDER_SPAN: f32 = 1. + 2. * BAR_DIVIDER_MARGIN;
const BAR_DIVIDER_MARGIN: f32 = 3.;
/// One turn of the Stop button's working ring.
const STOP_RING_SPIN: std::time::Duration = std::time::Duration::from_millis(900);
/// Space for the file picker, voice button and gap between them.
const ATTACHMENT_SPACE: f32 = TAB_HEIGHT + 4.;
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub(super) const VOICE_TRAILING_SPACE: f32 = 44. + ATTACHMENT_SPACE;
#[cfg(target_os = "macos")]
pub(super) const VOICE_TRAILING_SPACE: f32 = 52. + ATTACHMENT_SPACE;
#[cfg(target_os = "windows")]
pub(super) const VOICE_TRAILING_SPACE: f32 = 128. + ATTACHMENT_SPACE;

impl Panel {
    /// The composer's identity pills: the model label and the effort, from the
    /// runtime when it has answered and from the session record otherwise.
    ///
    /// A headless swarm worker's panel is served by its daemon, which answers
    /// no model probe on attach. The record already names both, so a worker
    /// reads "DeepSeek V4.1 Flash · high" instead of "Choose model" with no
    /// effort at all. The runtime always wins once it says anything.
    pub(super) fn composer_identity(&self) -> (String, Option<String>) {
        let record = self.worker_record.as_ref();
        let model = self.composer_model();
        let effort = self
            .reasoning_effort
            .as_deref()
            .or_else(|| record.and_then(|record| record.effort.as_deref()))
            .map(str::trim)
            .filter(|effort| {
                !effort.is_empty() && (model.is_some() || self.draft_config.effort.is_some())
            })
            .map(str::to_string);
        let mut title = pretty_model_label(model);
        if let Some(label) = &self.account_label
            && self.serving_api_key_provider().is_some()
        {
            title.push_str(" · ");
            title.push_str(label);
        }
        (title, effort)
    }

    /// The model the composer names: the runtime's, else the session record's.
    fn composer_model(&self) -> Option<&str> {
        self.model.as_deref().or_else(|| {
            self.worker_record
                .as_ref()
                .and_then(|record| record.model.as_deref())
        })
    }

    /// The one-line notice for a remote session whose connection dropped.
    pub(crate) fn remote_lost_notice(&self) -> Option<String> {
        let reason = self.status.strip_prefix("lost:")?.trim();
        let machine = self.remote_machine_label()?;
        Some(if reason.is_empty() {
            format!("Lost connection to {machine}")
        } else {
            format!("Lost connection to {machine}: {reason}")
        })
    }

    #[cfg(test)]
    pub(crate) fn test_composer_identity(&self) -> (String, Option<String>) {
        self.composer_identity()
    }

    /// Prompt input with its pill row below. Every composer location
    /// (fresh session, startup layout, docked) uses this so the pills never
    /// drift apart from the input they label.
    pub(super) fn render_composer(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let theme = Theme::global();
        let screenshot_mode = crate::config::display().screenshot_mode
            && !crate::fixture_control_targets::draft_session();
        let account_icon = self.serving_account_icon(cx);
        let (mut model_label, effort) = self.composer_identity();
        if self.session_deferred() && self.model.is_none() {
            model_label = "Models".into();
        }
        let effort = effort.or_else(|| {
            (self.session_deferred() && self.model.is_some() && !self.effort_ladder().is_empty())
                .then(|| "default".to_owned())
        });
        let remote_machine = (!screenshot_mode)
            .then(|| self.remote_machine_label())
            .flatten();
        let location = self
            .working_dir
            .as_deref()
            .filter(|dir| !screenshot_mode && !dir.is_empty())
            .map(|dir| (location_label(dir), dir.to_owned()));
        let can_switch_location = self.offers_directory_switch() || remote_machine.is_some();
        let location = location.or_else(|| {
            (can_switch_location
                && (self.session_deferred() || remote_machine.is_some())
                && !screenshot_mode)
                .then(|| ("Choose folder".into(), "Choose a working folder".into()))
        });
        let workers_pill = self.render_swarm_indicator(cx);
        let cache_pill = self.render_cache_pill(cx);
        let rig_hud = self.render_rig_hud(cx);
        let activity_icon = self.render_session_status(cx);
        let routing_chip = self.render_routing_chip(cx);
        let image_toggle = self.render_image_pane_toggle(cx);
        // Status group: what the session and its helpers are doing now.
        let meta = div()
            .debug_selector(|| "panel-meta".into())
            .flex_shrink(4.)
            .min_w_0()
            .h(px(TAB_HEIGHT))
            .flex()
            .items_center()
            .justify_end()
            .flex_nowrap()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_size(TextSize::Small.px())
            .text_color(theme.composer_secondary())
            .child(
                div()
                    .debug_selector(|| "panel-status".into())
                    .min_w_0()
                    .flex_shrink_1()
                    .flex()
                    .items_center()
                    .gap(px(BAR_GAP))
                    .overflow_hidden()
                    .child(activity_icon)
                    .children(workers_pill)
                    .children(rig_hud)
                    .children(image_toggle),
            );
        let branch = self.composer_git_branch().map(str::to_owned);
        // Without a folder there is nothing to inspect: the trigger goes
        // straight to the folder picker instead of opening the popover.
        let picks_folder = can_switch_location
            && self
                .working_dir
                .as_deref()
                .is_none_or(|dir| dir.is_empty() || screenshot_mode);
        let branch_open = self.branch_popover.open;
        let has_location = location.is_some() || remote_machine.is_some();
        let identity = div()
            .debug_selector(|| "panel-identity".into())
            .flex_shrink_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap_1()
            .overflow_hidden()
            .children(remote_machine.map(|machine| {
                // Remote sessions name their machine first, so a cloud
                // chat never reads like a local one.
                div()
                    .id("composer-machine")
                    .debug_selector(|| "composer-machine".into())
                    .flex_shrink(4.)
                    .min_w_0()
                    .overflow_hidden()
                    .h(px(TAB_HEIGHT))
                    .px(px(6.))
                    .flex()
                    .items_center()
                    .rounded(Radius::MD)
                    .bg(theme.ACCENT_DIM)
                    .text_color(theme.ACCENT)
                    .text_size(TextSize::XSmall.px())
                    .whitespace_nowrap()
                    .child(machine)
            }))
            .children(location.map(|(name, full_path)| {
                let has_branch = branch.is_some();
                let label = match &branch {
                    Some(branch) => format!("{name} / {branch}"),
                    None => name,
                };
                let hover = match &branch {
                    Some(branch) => format!("{full_path}\n{branch}"),
                    None => full_path,
                };
                // The label truncates, but the folder icon always stays
                // clickable, so the project never collapses to nothing.
                div()
                    .relative()
                    .flex_shrink_1()
                    .min_w(px(TAB_HEIGHT))
                    .child(
                        crate::keyboard::popover_trigger(
                            bar_button("composer-location", branch_open),
                            &self.branch_popover.trigger_focus,
                        )
                        .relative()
                        .children(crate::fixture_control_targets::marker(
                            || "composer-location".into(),
                            || Some(self.session_id.clone()),
                        ))
                        .min_w(px(TAB_HEIGHT))
                        .max_w(px(320.))
                        .role(gpui::Role::Button)
                        .aria_label("Project and branch")
                        .when(!branch_open, |el| {
                            el.tooltip(move |_, cx| {
                                cx.new(|_| LocationTooltip(hover.clone())).into()
                            })
                        })
                        .child(
                            svg()
                                .data(if has_branch { BRANCH_ICON } else { FOLDER_ICON })
                                .size(IconSize::XSmall.px())
                                .flex_none()
                                .text_color(theme.composer_secondary()),
                        )
                        .child(
                            div()
                                .debug_selector(|| "composer-location-label".into())
                                .min_w_0()
                                .truncate()
                                .child(label),
                        )
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                cx.stop_propagation();
                                if picks_folder {
                                    window.dispatch_action(
                                        Box::new(crate::ui_actions::SwitchDirectory {
                                            source: cx.entity_id(),
                                        }),
                                        cx,
                                    );
                                } else {
                                    this.toggle_branch_popover(window, cx);
                                }
                            },
                        )),
                    )
                    .children(
                        self.render_branch_popover(can_switch_location, cx)
                            .map(|popover| div().absolute().top_0().left_0().child(popover)),
                    )
            }));
        let display_modes = (!self.transcript_only && !self.is_pending_session())
            .then(|| self.render_clean_chat_toggle(cx));
        // The left side yields first, but keeps room for the display modes
        // and their divider: only the project label gives way.
        let left_min = display_modes.as_ref().map_or(px(TAB_HEIGHT), |modes| {
            modes.width()
                + if has_location {
                    px(TAB_HEIGHT + BAR_DIVIDER_SPAN + 3. * BAR_GAP)
                } else {
                    px(0.)
                }
        });
        let left = div()
            .flex_auto()
            .flex_shrink(8.)
            .min_w(left_min)
            .flex()
            .items_center()
            .gap(px(BAR_GAP))
            .child(identity)
            .when(has_location && display_modes.is_some(), |el| {
                el.child(bar_divider())
            })
            .children(display_modes);
        // The project on the left gives way first; on the right the status
        // text and mode label yield before the model, which keeps a readable minimum.
        let usage: Vec<gpui::AnyElement> = [self.render_context_meter(cx), cache_pill]
            .into_iter()
            .flatten()
            .collect();
        let send = self.render_send_button(cx);
        // Modes stand apart from the model, which keeps its effort beside it.
        let modes = self.render_mode_control(cx);
        let right = div()
            .debug_selector(|| "composer-trailing".into())
            .flex_shrink_1()
            .min_w_0()
            .overflow_hidden()
            .flex()
            .items_center()
            .justify_end()
            .gap(px(BAR_GAP))
            .child(meta)
            .when(!usage.is_empty(), |el| el.child(bar_divider()))
            .children(usage)
            .child(bar_divider())
            .children(modes.map(|modes| {
                div()
                    .flex()
                    .items_center()
                    .gap(px(BAR_GAP))
                    .child(modes)
                    .child(bar_divider())
            }))
            .children(routing_chip)
            .child(self.render_model_control(model_label, effort, account_icon, cx))
            .children(self.render_pending_model_chip(cx))
            .when(send.is_some(), |el| el.child(bar_divider()))
            .children(send);
        let pills = div()
            .debug_selector(|| "composer-tabs".into())
            .w_full()
            .min_w_0()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .px_1()
            .mt(px(PILL_GAP))
            .child(left)
            .child(right);
        let strips = self.render_composer_applets(window, cx);
        // Both decision types share the Ask area, but keep their own answer paths.
        let ask = self.render_ask_card(window, cx);
        let routing = self.render_routing_gate_card(window, cx);
        let approval = self.render_approval_group(window, cx);
        let ask = ask.into_iter().chain(approval).chain(routing);
        if self.routing_gate_wants_focus(window, cx) {
            // Every composer layout shows the gate, so take the keyboard here.
            let panel = cx.entity().downgrade();
            window.defer(cx, move |window, cx| {
                let Some(panel) = panel.upgrade() else { return };
                let focus = {
                    let panel = panel.read(cx);
                    panel
                        .routing_gate_wants_focus(window, cx)
                        .then(|| panel.focus_handle.clone())
                };
                if let Some(focus) = focus {
                    window.focus(&focus, cx);
                }
            });
        }
        let picker_open = self.picker_search.is_some();
        let hide_voice = picker_open && !self.input.read(cx).has_user_draft();
        let suggestion = self.render_skill_suggestion(cx);
        self.input.update(cx, |input, cx| {
            input.scope_account_usage_to(&self.session_id);
            input.set_external_picker_open(picker_open, cx)
        });
        div()
            .debug_selector(|| "composer".into())
            .relative()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .children(self.render_context_usage(cx))
            .children(self.render_swarm_list(window, cx))
            .children(self.render_routing_panel(cx))
            .children(strips)
            .children(self.render_egress_wait(cx))
            .children(ask)
            .when(
                self.ask_card
                    .as_ref()
                    .is_none_or(|card| card.kind.is_human_approval())
                    && self.routing_gate.is_none(),
                |el| {
                    el.children(suggestion).child(
                        // The picker and voice button share the reserved inset.
                        div()
                            .debug_selector(|| "composer-text-slot".into())
                            .relative()
                            .w_full()
                            .min_w_0()
                            .child(self.render_voice_input_slot(cx))
                            .when(!hide_voice, |el| {
                                el.child(
                                    div()
                                        .absolute()
                                        .top_0()
                                        .bottom_0()
                                        .right(px(VOICE_INSET))
                                        .flex()
                                        .items_center()
                                        .gap_1()
                                        .when(!self.demo, |el| {
                                            el.child(
                                                super::chrome::bar_icon_button("attach-files", false)
                                                    .debug_selector(|| "attach-files".into())
                                                    .tooltip(|_, cx| {
                                                        cx.new(|_| super::meter::MeterTooltip(
                                                            "Attach images, videos (up to 16 MiB), or file paths".into(),
                                                        )).into()
                                                    })
                                                    .child(svg().data(PLUS_ICON).size(px(BAR_ICON)).text_color(Theme::global().TEXT_DIM))
                                                    .on_click(cx.listener(|panel, _, window, cx| {
                                                        panel.input.update(cx, |input, cx| input.choose_files(window, cx));
                                                        cx.stop_propagation();
                                                    })),
                                            )
                                        })
                                        .child(self.render_voice_tab(cx)),
                                )
                            }),
                    )
                },
            )
            .child(pills)
            .into_any_element()
    }

    /// Compact Delta-style Mode & Skills trigger in the right-hand control cluster.
    fn render_mode_control(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if !(self.preview_state.is_none()
            || !self.mode_names().is_empty()
            || !self.skills.is_empty()
            || self.session_deferred())
        {
            return None;
        }
        let theme = Theme::global();
        let names = self.mode_names();
        let open = self
            .picker_search
            .as_ref()
            .is_some_and(|(kind, _)| *kind == PickerKind::Context);
        let icon_color = if open {
            theme.ACCENT
        } else {
            theme.composer_secondary()
        };
        let hover = if names.is_empty() {
            "Mode & skills".to_owned()
        } else {
            format!(
                "Active modes: {}",
                names
                    .iter()
                    .map(|name| match self.skill_suggestion.mode_state(name) {
                        Some(state) => format!("{name} ({})", state.label),
                        None => name.clone(),
                    })
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        };
        let single_name = (names.len() == 1).then(|| names[0].clone());
        let states: Vec<_> = names
            .iter()
            .map(|name| self.render_mode_state(name, icon_color))
            .collect();
        let has_state = states.iter().any(Option::is_some);
        let mut states = states.into_iter();
        let icons = names.iter().enumerate().map(|(index, name)| {
            let icon = crate::mode_catalog::icon(name, self.mode_catalog.get(name));
            div()
                .debug_selector(move || format!("panel-mode-icon-{}-{index}", icon.name()))
                .flex_none()
                .flex()
                .child(icon.render(BAR_ICON, icon_color))
                .when(index == 0, |el| {
                    el.relative()
                        .children(crate::fixture_control_targets::marker(
                            || "panel-mode-first".into(),
                            || Some(self.session_id.clone()),
                        ))
                })
        });
        // Each mode's state follows its icon, and its name when it is the only one.
        let mut entries: Vec<gpui::AnyElement> = Vec::new();
        for icon in icons {
            entries.push(icon.into_any_element());
            if let Some(name) = &single_name {
                entries.push(div().min_w_0().truncate().child(name.clone()).into_any_element());
            }
            entries.extend(states.next().flatten());
        }
        Some(
            crate::keyboard::popover_trigger(
                bar_button("panel-mode", open),
                &self.picker_triggers[PickerKind::Context as usize],
            )
            .relative()
            .role(gpui::Role::Button)
            .aria_label("Mode and skills")
            .children(crate::fixture_control_targets::marker(
                || "panel-mode".into(),
                || Some(self.session_id.clone()),
            ))
            .flex_shrink(3.)
            .min_w(px(TAB_HEIGHT))
            .max_w(px(if has_state { 280. } else { 160. }))
            .overflow_hidden()
            .when(names.is_empty(), |el| {
                // No active mode: a square plus, like the effort trigger.
                el.w(px(TAB_HEIGHT)).px_0().justify_center().child(
                    div()
                        .debug_selector(|| "composer-context-plus".into())
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .min_w_0()
                        .child(
                            svg()
                                .data(PLUS_ICON)
                                .size(px(BAR_ICON))
                                .flex_none()
                                .text_color(icon_color),
                        ),
                )
            })
            .children(entries)
            .when(!open, |el| {
                el.tooltip(move |_, cx| cx.new(|_| EffortTooltip(hover.clone())).into())
            })
            .on_click(cx.listener(|this, _, window, cx| {
                this.toggle_context_picker(window, cx);
                this.remember_picker_trigger(PickerKind::Context);
                cx.stop_propagation();
            }))
            .into_any_element(),
        )
    }

    fn render_model_control(
        &self,
        model_label: String,
        effort: Option<String>,
        account_icon: Option<String>,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        const MODEL_MIN: f32 = 56.;
        const MODEL: &str = "panel-model";
        const EFFORT: &str = "panel-model-effort";
        let theme = Theme::global();
        let model_open = self.model_picker_open
            || self
                .picker_search
                .as_ref()
                .is_some_and(|(kind, _)| *kind == PickerKind::Model);
        // The trigger reads `route / model`, as in the user's reference: a
        // routing mark, led by the serving account's icon when the provider
        // has several accounts, then a slash, then the model's mark and name.
        // A remote or pin-capable runtime can expose Routing before it decides
        // which account serves the first turn.
        let routing = !self.owns_local_routing()
            || self.supports_route_pins()
            || self.routing_view.is_some()
            || self.routing_chip.is_some();
        let model = self.composer_model();
        let model_mark = model.map(|model| {
            div()
                .debug_selector(|| "panel-model-mark".into())
                .flex_none()
                .child(crate::provider_mark::render(
                    self.provider.as_deref(),
                    Some(model),
                    BAR_ICON - 2.,
                    theme.composer_secondary(),
                ))
        });
        let route = (routing || account_icon.is_some()).then(|| {
            let alert = self
                .routing_chip
                .as_ref()
                .is_some_and(crate::routing::RoutingChip::is_alert);
            let target = div()
                .id("panel-model-route")
                .debug_selector(|| "panel-model-route".into())
                .relative()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(3.));
            // Closing the panel focuses its trigger handle, as the swarm pill
            // does, so the route has to track that handle while it is the
            // entry point. Otherwise Escape would focus nothing.
            let target = if routing {
                crate::keyboard::popover_trigger(target, &self.routing_trigger_focus)
            } else {
                target
            };
            target
                .when(routing, |el| el.cursor_pointer())
                .when(routing, |el| {
                    el.children(crate::fixture_control_targets::marker(
                        || "panel-model-account-icon".into(),
                        {
                            let session = self.session_id.clone();
                            move || Some(session.clone())
                        },
                    ))
                })
                .children(account_icon.map(|icon| {
                    div()
                        .debug_selector(|| "panel-model-account-icon".into())
                        .flex_none()
                        .child(icon)
                }))
                .children(routing.then(|| {
                    svg()
                        .debug_selector(|| "panel-model-route-icon".into())
                        .data(ROUTE_ICON)
                        .size(px(BAR_ICON - 2.))
                        .flex_none()
                        .text_color(if self.routing_popover.is_some() {
                            theme.ACCENT
                        } else {
                            theme.composer_secondary()
                        })
                }))
                .children((routing && alert).then(|| {
                    div()
                        .debug_selector(|| "panel-model-account-badge".into())
                        .absolute()
                        .top(px(-6.))
                        .right(px(-5.))
                        .text_size(px(9.))
                        .text_color(theme.WARN)
                        .child("⚠")
                }))
                .when(routing, |el| {
                    el.on_click(cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        this.toggle_routing_panel(window, cx);
                    }))
                })
        });
        let slash = route.is_some().then(|| {
            div()
                .debug_selector(|| "panel-model-route-slash".into())
                .flex_none()
                .text_color(theme.TEXT_FAINT)
                .child("/")
        });
        let name = div()
            .flex()
            .items_center()
            .gap_1()
            .min_w_0()
            .whitespace_nowrap()
            .children(route)
            .children(slash)
            .children(model_mark)
            .child(
                div()
                    .debug_selector(|| "panel-model-name".into())
                    .min_w_0()
                    .truncate()
                    .child(model_label),
            )
            // Speed is chosen in the model picker; the bar only marks an
            // accelerated tier beside the model name.
            .children({
                let speed = self.visible_speed();
                (speed != jcode_provider_core::SpeedMode::Standard).then(|| {
                    div()
                        .debug_selector(move || {
                            format!("speed-mode-{}", crate::speed_icon::label(speed))
                        })
                        .flex_none()
                        .child(crate::speed_icon::render(
                            speed,
                            BAR_ICON - 2.,
                            theme.ACCENT,
                        ))
                })
            });
        div()
            .debug_selector(|| "panel-model-control".into())
            .flex()
            .items_center()
            .gap(px(BAR_GAP))
            .flex_shrink_1()
            .min_w(px(MODEL_MIN
                + if effort.is_some() {
                    TAB_HEIGHT + BAR_GAP
                } else {
                    0.
                }))
            .children(effort.map(|effort| {
                // Icon only: the level's own mark in its own ink. The level
                // name lives in the tooltip and the Thinking Effort menu.
                let hover = crate::effort::tooltip(&effort);
                let open = self.effort_menu.is_some();
                let mark = crate::effort_icon::icon(&effort, BAR_ICON).unwrap_or_else(|| {
                    svg()
                        .debug_selector(|| "effort-icon-unset".into())
                        .data(EFFORT_UNSET_ICON)
                        .size(px(BAR_ICON))
                        .flex_none()
                        .text_color(theme.composer_secondary())
                        .into_any_element()
                });
                div()
                    .relative()
                    .flex_none()
                    .child(
                        crate::keyboard::popover_trigger(
                            bar_button(EFFORT, open),
                            &self.picker_triggers[PickerKind::Effort as usize],
                        )
                        .relative()
                        .children(crate::fixture_control_targets::marker(
                            || EFFORT.into(),
                            || Some(self.session_id.clone()),
                        ))
                        .role(gpui::Role::Button)
                        .aria_label("Thinking effort")
                        .w(px(TAB_HEIGHT))
                        .px_0()
                        .justify_center()
                        .child(mark)
                        .when(!open, |el| {
                            el.tooltip(move |_, cx| cx.new(|_| EffortTooltip(hover.clone())).into())
                        })
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.toggle_effort_picker(window, cx);
                            cx.stop_propagation();
                        })),
                    )
                    .children(self.effort_menu.as_ref().map(|state| {
                        div().absolute().top_0().right_0().child(anchored_popover(
                            gpui::Anchor::BottomRight,
                            None,
                            div().pb(px(6.)).child(state.menu.clone()),
                        ))
                    }))
            }))
            .child(
                crate::keyboard::popover_trigger(
                    bar_button(MODEL, model_open),
                    &self.picker_triggers[PickerKind::Model as usize],
                )
                .relative()
                .children(crate::fixture_control_targets::marker(
                    || MODEL.into(),
                    || Some(self.session_id.clone()),
                ))
                .flex_shrink_1()
                .min_w(px(MODEL_MIN))
                .child(name)
                .on_click(cx.listener(|this, _, window, cx| {
                    this.toggle_model_picker(window, cx);
                    this.remember_picker_trigger(PickerKind::Model);
                    cx.stop_propagation();
                })),
            )
    }

    /// Delta-style Send and Stop. Idle: a square arrow-up Send, filled
    /// accent with a draft and quiet without one. While a turn runs: a Stop
    /// square inside a spinning accent ring, and once a draft exists, Send
    /// beside it to queue the message.
    fn render_send_button(&mut self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if self.transcript_only || self.is_side_document() || self.preview_state.is_some() {
            return None;
        }
        let has_draft = self.input.read(cx).has_user_draft();
        let running = self.activity_active();
        let stop = running.then(|| {
            let ring = self.swarm_marks.element(
                "composer-stop-ring",
                crate::swarm_glyph::Mark {
                    icon: crate::swarm_glyph::Icon::Spinner,
                    color: Theme::global().ACCENT,
                    size: TAB_HEIGHT - 4.,
                    motion: crate::swarm_glyph::Motion::Spin(STOP_RING_SPIN),
                },
                cx,
            );
            IconButton::new("composer-stop", "Stop")
                .button_style(ButtonStyle::Subtle)
                .icon(STOP_ICON, 9.)
                .size(px(TAB_HEIGHT))
                .flex_none()
                .relative()
                .rounded(Radius::MD)
                .tooltip(Tooltip::header_text("Stop"))
                .child(
                    div()
                        .debug_selector(|| "composer-stop-ring".into())
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(ring),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.request_user_stop(cx);
                    cx.stop_propagation();
                }))
        });
        let send = (!running || has_draft).then(|| {
            let input = self.input.clone();
            IconButton::new("composer-send", "Send")
                // Delta's send: an accent paper plane on an accent tint.
                .button_style(if has_draft {
                    ButtonStyle::Accent
                } else {
                    ButtonStyle::Ghost
                })
                .disabled(!has_draft)
                .icon(SEND_ICON, BAR_ICON)
                .size(px(TAB_HEIGHT))
                .flex_none()
                .rounded(Radius::MD)
                .tooltip(Tooltip::header_text(if running {
                    "Queue message"
                } else {
                    "Send"
                }))
                .on_click(move |_, window, cx| {
                    // While a turn runs this button promises "Queue message",
                    // so it must queue rather than steer the draft into the turn.
                    input.update(cx, |input, cx| {
                        if running {
                            input.submit_queued(window, cx);
                        } else {
                            input.submit_now(window, cx);
                        }
                    });
                })
        });
        Some(
            div()
                .debug_selector(|| "composer-send-group".into())
                .flex_none()
                .flex()
                .items_center()
                .gap(px(BAR_GAP))
                .children(stop)
                .children(send)
                .into_any_element(),
        )
    }

    fn remember_picker_trigger(&mut self, kind: PickerKind) {
        self.composer_popover_trigger = self.picker_search.as_ref().and_then(|(opened, _)| {
            (*opened == kind).then(|| self.picker_triggers[kind as usize].clone())
        });
    }

    /// An ask card that arrives while the composer holds the keyboard takes it, so the
    /// answer keys work at once. Every composer placement calls this: the welcome layout
    /// of a new session does not use the docked composer.
    fn hand_keyboard_to_ask_card(&self, window: &mut Window, cx: &mut Context<Self>) {
        let should_focus_ask = self.ask_card.as_ref().is_some_and(|card| {
            card.kind.is_question()
                && !card.keys_released
                && (self.input.read(cx).is_focused(window)
                    || (card.submitting() && self.ask_editor_focused(window, cx)))
        });
        if should_focus_ask {
            let panel = cx.entity().downgrade();
            window.defer(cx, move |window, cx| {
                if let Some(panel) = panel.upgrade() {
                    let focus = {
                        let panel = panel.read(cx);
                        panel
                            .ask_card
                            .as_ref()
                            .is_some_and(|card| {
                                card.kind.is_question()
                                    && !card.keys_released
                                    && (panel.input.read(cx).is_focused(window)
                                        || (card.submitting()
                                            && panel.ask_editor_focused(window, cx)))
                            })
                            .then(|| panel.focus_handle.clone())
                    };
                    if let Some(focus) = focus {
                        window.focus(&focus, cx);
                    }
                }
            });
        }
    }

    pub(super) fn render_composer_stack(
        &mut self,
        bounds: std::rc::Rc<std::cell::Cell<Option<gpui::Bounds<gpui::Pixels>>>>,
        docked: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        self.sync_approval_group(window, cx);
        self.hand_keyboard_to_ask_card(window, cx);
        let overlays = [
            self.render_side_question_card(window, cx),
            self.render_provider_picker(window, cx),
            self.gate_picker.overlay(),
            self.picker_search.as_ref().map(|(_, search)| {
                div()
                    .id("picker-search")
                    .debug_selector(|| "picker-search".into())
                    .occlude()
                    .on_scroll(|_, _, cx| cx.stop_propagation())
                    .child(search.clone())
                    .into_any_element()
            }),
            self.recovery_picker_open
                .then(|| self.render_recovery_model_picker(cx)),
        ];
        div()
            .relative()
            .w_full()
            .flex()
            .flex_col()
            .items_center()
            .child(
                div()
                    .w_full()
                    .max_w(px(1120.))
                    .when(docked, |el| el.mx_auto())
                    .flex()
                    .flex_col()
                    .gap_2()
                    .when(
                        self.has_visible_queued_prompts() && (!docked || self.ask_card.is_none()),
                        |el| el.gap_0(),
                    )
                    .children(self.render_rollout_banner(cx))
                    .children(self.render_prompt_queue(cx))
                    .children(self.render_jarvis_pill(cx))
                    .children(self.render_voice_pending())
                    .child(self.render_composer(window, cx))
                    .when(
                        !docked
                            || self
                                .ask_card
                                .as_ref()
                                .is_none_or(|card| card.kind.is_human_approval()),
                        |el| el.child(startup::input_marker(bounds)),
                    ),
            )
            // Keep both popover inputs and results out of the measured dock.
            .children(overlays.into_iter().flatten().map(|overlay| {
                gpui::deferred(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom(gpui::relative(1.))
                        .mb(px(OVERLAY_GAP))
                        .child(overlay),
                )
            }))
    }

    /// The ordinary composer, floating over the bottom of the transcript.
    /// History scrolls beneath a translucent veil instead of stopping at a
    /// hard edge. The veil eases from clear to mostly opaque so text behind
    /// the controls reads as a soft, frosted hint rather than competing ink.
    /// Its measured height pads the list so the live end clears it.
    pub(super) fn render_composer_dock(
        &mut self,
        input_bounds: std::rc::Rc<std::cell::Cell<Option<gpui::Bounds<gpui::Pixels>>>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let background = Theme::global().panel_background(self.surface_focused);
        let veil = |alpha: f32| gpui::Rgba {
            a: alpha,
            ..background
        };
        let panel = cx.entity().downgrade();
        div()
            .debug_selector(|| "composer-dock".into())
            .absolute()
            .left_0()
            .right_0()
            .bottom_0()
            .flex()
            .flex_col()
            // Do not let clicks reach transcript rows hidden under the veil,
            // but keep wheel and touchpad scrolling the transcript.
            .block_mouse_except_scroll()
            // Blocking the mouse also hides the press from the workspace, so
            // take the keyboard here. The workspace highlights whichever
            // panel owns the keyboard, which keeps the two in step.
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    if !this.owns_keyboard_focus(window, cx) {
                        if this.ask_card.is_some() || this.routing_gate.is_some() {
                            window.focus(&this.focus_handle, cx);
                        } else {
                            this.focus_input(window, cx);
                        }
                    }
                }),
            )
            .child(
                div()
                    .debug_selector(|| "composer-veil".into())
                    .w_full()
                    .h(px(DOCK_FADE))
                    .bg(gpui::linear_gradient(
                        0.,
                        gpui::linear_color_stop(veil(DOCK_VEIL_ALPHA), 0.),
                        gpui::linear_color_stop(veil(0.), 1.),
                    )),
            )
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .px_2()
                    .pb(px(COMPOSER_BOTTOM_INSET))
                    .bg(veil(DOCK_VEIL_ALPHA))
                    .children(self.render_voice_overlay(window, cx))
                    .children(self.render_preview_badge(cx))
                    .child(self.render_composer_stack(input_bounds, true, window, cx)),
            )
            .child(
                gpui::canvas(
                    |_, _, _| (),
                    move |bounds, _, _, cx| {
                        // The fade also intercepts clicks. Keep the transcript
                        // tail above the entire dock, not just the solid part.
                        let height = f32::from(bounds.size.height).round();
                        let panel = panel.clone();
                        cx.defer(move |cx| {
                            let Some(entity) = panel.upgrade() else {
                                return;
                            };
                            if (entity.read(cx).composer_dock_height - height).abs() < 0.5 {
                                return;
                            }
                            entity.update(cx, |panel, cx| {
                                panel.composer_dock_height = height;
                                cx.notify();
                            });
                        });
                    },
                )
                .absolute()
                .size_full(),
            )
            .into_any_element()
    }

    /// Composer-placed applet instances for this session, as a compact strip
    /// directly above the pills (suggestions, pickers).
    fn render_composer_applets(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let instances: Vec<String> =
            crate::applet_runtime::get(cx).composer_instance_ids(&self.session_id);
        if instances.is_empty() {
            return None;
        }
        let selection = self.applet_selection.clone();
        let cards: Vec<gpui::AnyElement> = instances
            .iter()
            .filter_map(|instance| {
                crate::applet_surface::card(instance, false, &selection, window, cx)
            })
            .collect();
        Some(
            div()
                .debug_selector(|| "composer-applets".into())
                .w_full()
                .min_w_0()
                .px_1()
                .mb(px(PILL_GAP))
                .flex()
                .flex_col()
                .gap_1()
                .children(cards)
                .into_any_element(),
        )
    }
}

/// A compact rounded pill, filled like the transcript's user prompt cards.
struct LocationTooltip(String);

impl Render for LocationTooltip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let _render_scope = crate::render_stats::scope("LocationTooltip");
        div()
            .debug_selector(|| "composer-location-tooltip".into())
            .max_w(px(300.))
            .p_2()
            .rounded_md()
            .bg(Theme::global().HEADER_BG)
            .text_size(px(12.))
            .text_color(Theme::global().TEXT)
            .child(self.0.clone())
    }
}

impl Panel {
    /// Chat panels on this computer can pick another folder from the pill.
    fn offers_directory_switch(&self) -> bool {
        self.preview_state.is_none()
            && !self.transcript_only
            && !self.is_side_document()
            && !self.is_publish_tracker()
            && crate::harness::remote_host(&self.session_id).is_none()
            && !self.session_id.starts_with("startup://draft/remote/")
            && (self.is_pending_session() || !self.session_id.contains("://"))
    }

    /// An untouched session has nothing tied to its folder yet, so it can be
    /// replaced by one in another folder without losing anything. History
    /// must have arrived first: an unloaded transcript also looks empty.
    pub(crate) fn can_switch_directory_in_place(&self) -> bool {
        self.offers_directory_switch()
            && (self.is_pending_session() || self.history_loaded)
            && !self.session_id.starts_with("startup://draft/help/")
            && !self.awaiting_persisted
            && !self.restored_transcript
            && self.provisional_items == 0
            && (self.session_deferred() || self.items.is_empty())
            && self.pending_users.is_empty()
            && !self.has_queued_prompts()
            && !self.activity_active()
    }

    /// Become a draft for a session in `directory`, keeping the editor and
    /// its text. Returns the identity this panel had before.
    pub(crate) fn retarget_draft(
        &mut self,
        request_id: String,
        directory: String,
        cx: &mut Context<Self>,
    ) -> String {
        let previous = std::mem::replace(&mut self.session_id, request_id);
        self.working_dir = Some(directory);
        self.title = "New session".into();
        self.draft_session = super::DraftSession::Deferred;
        self.status = super::DEFERRED_SESSION_STATUS.into();
        self.connection_phase.clear();
        self.history_loaded = false;
        let directory = self.working_dir.as_deref();
        self.input.update(cx, |input, cx| {
            input.set_pending_session(true, cx);
            input.set_working_dir(directory);
        });
        if self.session_id != previous {
            self.change_draft_model_destination(&previous, cx);
        }
        self.load_draft_skills(cx);
        cx.notify();
        previous
    }
}

/// The thin rule between two bar groups.
fn bar_divider() -> gpui::Div {
    div()
        .flex_none()
        .mx(px(BAR_DIVIDER_MARGIN))
        .child(Divider::vertical())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A headless worker panel has no runtime identity, so its record's model
    /// and effort fill the footer. Without this the pills read "Choose model"
    /// and no effort at all, which is what "unset" looked like.
    #[gpui::test]
    fn a_worker_panel_takes_its_model_and_effort_from_its_record(cx: &mut gpui::TestAppContext) {
        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            let mut workspace =
                crate::workspace::Workspace::for_test(crate::learning::Coach::new(), cx);
            workspace.push_test_panel("worker-panel", cx);
            workspace
        });
        let panel = workspace.update(vcx, |workspace, _| workspace.test_panel(0).unwrap());

        let record = jcode_sdk::WorkerMeta {
            model: Some("deepseek-v4.1-flash".into()),
            provider: Some("opencode-go".into()),
            effort: Some("high".into()),
            ..jcode_sdk::WorkerMeta::default()
        };
        let identity = panel.update(vcx, |panel, cx| {
            panel.set_worker_record(Some(record.clone()), cx);
            panel.composer_identity()
        });
        assert_ne!(identity.0, "Choose model", "the record names the model");
        assert!(identity.0.contains("4.1"), "{}", identity.0);
        assert_eq!(identity.1.as_deref(), Some("high"));
        vcx.run_until_parked();
        assert!(
            vcx.debug_bounds("panel-model-effort").is_some(),
            "the effort pill exists once a model is known"
        );

        // The runtime wins once it answers.
        let identity = panel.update(vcx, |panel, cx| {
            panel.model = Some("claude-opus-5-5".into());
            panel.reasoning_effort = Some("max".into());
            panel.set_worker_record(Some(record), cx);
            panel.composer_identity()
        });
        assert!(identity.0.contains("Opus 5.5"), "{}", identity.0);
        assert_eq!(identity.1.as_deref(), Some("max"));
    }

    /// The bar's effort mark is drawn (canvas), not a `◑` glyph: the level's
    /// shape sits in the pill at the shared icon size, and an unknown
    /// level keeps its word instead of inventing a rung.
    #[gpui::test]
    fn the_effort_pill_draws_the_level_at_the_bar_icon_size(cx: &mut gpui::TestAppContext) {
        let (panel, vcx) = cx.add_window_view(|_, cx| Panel::new_preview(PreviewState::Empty, cx));
        for level in ["low", "medium", "high", "xhigh", "max"] {
            panel.update(vcx, |panel, cx| {
                panel.model = Some("gpt-5.6-sol".into());
                panel.provider = Some("openai".into());
                panel.reasoning_effort = Some(level.into());
                cx.notify();
            });
            vcx.run_until_parked();
            let pill = vcx.debug_bounds("panel-model-effort").expect("effort pill");
            let selector: &'static str = Box::leak(format!("effort-icon-{level}").into_boxed_str());
            let icon = vcx
                .debug_bounds(selector)
                .unwrap_or_else(|| panic!("{level} icon"));
            assert!(icon.left() >= pill.left() && icon.right() <= pill.right());
            assert_eq!(icon.size, gpui::size(px(BAR_ICON), px(BAR_ICON)));
        }
        assert!(crate::effort_icon::icon("future", BAR_ICON).is_none());
    }

    #[gpui::test]
    fn the_effort_trigger_is_icon_only_and_leads_the_model(cx: &mut gpui::TestAppContext) {
        let (panel, vcx) = cx.add_window_view(|_, cx| Panel::new_preview(PreviewState::Empty, cx));
        let handle = vcx.update(|window, _| window.window_handle());
        panel.update(vcx, |panel, cx| {
            panel.model = Some("claude-opus-5-5".into());
            panel.provider = Some("anthropic".into());
            panel.reasoning_effort = Some("high".into());
            cx.notify();
        });
        for width in [320., 1000.] {
            vcx.simulate_window_resize(handle, gpui::size(px(width), px(500.)));
            vcx.run_until_parked();
            let model = vcx.debug_bounds("panel-model").unwrap();
            let effort = vcx.debug_bounds("panel-model-effort").unwrap();
            let icon = vcx.debug_bounds("effort-icon-high").unwrap();
            assert!(
                effort.right() <= model.left(),
                "effort sits left of the model"
            );
            assert!(model.size.width >= px(56.));
            // Icon only: no level word widens the trigger.
            assert!(effort.size.width <= px(TAB_HEIGHT + 2.), "width {width}");
            assert!(effort.size.width >= px(BAR_ICON + 6.));
            assert_eq!(model.size.height, px(TAB_HEIGHT));
            assert_eq!(effort.size.height, px(TAB_HEIGHT));
            assert!(icon.left() >= effort.left() && icon.right() <= effort.right());
        }
    }

    #[gpui::test]
    fn the_model_trigger_opens_its_picker_and_effort_opens_a_menu(cx: &mut gpui::TestAppContext) {
        cx.update(crate::input::bind_keys);
        // The effort menu takes the shared `menu` actions, as in the app.
        cx.update(crate::menu::bind_keys);
        let (bridge, commands) = crate::harness::spawn_recording();
        let (panel, vcx) = cx
            .add_window_view(|_, cx| Panel::new("composer-pickers".into(), None, None, bridge, cx));
        vcx.update(|_, cx| Panel::connect_input(&panel, cx));
        panel.update(vcx, |panel, cx| {
            panel.model = Some("claude-opus-5-5".into());
            panel.provider = Some("anthropic".into());
            panel.reasoning_effort = Some("high".into());
            panel.available_models = vec!["anthropic:claude-opus-5-5".into()];
            cx.notify();
        });
        vcx.run_until_parked();

        let model = vcx.debug_bounds("panel-model").unwrap();
        vcx.simulate_click(model.center(), gpui::Modifiers::default());
        for opening in ["mouse", "keyboard"] {
            if opening == "keyboard" {
                vcx.simulate_keystrokes("enter");
                vcx.simulate_event(gpui::KeyUpEvent {
                    keystroke: gpui::Keystroke::parse("enter").unwrap(),
                });
            }
            vcx.run_until_parked();
            vcx.update(|window, cx| {
                let Some((opened, search)) = panel.read(cx).picker_search.as_ref() else {
                    panic!("{opening} did not open the model picker");
                };
                assert!(*opened == PickerKind::Model);
                assert!(search.read(cx).is_focused(window));
            });
            vcx.simulate_keystrokes("escape");
            vcx.run_until_parked();
            vcx.update(|window, cx| {
                let panel = panel.read(cx);
                assert!(panel.picker_search.is_none());
                assert!(panel.picker_triggers[PickerKind::Model as usize].is_focused(window));
            });
        }

        // Effort opens the compact Thinking Effort menu, highlighted while open.
        let effort = vcx.debug_bounds("panel-model-effort").unwrap();
        vcx.simulate_click(effort.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        let menu = vcx
            .debug_bounds("effort-context-menu")
            .expect("effort menu");
        assert!(
            menu.bottom() <= effort.top(),
            "the menu opens above its trigger"
        );
        panel.read_with(vcx, |panel, _| {
            assert!(panel.effort_menu.is_some());
            assert!(
                panel.picker_search.is_none(),
                "effort no longer opens a search"
            );
        });
        vcx.simulate_keystrokes("escape");
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("effort-context-menu").is_none());

        // Clicking toggles; the keyboard picks a level and closes the menu.
        vcx.simulate_click(effort.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("effort-context-menu").is_some());
        while commands.try_recv().is_ok() {}
        vcx.simulate_keystrokes("up enter");
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("effort-context-menu").is_none());
        let mut chosen = None;
        while let Ok(command) = commands.try_recv() {
            if let Command::SessionOperation {
                operation: SessionOperation::SetEffort(level),
                ..
            } = command
            {
                chosen = Some(level);
            }
        }
        let chosen = chosen.expect("a level was requested");
        assert_ne!(chosen, "high", "up moves off the checked level");
    }

    #[gpui::test]
    fn model_search_types_space_with_an_empty_composer(cx: &mut gpui::TestAppContext) {
        cx.update(crate::input::bind_keys);
        cx.update(super::super::shortcuts::bind_keys);
        let (bridge, _) = crate::harness::spawn_recording();
        let (panel, vcx) =
            cx.add_window_view(|_, cx| Panel::new("model-search".into(), None, None, bridge, cx));
        vcx.update(|_, cx| Panel::connect_input(&panel, cx));
        panel.update(vcx, |panel, cx| {
            panel.model = Some("gpt-5.6-sol".into());
            panel.provider = Some("openai".into());
            panel.reasoning_effort = Some("high".into());
            panel.available_models = vec!["openai-oauth:gpt-5.6-sol".into()];
            let route = jcode_sdk::ModelRouteInfo {
                account: None,
                icon: None,
                model: "gpt-5.6-sol".into(),
                provider: "OpenAI".into(),
                api_method: "openai-oauth".into(),
                available: true,
                detail: String::new(),
                usage: None,
                speed_options: Vec::new(),
                reasoning_efforts: None,
            };
            panel.input.update(cx, |input, cx| {
                input.set_model_routes(Vec::new(), &[route], Some("gpt-5.6-sol".into()), cx);
            });
            cx.notify();
        });
        vcx.run_until_parked();
        let trigger = vcx.debug_bounds("panel-model").unwrap();
        vcx.simulate_click(trigger.center(), gpui::Modifiers::default());
        vcx.run_until_parked();

        let search = panel.read_with(vcx, |panel, _| {
            let (kind, search) = panel.picker_search.as_ref().expect("model search opened");
            assert!(*kind == PickerKind::Model);
            search.clone()
        });
        let check_query = |vcx: &mut gpui::VisualTestContext, keys, query| {
            vcx.update(|window, cx| assert!(search.read(cx).is_focused(window)));
            vcx.simulate_keystrokes(keys);
            assert_eq!(
                search.read_with(vcx, |search, _| search.content.to_string()),
                query,
                "typed {keys:?}"
            );
            search.update(vcx, |search, cx| search.set_content(String::new(), cx));
            vcx.run_until_parked();
        };
        check_query(vcx, "a space b", "a b");
        check_query(vcx, "space a", " a");
        check_query(vcx, "shift-space a", " a");

        vcx.simulate_keystrokes("down");
        vcx.run_until_parked();
        check_query(vcx, "a space b", "a b");

        let model = vcx.debug_bounds("slash-command-row-0").unwrap();
        let filter = vcx.debug_bounds("model-picker-filter").unwrap();
        vcx.update(|window, cx| window.simulate_mouse_move(filter.center(), cx));
        vcx.run_until_parked();
        vcx.update(|window, cx| window.simulate_mouse_move(model.center(), cx));
        vcx.run_until_parked();
        let highlighted = vcx.debug_bounds("picker-keyboard-focus").unwrap();
        assert!(model.contains(&highlighted.center()));
        check_query(vcx, "a space b", "a b");

        let effort = vcx.debug_bounds("model-row-effort-0-medium").unwrap();
        vcx.simulate_click(effort.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        check_query(vcx, "a space b", "a b");

        let filter = vcx.debug_bounds("model-picker-filter").unwrap();
        vcx.simulate_click(filter.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        check_query(vcx, "a space b", "a b");
    }

    #[gpui::test]
    fn draft_model_picker_opens_the_filter(cx: &mut gpui::TestAppContext) {
        crate::config::set_hidden_models(&[]).unwrap();
        cx.update(crate::input::bind_keys);
        cx.update(super::super::shortcuts::bind_keys);
        let (bridge, _) = crate::harness::spawn_recording();
        let (panel, vcx) = cx.add_window_view(|_, cx| {
            Panel::new("startup://draft/filter".into(), None, None, bridge, cx)
        });
        vcx.update(|_, cx| Panel::connect_input(&panel, cx));
        let handle = vcx.update(|window, _| window.window_handle());
        vcx.simulate_window_resize(handle, gpui::size(gpui::px(1460.), gpui::px(850.)));
        panel.update(vcx, |panel, cx| {
            panel.retarget_draft("startup://draft/filter".into(), "/tmp".into(), cx);
            let route = |model: &str| jcode_sdk::ModelRouteInfo {
                account: None,
                icon: None,
                model: model.into(),
                provider: "OpenAI".into(),
                api_method: "openai-oauth".into(),
                available: true,
                detail: String::new(),
                usage: None,
                speed_options: Vec::new(),
                reasoning_efforts: None,
            };
            Panel::publish_draft_models(
                Some("gpt-5.6-sol".into()),
                vec![route("gpt-5.6-sol"), route("gpt-6.3-astra")],
                cx,
            );
            panel.seed_draft_models(cx);
        });
        vcx.run_until_parked();
        assert!(panel.read_with(vcx, |panel, _| panel.session_deferred()));
        let editor = vcx.debug_bounds("composer-text-slot").unwrap();
        vcx.simulate_click(editor.center(), Default::default());
        vcx.simulate_input("keep draft");
        vcx.run_until_parked();
        let trigger = vcx.debug_bounds("panel-model").unwrap();
        vcx.simulate_click(trigger.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        vcx.simulate_input("ast");
        vcx.run_until_parked();
        assert!(panel.read_with(vcx, |panel, _| panel.picker_search.is_some()));
        let filter = vcx.debug_bounds("model-picker-filter").expect("filter button");
        vcx.simulate_click(filter.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        assert!(
            panel.read_with(vcx, |panel, _| panel.picker_search.is_some()),
            "picker stayed open"
        );
        assert!(
            vcx.debug_bounds("model-filter-switch-1-on").is_some(),
            "filter stage opened"
        );
    }

    #[gpui::test]
    fn composer_location_shows_basename_and_keeps_full_path_for_hover(
        cx: &mut gpui::TestAppContext,
    ) {
        let (panel, vcx) = cx.add_window_view(|_, cx| Panel::new_preview(PreviewState::Empty, cx));
        panel.update(vcx, |panel, cx| {
            panel.working_dir = Some("/srv/projects/jcode".into());
            cx.notify();
        });
        vcx.run_until_parked();
        let location = vcx
            .debug_bounds("composer-location")
            .expect("location visible");
        assert_eq!(location_label("/srv/projects/jcode"), "jcode");
        vcx.update(|window, cx| window.simulate_mouse_move(location.center(), cx));
        vcx.run_until_parked();
        vcx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("composer-location-tooltip").is_some());
    }

    #[gpui::test]
    fn the_bar_puts_project_left_and_model_controls_right(cx: &mut gpui::TestAppContext) {
        let (panel, vcx) = cx.add_window_view(|_, cx| Panel::new_preview(PreviewState::Empty, cx));
        let handle = vcx.update(|window, _| window.window_handle());
        for width in [240., 480., 1440.] {
            vcx.simulate_window_resize(handle, gpui::size(px(width), px(600.)));
            panel.update(vcx, |panel, cx| {
                panel.model = Some("claude-opus-4-8".into());
                panel.reasoning_effort = Some("high".into());
                panel.provider = Some("anthropic".into());
                panel.auth_method = Some("oauth".into());
                panel.pinned_modes = vec!["selfdev".into(), "swarm".into()];
                panel.working_dir = Some("/srv/projects/jcode".into());
                *panel.items = vec![Item::User("Hello".into())];
                cx.notify();
            });
            vcx.run_until_parked();
            let input = vcx.debug_bounds("prompt-input").unwrap();
            let editor = vcx.debug_bounds("prompt-editor").unwrap();
            let bar = vcx.debug_bounds("composer-tabs").unwrap();
            let mode = vcx.debug_bounds("panel-mode").unwrap();
            let control = vcx.debug_bounds("panel-model-control").unwrap();
            let model = vcx.debug_bounds("panel-model").unwrap();
            let effort = vcx.debug_bounds("panel-model-effort").unwrap();
            let context = vcx.debug_bounds("panel-context-meter").unwrap();
            let voice = vcx.debug_bounds("voice-toggle").unwrap();
            for (name, control) in [("mode", mode), ("model", control), ("context", context)] {
                assert!(
                    control.top() > input.bottom(),
                    "{name} sits below the input at {width}: {control:?} {input:?}"
                );
                assert!(
                    control.left() >= bar.left() && control.right() <= bar.right(),
                    "{name} fits the bar at {width}: {control:?} {bar:?}; trailing {:?} identity {:?} send {:?} meta {:?}",
                    vcx.debug_bounds("composer-trailing"),
                    vcx.debug_bounds("panel-identity"),
                    vcx.debug_bounds("composer-send"),
                    vcx.debug_bounds("panel-meta"),
                );
            }
            // Right side order: context, mode, effort, model.
            assert!(
                context.right() <= mode.left(),
                "context leads mode at {width}"
            );
            assert!(
                mode.right() <= effort.left(),
                "mode leads effort at {width}"
            );
            assert!(
                effort.right() <= model.left(),
                "effort leads the model at {width}"
            );
            assert!(
                voice.left() >= input.left()
                    && voice.right() <= input.right()
                    && voice.top() >= input.top()
                    && voice.bottom() <= input.bottom(),
                "voice sits inside the input at {width}: {voice:?} {input:?}"
            );
            assert!(editor.right() <= voice.left(), "{editor:?} {voice:?}");
            if width >= 480. {
                let location = vcx.debug_bounds("composer-location").unwrap();
                assert!(
                    location.top() > input.bottom(),
                    "location is below the input"
                );
                assert!(
                    location.left() - bar.left() < px(8.),
                    "project leads the bar at {width}: {location:?} {bar:?}"
                );
                assert!(location.right() <= mode.left(), "project precedes mode");
                assert!(
                    input.right() - control.right() < px(48.),
                    "model controls hug the right edge at {width}: {control:?} {input:?}"
                );
            }
        }
    }

    /// Idle: one quiet square Send that fills once there is a draft. A
    /// running turn trades it for Stop inside a spinning ring, and a draft
    /// typed meanwhile brings Send back beside Stop to queue it.
    #[gpui::test]
    fn send_and_stop_follow_the_turn_and_the_draft(cx: &mut gpui::TestAppContext) {
        let (panel, vcx) = cx.add_window_view(|_, cx| {
            Panel::new(
                "composer-send".into(),
                None,
                None,
                crate::harness::spawn_inert(),
                cx,
            )
        });
        let set = |vcx: &mut gpui::VisualTestContext, status: &str, draft: &str| {
            panel.update(vcx, |panel, cx| {
                panel.status = status.into();
                panel
                    .input
                    .update(cx, |input, cx| input.set_content(draft.into(), cx));
                cx.notify();
            });
            vcx.run_until_parked();
        };
        for (status, draft, send, stop) in [
            ("idle", "", true, false),
            ("idle", "Hello", true, false),
            ("running", "", false, true),
            ("running", "Next", true, true),
        ] {
            set(vcx, status, draft);
            let send_bounds = vcx.debug_bounds("composer-send");
            let stop_bounds = vcx.debug_bounds("composer-stop");
            assert_eq!(send_bounds.is_some(), send, "{status} {draft:?} send");
            assert_eq!(stop_bounds.is_some(), stop, "{status} {draft:?} stop");
            assert_eq!(
                vcx.debug_bounds("composer-stop-ring").is_some(),
                stop,
                "the ring marks a running turn"
            );
            for bounds in send_bounds.iter().chain(stop_bounds.iter()) {
                assert_eq!(bounds.size, gpui::size(px(TAB_HEIGHT), px(TAB_HEIGHT)));
            }
            if let (Some(send), Some(stop)) = (send_bounds, stop_bounds) {
                assert!(stop.right() <= send.left(), "Stop leads the queued Send");
            }
        }
    }

    /// The Send beside Stop says "Queue message", so clicking it queues the
    /// draft behind the running turn instead of steering it into the turn.
    #[gpui::test]
    fn send_while_running_queues_the_draft(cx: &mut gpui::TestAppContext) {
        let (bridge, commands) = crate::harness::spawn_recording();
        let (panel, vcx) = cx.add_window_view(|_, cx| {
            let mut panel = Panel::new("composer-queue".into(), None, None, bridge, cx);
            panel.history_loaded = true;
            panel.status = "running".into();
            panel
        });
        vcx.update(|_, cx| Panel::connect_input(&panel, cx));
        panel.update(vcx, |panel, cx| {
            // A queue snapshot marks the daemon queue as supported.
            let queued: jcode_sdk::ApiEvent = serde_json::from_value(serde_json::json!({
                "ev": "queued_prompts",
                "session_id": "composer-queue",
                "prompts": [],
            }))
            .unwrap();
            panel.apply(&queued, cx);
            panel
                .input
                .update(cx, |input, cx| input.set_content("Next".into(), cx));
            cx.notify();
        });
        vcx.run_until_parked();
        assert!(
            vcx.debug_bounds("composer-stop").is_some(),
            "a turn is running"
        );
        let send = vcx.debug_bounds("composer-send").expect("queue send");
        vcx.simulate_click(send.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        let prompt = std::iter::from_fn(|| commands.try_recv().ok())
            .find_map(|command| match command {
                Command::QueuePrompt { prompt, .. } => Some(prompt),
                _ => None,
            })
            .expect("the draft reaches the daemon queue");
        assert_eq!(prompt.content, "Next");
        assert_eq!(prompt.mode, jcode_sdk::api::QueuedPromptMode::Queue);
        panel.read_with(vcx, |panel, cx| {
            assert!(panel.input.read(cx).content.is_empty());
        });
    }

    /// Speed lives in the model picker, not the bar, even when the route
    /// offers an accelerated tier.
    #[gpui::test]
    fn the_bar_leaves_speed_to_the_model_picker(cx: &mut gpui::TestAppContext) {
        use jcode_provider_core::{SpeedAvailability, SpeedMode, SpeedOption};
        let (bridge, _commands) = crate::harness::spawn_recording();
        let (panel, vcx) =
            cx.add_window_view(|_, cx| Panel::new("composer-speed".into(), None, None, bridge, cx));
        let options = [SpeedOption {
            mode: SpeedMode::Fast,
            availability: SpeedAvailability::Available,
            reason: None,
        }];
        panel.update(vcx, |panel, cx| {
            panel.model = Some("claude-opus-5-5".into());
            panel.provider = Some("anthropic".into());
            panel.update_speed(SpeedMode::Fast, &options, cx);
            cx.notify();
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("panel-model-speed").is_none());
        // Fast shows only as a small mark inside the model trigger.
        let mark = vcx.debug_bounds("speed-mode-Fast").expect("fast mark");
        let model = vcx.debug_bounds("panel-model").expect("model trigger");
        assert!(model.contains(&mark.center()));
    }

    /// The model trigger keeps the same padding and place whether its pane
    /// owns focus or not, with or without the effort icon beside it.
    #[gpui::test]
    fn the_model_pill_keeps_its_inset_when_the_pane_loses_focus(cx: &mut gpui::TestAppContext) {
        let (panel, vcx) = cx.add_window_view(|_, cx| Panel::new_preview(PreviewState::Empty, cx));
        panel.update(vcx, |panel, cx| {
            panel.provider = Some("openai".into());
            panel.model = Some("gpt-6.2-sol".into());
            cx.notify();
        });
        for joined in [false, true] {
            let mut focused_bounds = None;
            for focused in [true, false] {
                panel.update(vcx, |panel, cx| {
                    panel.reasoning_effort = joined.then(|| "high".into());
                    panel.set_surface_focused(focused, cx);
                    cx.notify();
                });
                vcx.run_until_parked();
                let pill = vcx.debug_bounds("panel-model").expect("model pill");
                let name = vcx.debug_bounds("panel-model-name").expect("model name");
                assert!(
                    name.left() - pill.left() >= px(5.),
                    "focused={focused}: the label keeps its left padding: {name:?} in {pill:?}"
                );
                assert!(
                    pill.right() - name.right() >= px(5.),
                    "focused={focused} joined={joined}: expected right padding: {name:?} in {pill:?}"
                );
                match focused_bounds {
                    None => focused_bounds = Some((pill, name)),
                    Some(bounds) => assert_eq!((pill, name), bounds, "focus does not move the row"),
                }
            }
        }
    }

    fn claude_routes(labels: &[&str], icons: bool) -> Vec<jcode_sdk::ModelRouteInfo> {
        labels
            .iter()
            .map(|label| jcode_sdk::ModelRouteInfo {
                account: Some(format!("claude:{label}")),
                icon: icons.then(|| jcode_session_types::account_icon::account_icon(label, None)),
                speed_options: Vec::new(),
                reasoning_efforts: None,
                model: "claude-opus-4-8".into(),
                provider: "Anthropic".into(),
                api_method: format!("claude-oauth@{label}"),
                available: true,
                detail: String::new(),
                usage: None,
            })
            .collect()
    }

    /// With several accounts of the provider the chip names the serving one by
    /// its icon, before the model; with one account it stays the bare model.
    /// The chip never wraps: the name truncates, the icon stays on its line.
    #[gpui::test]
    fn the_model_chip_leads_with_the_serving_accounts_icon_only_among_several(
        cx: &mut gpui::TestAppContext,
    ) {
        let (panel, vcx) = cx.add_window_view(|_, cx| Panel::new_preview(PreviewState::Empty, cx));
        for (labels, shows_icon) in [
            (&["claude-fox"][..], false),
            (&["claude-otter", "claude-fox"][..], true),
        ] {
            panel.update(vcx, |panel, cx| {
                // The runtime names its provider differently from the catalog.
                panel.provider = Some("Claude".into());
                panel.model = Some("claude-opus-4-8".into());
                panel.account_label = Some("claude-otter".into());
                panel.input.update(cx, |input, cx| {
                    input.set_model_routes(
                        Vec::new(),
                        &claude_routes(labels, labels.len() > 1),
                        Some("claude-opus-4-8".into()),
                        cx,
                    )
                });
                cx.notify();
            });
            vcx.run_until_parked();
            let pill = vcx.debug_bounds("panel-model").expect("model pill");
            let name = vcx.debug_bounds("panel-model-name").expect("model name");
            match vcx.debug_bounds("panel-model-account-icon") {
                Some(icon) => {
                    assert!(shows_icon, "one account shows no icon");
                    assert!(icon.right() <= name.left(), "icon first: {icon:?} {name:?}");
                    assert!(icon.left() >= pill.left() && icon.right() <= pill.right());
                    assert!(
                        icon.top() < name.bottom() && name.top() < icon.bottom(),
                        "icon and model share one line"
                    );
                }
                None => assert!(
                    !shows_icon,
                    "several accounts show the serving account's icon"
                ),
            }
        }
    }

    /// The trigger reads `route / model`, as the user's reference does: the
    /// serving account's icon and the routing mark form one group, then a
    /// slash, then the model's mark and name. Without routing or an account
    /// icon there is no route to name, so the model stands alone.
    #[gpui::test]
    fn the_model_trigger_reads_route_slash_model(cx: &mut gpui::TestAppContext) {
        let (panel, vcx) = cx.add_window_view(|_, cx| Panel::new_preview(PreviewState::Empty, cx));
        let left_to_right = |vcx: &mut gpui::VisualTestContext, selectors: &[&'static str]| {
            let pill = vcx.debug_bounds("panel-model").expect("model pill");
            let bounds: Vec<_> = selectors
                .iter()
                .map(|selector| vcx.debug_bounds(selector).expect(selector))
                .collect();
            for (selector, part) in selectors.iter().zip(&bounds) {
                assert!(
                    pill.contains(&part.center()),
                    "{selector} sits inside the one trigger: {part:?} in {pill:?}"
                );
            }
            for pair in bounds.windows(2) {
                assert!(
                    pair[0].right() <= pair[1].left(),
                    "{selectors:?}: {bounds:?}"
                );
            }
        };

        // No routing data and one account: the model alone, with its mark.
        panel.update(vcx, |panel, cx| {
            panel.provider = Some("OpenRouter".into());
            panel.model = Some("openai/gpt-6.2-sol".into());
            cx.notify();
        });
        vcx.run_until_parked();
        left_to_right(vcx, &["panel-model-mark", "panel-model-name"]);
        assert!(vcx.debug_bounds("panel-model-route").is_none());
        assert!(vcx.debug_bounds("panel-model-route-slash").is_none());

        // Routing reported for this machine's session: the routing mark
        // leads, then the slash.
        panel.update(vcx, |panel, cx| {
            panel.provider = Some("Claude".into());
            panel.model = Some("claude-opus-4-8".into());
            panel.account_label = Some("claude-otter".into());
            panel.routing_chip = crate::routing::RoutingChip::new(
                "claude:claude-otter".into(),
                "priority 1".into(),
                Vec::new(),
            );
            cx.notify();
        });
        vcx.run_until_parked();
        left_to_right(
            vcx,
            &[
                "panel-model-route-icon",
                "panel-model-route-slash",
                "panel-model-mark",
                "panel-model-name",
            ],
        );
        assert!(vcx.debug_bounds("panel-model-account-icon").is_none());

        // Several accounts: the account's icon joins the routing mark.
        panel.update(vcx, |panel, cx| {
            panel.input.update(cx, |input, cx| {
                input.set_model_routes(
                    Vec::new(),
                    &claude_routes(&["claude-otter", "claude-fox"], true),
                    Some("claude-opus-4-8".into()),
                    cx,
                )
            });
            cx.notify();
        });
        vcx.run_until_parked();
        left_to_right(
            vcx,
            &[
                "panel-model-account-icon",
                "panel-model-route-icon",
                "panel-model-route-slash",
                "panel-model-mark",
                "panel-model-name",
            ],
        );
        let route = vcx.debug_bounds("panel-model-route").expect("route group");
        for part in ["panel-model-account-icon", "panel-model-route-icon"] {
            let part = vcx.debug_bounds(part).unwrap();
            assert!(route.contains(&part.center()), "{part:?} in {route:?}");
        }
    }

    /// The routing status names the serving account when the runtime does not.
    #[gpui::test]
    fn the_routing_chips_account_picks_the_icon_in_the_model_chip(cx: &mut gpui::TestAppContext) {
        let (panel, vcx) = cx.add_window_view(|_, cx| Panel::new_preview(PreviewState::Empty, cx));
        panel.update(vcx, |panel, cx| {
            panel.provider = Some("Anthropic".into());
            panel.model = Some("claude-opus-4-8".into());
            panel.input.update(cx, |input, cx| {
                input.set_model_routes(
                    Vec::new(),
                    &claude_routes(&["claude-otter", "claude-fox"], true),
                    Some("claude-opus-4-8".into()),
                    cx,
                )
            });
            panel.routing_chip = crate::routing::RoutingChip::new(
                "claude:claude-fox".into(),
                "priority 1".into(),
                Vec::new(),
            );
            cx.notify();
        });
        vcx.run_until_parked();
        panel.read_with(vcx, |panel, cx| {
            assert_eq!(panel.serving_account_icon(cx).as_deref(), Some("🦊"));
        });
        assert!(vcx.debug_bounds("panel-model-account-icon").is_some());
    }

    #[gpui::test]
    fn paired_attach_shows_the_named_account_without_a_routing_alert(
        cx: &mut gpui::TestAppContext,
    ) {
        let (panel, vcx) = cx.add_window_view(|_, cx| Panel::new_preview(PreviewState::Empty, cx));
        let session_id = crate::harness::remote_session_id(
            "paired:0123456789abcdef0123456789abcdef",
            "session_fox_1_a",
        );
        panel.update(vcx, |panel, cx| {
            panel.session_id = session_id.clone();
            panel.apply(
                &jcode_sdk::ApiEvent::RuntimeInfo {
                    session_id,
                    provider: Some("Anthropic".into()),
                    model: Some("claude-opus-4-8".into()),
                    account_label: Some("claude-otter".into()),
                    auth_method: Some("oauth".into()),
                    reasoning_effort: None,
                    routes: claude_routes(&["claude-otter"], false),
                    speed_mode: Default::default(),
                    speed_options: Vec::new(),
                },
                cx,
            );
            assert!(panel.routing_chip.is_none());
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("composer-serving-account").is_some());
    }
}
