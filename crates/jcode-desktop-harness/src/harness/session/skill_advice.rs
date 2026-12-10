//! Skill advice for one session: the daemon's last `skill_advice` snapshot
//! plus the suggestions the user already acted on in this client.
//!
//! The daemon sends the whole snapshot on every change, so a new one replaces
//! the old copy. A daemon that predates the feature never sends one, which
//! reads as the default: nothing to suggest and no mode states.
//! See `docs/SKILL_SUGGESTIONS.md` in the jcode repository.

use jcode_sdk::ApiEvent;
use jcode_sdk::api::{ModeState, RuntimeCommand, SkillAdvice, SkillSuggestion};

/// A user's answer to the suggestion row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SuggestionAction {
    Run,
    Dismiss,
    Mute,
}

/// What the client sends for a [`SuggestionAction`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SuggestionRequest {
    /// Start the skill through the client's typed `/<skill>` path.
    Invoke { skill: String },
    /// Send the `skill_suggestion` runtime command with these arguments.
    SkillSuggestion { args: Vec<String> },
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SessionAdvice {
    snapshot: SkillAdvice,
    /// Suggestions the user ran, dismissed or muted here. They stay hidden
    /// even if a snapshot sent before the daemon saw the action still names
    /// them. Ids are unique per suggestion, so this never hides a new one.
    answered: Vec<String>,
}

impl SessionAdvice {
    /// Take the snapshot `event` carries, if any: a `skill_advice` event,
    /// `data.skill_advice` of a `skills` reply, or the whole `data` of a
    /// `skill_suggestion` reply. Returns whether the snapshot was replaced.
    /// An older daemon's `skills` reply has no snapshot, and a malformed one
    /// is logged; both keep the current snapshot.
    pub fn observe(&mut self, event: &ApiEvent) -> bool {
        let payload = match event {
            ApiEvent::SkillAdvice { advice, .. } => {
                self.snapshot = advice.clone();
                return true;
            }
            ApiEvent::RuntimeCommandResult {
                command: RuntimeCommand::Skills,
                data,
                ..
            } => data.get("skill_advice"),
            ApiEvent::RuntimeCommandResult {
                command: RuntimeCommand::SkillSuggestion,
                data,
                ..
            } => Some(data),
            _ => None,
        };
        let Some(payload) = payload else {
            return false;
        };
        match serde_json::from_value(payload.clone()) {
            Ok(snapshot) => {
                self.snapshot = snapshot;
                true
            }
            Err(error) => {
                log::warn!("ignoring malformed skill advice: {error}");
                false
            }
        }
    }

    /// The suggestion to show, if any.
    pub fn suggestion(&self) -> Option<&SkillSuggestion> {
        self.snapshot
            .suggestion
            .as_ref()
            .filter(|suggestion| !self.snapshot.muted && !self.answered.contains(&suggestion.id))
    }

    /// Every pinned mode with a current state, in pin order.
    pub fn mode_states(&self) -> &[ModeState] {
        &self.snapshot.mode_states
    }

    /// The current state of pinned mode `mode`, if it declares one.
    pub fn mode_state(&self, mode: &str) -> Option<&ModeState> {
        self.mode_states().iter().find(|state| state.mode == mode)
    }

    /// Answer the shown suggestion. It hides at once; the returned request is
    /// what the client must send. `None` when nothing is shown.
    pub fn answer(&mut self, action: SuggestionAction) -> Option<SuggestionRequest> {
        let suggestion = self.suggestion()?.clone();
        self.answered.push(suggestion.id.clone());
        let dismiss = |mute: bool| {
            let mut args = vec!["dismiss".to_owned(), suggestion.id.clone()];
            if mute {
                args.push("--mute".to_owned());
            }
            SuggestionRequest::SkillSuggestion { args }
        };
        Some(match action {
            SuggestionAction::Run => SuggestionRequest::Invoke {
                skill: suggestion.skill,
            },
            SuggestionAction::Dismiss => dismiss(false),
            SuggestionAction::Mute => dismiss(true),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jcode_sdk::api::ModeStateSource;
    use serde_json::json;

    fn event(fields: serde_json::Value) -> ApiEvent {
        let mut event = json!({"v": 1, "ev": "skill_advice", "session_id": "session_abc"});
        event
            .as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        serde_json::from_value(event).unwrap()
    }

    fn reply(command: RuntimeCommand, data: serde_json::Value) -> ApiEvent {
        ApiEvent::RuntimeCommandResult {
            session_id: "session_abc".into(),
            command,
            data,
            message: String::new(),
        }
    }

    fn full() -> ApiEvent {
        event(json!({
            "suggestion": {"id": "sug-3", "skill": "review-helper",
                "reason": "The parser is done and untested.", "is_mode": false},
            "mode_states": [{"mode": "flow-mode", "state": "build", "label": "Building",
                "icon": "🔨", "source": "todo"}],
            "muted": false
        }))
    }

    fn observed(events: &[ApiEvent]) -> SessionAdvice {
        let mut advice = SessionAdvice::default();
        for event in events {
            advice.observe(event);
        }
        advice
    }

    #[test]
    fn the_contract_event_parses_whole() {
        let advice = observed(&[full()]);
        let suggestion = advice.suggestion().unwrap();
        assert_eq!(
            (suggestion.id.as_str(), suggestion.skill.as_str()),
            ("sug-3", "review-helper")
        );
        assert_eq!(suggestion.reason, "The parser is done and untested.");
        assert!(!suggestion.is_mode);
        let state = advice.mode_state("flow-mode").unwrap();
        assert_eq!(
            (state.state.as_str(), state.label.as_str(), state.icon.as_deref()),
            ("build", "Building", Some("🔨"))
        );
        assert_eq!(state.source, ModeStateSource::Todo);
        assert!(advice.mode_state("other-mode").is_none());
    }

    #[test]
    fn the_empty_event_and_a_silent_daemon_show_nothing() {
        let empty = event(json!({"suggestion": null, "mode_states": [], "muted": false}));
        let advice = observed(&[empty]);
        assert_eq!(advice, SessionAdvice::default());
        assert!(advice.suggestion().is_none());
        assert!(advice.mode_state("flow-mode").is_none());
        // A daemon that predates the feature sends no event and no field.
        let mut silent = SessionAdvice::default();
        let skills = reply(
            RuntimeCommand::Skills,
            json!({"skills": [], "pinned_skills": ["flow-mode"]}),
        );
        assert!(!silent.observe(&skills));
        assert_eq!(silent, SessionAdvice::default());
        // Other events never touch advice.
        assert!(!silent.observe(&reply(RuntimeCommand::Mode, json!({"suggestion": null}))));
    }

    #[test]
    fn unknown_fields_are_ignored() {
        let advice = observed(&[event(json!({
            "future": {"x": 1},
            "suggestion": {"id": "sug-1", "skill": "a", "reason": "", "is_mode": true, "score": 9},
            "mode_states": [{"mode": "m", "state": "plan", "label": "plan", "source": "judge",
                "color": "red"}],
            "muted": false}))]);
        assert_eq!(advice.suggestion().unwrap().skill, "a");
        assert_eq!(advice.mode_state("m").unwrap().icon, None);
        let mut session = SessionAdvice::default();
        let skills = reply(
            RuntimeCommand::Skills,
            json!({"skills": [], "skill_advice": {
                "suggestion": {"id": "sug-2", "skill": "a", "reason": "", "is_mode": false},
                "mode_states": [], "muted": true, "later": []}}),
        );
        assert!(session.observe(&skills));
        assert!(session.suggestion().is_none(), "muted, so nothing shows");
    }

    #[test]
    fn a_new_snapshot_replaces_the_old_one_never_merges() {
        let mut advice = observed(&[full()]);
        assert!(advice.observe(&event(json!({
            "suggestion": null,
            "mode_states": [{"mode": "other-mode", "state": "plan", "label": "Planning",
                "source": "judge"}]}))));
        assert!(advice.suggestion().is_none(), "the old suggestion is gone");
        assert!(advice.mode_state("flow-mode").is_none(), "the old state is gone");
        assert_eq!(advice.mode_state("other-mode").unwrap().label, "Planning");
        // The `skill_suggestion` reply carries the snapshot as `data` itself.
        assert!(advice.observe(&reply(
            RuntimeCommand::SkillSuggestion,
            json!({"suggestion": null, "mode_states": [], "muted": true, "changed": true}),
        )));
        assert!(advice.mode_states().is_empty());
    }

    #[test]
    fn a_malformed_payload_keeps_the_last_good_snapshot() {
        let mut advice = observed(&[full()]);
        assert!(!advice.observe(&reply(
            RuntimeCommand::Skills,
            json!({"skill_advice": {"suggestion": {"skill": "no-id"}}}),
        )));
        assert_eq!(advice.suggestion().unwrap().id, "sug-3");
    }

    #[test]
    fn a_muted_snapshot_shows_no_suggestion() {
        let mut advice = observed(&[event(json!({
            "suggestion": {"id": "sug-3", "skill": "review-helper", "reason": "", "is_mode": false},
            "mode_states": [{"mode": "flow-mode", "state": "build", "label": "Building",
                "source": "todo"}],
            "muted": true}))]);
        assert!(advice.suggestion().is_none());
        assert_eq!(advice.answer(SuggestionAction::Run), None);
        assert!(advice.mode_state("flow-mode").is_some(), "states still show");
    }

    #[test]
    fn each_action_sends_the_contract_request_and_hides_at_once() {
        let cases = [
            (
                SuggestionAction::Run,
                SuggestionRequest::Invoke {
                    skill: "review-helper".into(),
                },
            ),
            (
                SuggestionAction::Dismiss,
                SuggestionRequest::SkillSuggestion {
                    args: vec!["dismiss".into(), "sug-3".into()],
                },
            ),
            (
                SuggestionAction::Mute,
                SuggestionRequest::SkillSuggestion {
                    args: vec!["dismiss".into(), "sug-3".into(), "--mute".into()],
                },
            ),
        ];
        for (action, request) in cases {
            let mut advice = observed(&[full()]);
            assert_eq!(advice.answer(action), Some(request), "{action:?}");
            assert!(advice.suggestion().is_none(), "{action:?} hides the row");
            assert_eq!(advice.answer(action), None, "{action:?} answers once");
            // A snapshot sent before the daemon saw the action stays hidden.
            advice.observe(&full());
            assert!(advice.suggestion().is_none(), "{action:?} stays hidden");
            // The next suggestion has a new id and shows.
            advice.observe(&event(json!({"suggestion": {"id": "sug-4",
                "skill": "review-helper", "reason": "", "is_mode": false}})));
            assert_eq!(advice.suggestion().unwrap().id, "sug-4");
        }
    }
}
