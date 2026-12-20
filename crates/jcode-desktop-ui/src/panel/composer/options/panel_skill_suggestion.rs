//! Skill advice from the daemon: the suggestion row directly above the
//! composer, and each pinned mode's state in the picker.
//!
//! The daemon sends a whole snapshot on every change. Both views read it
//! from [`crate::skill_advice::SessionAdvice`]; nothing here is per mode.
use super::chrome::BAR_ICON;
use super::*;
use crate::components::styles::TextSize;
use crate::components::{Button, ButtonStyle, Tooltip};
use crate::skill_advice::{SessionAdvice, SuggestionAction};
use gpui::{AnyElement, ElementId};

#[cfg(test)]
#[path = "panel_skill_suggestion_tests.rs"]
mod tests;

/// Focuses the suggestion row from the composer, as in the TUI.
pub(crate) const FOCUS_CHORD: &str = "alt-s";
const FOCUS_HINT: &str = if cfg!(target_os = "macos") {
    "⌥S"
} else {
    "Alt+S"
};
/// The row is one control tall, so it never wraps or grows.
const ROW_HEIGHT: f32 = 24.;

/// The row's buttons, left to right, with the plain key each one also takes
/// while the row has the keyboard.
const ACTIONS: [(SuggestionAction, &str, &str, Option<&str>); 3] = [
    (SuggestionAction::Run, "Run", "Start this skill", None),
    (
        SuggestionAction::Dismiss,
        "Dismiss",
        "Not now. It is not offered again for this task",
        Some("d"),
    ),
    (
        SuggestionAction::Mute,
        "Mute",
        "Stop skill suggestions for this session",
        Some("m"),
    ),
];

pub(super) struct SuggestionRow {
    advice: SessionAdvice,
    /// One handle per [`ACTIONS`] entry.
    focus: [FocusHandle; 3],
}

impl SuggestionRow {
    pub(super) fn new(cx: &mut App) -> Self {
        Self {
            advice: SessionAdvice::default(),
            focus: std::array::from_fn(|_| cx.focus_handle()),
        }
    }

    /// Take the advice snapshot `event` carries, if any.
    pub(super) fn observe(&mut self, event: &ApiEvent) -> bool {
        self.advice.observe(event)
    }

    pub(super) fn mode_state(&self, mode: &str) -> Option<&jcode_sdk::api::ModeState> {
        self.advice.mode_state(mode)
    }

    /// What the row and the bar show, for Desktop control.
    pub(super) fn control_state(&self) -> serde_json::Value {
        serde_json::json!({
            "suggestion": self.advice.suggestion(),
            "mode_states": self.advice.mode_states(),
        })
    }

    fn has_focus(&self, window: &Window) -> bool {
        self.focus.iter().any(|handle| handle.is_focused(window))
    }
}

impl Panel {
    /// Answer the shown suggestion with `skill_suggestion`. The row hides
    /// now, not when the daemon's next snapshot arrives. Run is `accept`: the
    /// daemon queues the turn itself, so the draft is never touched.
    pub(super) fn answer_skill_suggestion(
        &mut self,
        action: SuggestionAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let had_focus = self.skill_suggestion.has_focus(window);
        let Some(args) = self.skill_suggestion.advice.answer(action) else {
            return;
        };
        self.bridge.send(Command::RuntimeCommand {
            session_id: self.session_id.clone(),
            command: jcode_sdk::api::RuntimeCommand::SkillSuggestion,
            args,
        });
        if had_focus {
            self.focus_input(window, cx);
        }
        cx.notify();
    }

    /// The daemon could not queue the accepted suggestion.
    /// Show the row again so the user can retry, with the daemon's reason.
    pub(crate) fn skill_accept_refused(
        &mut self,
        suggestion_id: &str,
        reason: String,
        cx: &mut Context<Self>,
    ) {
        self.skill_suggestion.advice.refused(suggestion_id);
        self.effort_notice(reason, cx);
        cx.notify();
    }

    /// Give the keyboard to the row's Run button. False when no row shows.
    pub(super) fn focus_skill_suggestion(&self, window: &mut Window, cx: &mut App) -> bool {
        if self.skill_suggestion.advice.suggestion().is_none() {
            return false;
        }
        window.focus(&self.skill_suggestion.focus[0], cx);
        true
    }

    /// Keys while a row button has the keyboard: arrows move between the
    /// buttons like the ask card's option rows, Enter or Space presses the
    /// focused one, `d` dismisses, `m` mutes and Escape returns to the draft.
    fn skill_suggestion_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = &event.keystroke;
        if key.modifiers != gpui::Modifiers::default() {
            return;
        }
        let rows = &self.skill_suggestion.focus;
        let peer = match key.key.as_str() {
            "right" | "down" => crate::keyboard::row_peer(rows, true, window, cx),
            "left" | "up" => crate::keyboard::row_peer(rows, false, window, cx),
            _ => None,
        };
        if let Some(peer) = peer {
            window.focus(&peer, cx);
        } else if key.key == "escape" {
            self.focus_input(window, cx);
        } else if let Some((action, ..)) = ACTIONS
            .iter()
            .find(|(.., shortcut)| *shortcut == Some(key.key.as_str()))
        {
            self.answer_skill_suggestion(*action, window, cx);
        } else {
            return;
        }
        cx.stop_propagation();
    }

    /// One row above the composer: the skill's icon, `/<skill>`, the reason
    /// cut with an ellipsis, then Run, Dismiss and Mute.
    pub(super) fn render_skill_suggestion(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let suggestion = self.skill_suggestion.advice.suggestion()?;
        let theme = Theme::global();
        let skill = suggestion.skill.clone();
        let icon = crate::mode_catalog::icon(&skill, self.mode_catalog.get(&skill));
        let package = self
            .mode_catalog
            .get(&skill)
            .map(crate::mode_catalog::ModeMetadata::origin)
            .filter(|origin| *origin != "Skill");
        let description = self
            .skills
            .iter()
            .find(|(name, _)| name == &skill)
            .map(|(_, description)| description.clone())
            .filter(|text| !text.is_empty());
        let tip = Tooltip::rows(
            package.map_or_else(|| format!("/{skill}"), |name| format!("/{skill} · {name}")),
            description
                .into_iter()
                .chain([format!("Why suggested — {}", suggestion.reason)]),
        )
        .max_width(px(380.))
        .debug_selector("skill-advice-tooltip");
        let buttons = ACTIONS.iter().zip(&self.skill_suggestion.focus).map(
            |((action, label, tip, shortcut), focus)| {
                let action = *action;
                let tip = Tooltip::text(*tip);
                let tip = match (action, shortcut) {
                    (SuggestionAction::Run, _) => tip.key_hint(FOCUS_HINT),
                    (_, Some(key)) => tip.key_hint(key.to_uppercase()),
                    (_, None) => tip,
                };
                let glyph: &'static [u8] = match action {
                    SuggestionAction::Run => {
                        include_bytes!("../../../../../../assets/icons/skill-run.svg")
                    }
                    SuggestionAction::Dismiss => {
                        include_bytes!("../../../../../../assets/icons/close.svg")
                    }
                    SuggestionAction::Mute => {
                        include_bytes!("../../../../../../assets/icons/skill-mute.svg")
                    }
                };
                Button::unlabeled(
                    ElementId::Name(format!("skill-suggestion-{}", label.to_lowercase()).into()),
                    *label,
                )
                .icon(glyph)
                .icon_size(px(14.))
                .size(px(22.))
                .px_0()
                .button_style(if action == SuggestionAction::Run {
                    ButtonStyle::Accent
                } else {
                    ButtonStyle::Ghost
                })
                .text_size(TextSize::XSmall)
                .debug_selector(format!("skill-suggestion-{}", label.to_lowercase()))
                .track_focus(focus)
                .flex_none()
                .relative()
                .children(crate::fixture_control_targets::marker(
                    || format!("skill-suggestion-{}", label.to_lowercase()),
                    || Some(self.session_id.clone()),
                ))
                .tooltip(tip)
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.answer_skill_suggestion(action, window, cx);
                }))
            },
        );
        Some(
            div()
                .id("skill-suggestion")
                .debug_selector(|| "skill-suggestion".into())
                .role(gpui::Role::Group)
                .aria_label(format!("Suggested skill /{skill}"))
                .w_full()
                .min_w_0()
                .h(px(ROW_HEIGHT))
                .flex_none()
                .mb(px(4.))
                .px_1()
                .flex()
                .flex_nowrap()
                .items_center()
                .gap(px(6.))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_size(TextSize::Small.px())
                .text_color(theme.composer_secondary())
                .on_key_down(cx.listener(Self::skill_suggestion_key))
                .child(
                    div()
                        .id("skill-suggestion-info")
                        .relative()
                        .children(crate::fixture_control_targets::marker(
                            || "hover:skill-suggestion-info".into(),
                            || Some(self.session_id.clone()),
                        ))
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap_1()
                        .hoverable_tooltip(tip.builder())
                        .child(icon.render(BAR_ICON, icon.tint(theme)))
                        .child(
                            div()
                                .debug_selector(|| "skill-suggestion-skill".into())
                                .max_w(relative(0.55))
                                .min_w_0()
                                .truncate()
                                .text_color(theme.TEXT)
                                .child(format!("/{skill}")),
                        )
                        .children(package.map(|name| {
                            div()
                                .debug_selector(|| "skill-suggestion-package".into())
                                .flex_none()
                                .px_1()
                                .rounded(crate::components::styles::Radius::SM)
                                .bg(theme.TEXT_DIM.opacity(0.10))
                                .text_size(TextSize::XSmall.px())
                                .child(name.to_owned())
                        }))
                        .child(
                            div()
                                .debug_selector(|| "skill-suggestion-reason".into())
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(suggestion.reason.clone()),
                        ),
                )
                .children(buttons)
                .into_any_element(),
        )
    }
}
