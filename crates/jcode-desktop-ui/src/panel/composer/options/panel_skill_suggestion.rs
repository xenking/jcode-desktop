//! Skill advice from the daemon: the suggestion row directly above the
//! composer, and each pinned mode's state beside its icon in the bar.
//!
//! The daemon sends a whole snapshot on every change. Both views read it
//! from [`crate::skill_advice::SessionAdvice`]; nothing here is per mode.
use super::*;
use super::chrome::BAR_ICON;
use crate::components::styles::TextSize;
use crate::components::{Button, ButtonStyle, Tooltip};
use crate::skill_advice::{SessionAdvice, SuggestionAction, SuggestionRequest};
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
    pub(super) fn apply_skill_advice(
        &mut self,
        advice: jcode_sdk::api::SkillAdvice,
        cx: &mut Context<Self>,
    ) {
        self.skill_suggestion.advice.replace(advice);
        cx.notify();
    }

    /// `data.skill_advice` of `skills`, or the whole reply of `skill_suggestion`.
    pub(super) fn apply_skill_advice_payload(
        &mut self,
        payload: Option<&serde_json::Value>,
        cx: &mut Context<Self>,
    ) {
        if self.skill_suggestion.advice.replace_from_payload(payload) {
            cx.notify();
        }
    }

    /// Answer the shown suggestion. The row hides now, not when the daemon's
    /// next snapshot arrives. Run takes the typed `/<skill>` path, so the
    /// draft stays in the composer.
    pub(super) fn answer_skill_suggestion(
        &mut self,
        action: SuggestionAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let had_focus = self.skill_suggestion.has_focus(window);
        let Some(request) = self.skill_suggestion.advice.answer(action) else {
            return;
        };
        match request {
            SuggestionRequest::Invoke { skill } => {
                self.handle_slash_command(&format!("/{skill}"), cx);
            }
            SuggestionRequest::SkillSuggestion { args } => {
                self.bridge.send(Command::RuntimeCommand {
                    session_id: self.session_id.clone(),
                    command: jcode_sdk::api::RuntimeCommand::SkillSuggestion,
                    args,
                });
            }
        }
        if had_focus {
            self.focus_input(window, cx);
        }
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
        let buttons = ACTIONS.iter().zip(&self.skill_suggestion.focus).map(
            |((action, label, tip, shortcut), focus)| {
                let action = *action;
                let tip = Tooltip::text(*tip);
                let tip = match (action, shortcut) {
                    (SuggestionAction::Run, _) => tip.key_hint(FOCUS_HINT),
                    (_, Some(key)) => tip.key_hint(key.to_uppercase()),
                    (_, None) => tip,
                };
                Button::new(
                    ElementId::Name(format!("skill-suggestion-{}", label.to_lowercase()).into()),
                    *label,
                )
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
                .child(icon.render(BAR_ICON, icon.tint(theme)))
                .child(
                    div()
                        .debug_selector(|| "skill-suggestion-skill".into())
                        .flex_none()
                        .text_color(theme.TEXT)
                        .child(format!("/{skill}")),
                )
                .child(
                    div()
                        .debug_selector(|| "skill-suggestion-reason".into())
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(suggestion.reason.clone()),
                )
                .children(buttons)
                .into_any_element(),
        )
    }

    /// A pinned mode's current state for the bar: its icon, then its label.
    /// `None` when the mode reports no state, so it looks as it always did.
    pub(super) fn render_mode_state(&self, mode: &str, ink: gpui::Rgba) -> Option<AnyElement> {
        let state = self.skill_suggestion.mode_state(mode)?;
        let mark = crate::mode_catalog::state_mark(state.icon.as_deref()).map(|mark| match mark {
            crate::mode_catalog::StateMark::Glyph(glyph) => div()
                .debug_selector(move || format!("panel-mode-state-glyph-{}", glyph.name()))
                .flex_none()
                .flex()
                .child(glyph.render(BAR_ICON, ink))
                .into_any_element(),
            crate::mode_catalog::StateMark::Text(text) => div()
                .debug_selector(|| "panel-mode-state-text".into())
                .flex_none()
                .child(text)
                .into_any_element(),
        });
        let mode = mode.to_owned();
        Some(
            div()
                .debug_selector(move || format!("panel-mode-state-{mode}"))
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(3.))
                .children(mark)
                .child(
                    div()
                        .debug_selector(|| "panel-mode-state-label".into())
                        .min_w_0()
                        .truncate()
                        .child(state.label.clone()),
                )
                .into_any_element(),
        )
    }
}
