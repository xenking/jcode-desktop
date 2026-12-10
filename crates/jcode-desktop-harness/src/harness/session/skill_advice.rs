//! Skill advice for one session: the daemon's last `skill_advice` snapshot
//! plus the suggestions the user already acted on in this client.
//!
//! The daemon sends the whole snapshot on every change, so a new one replaces
//! the old copy. A daemon that predates the feature never sends one, which
//! reads as the default: nothing to suggest and no mode states.
//! See `docs/SKILL_SUGGESTIONS.md` in the jcode repository.

use jcode_sdk::api::{ModeState, SkillAdvice, SkillSuggestion};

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
    /// Replace the snapshot with the daemon's newest one.
    pub fn replace(&mut self, snapshot: SkillAdvice) {
        self.snapshot = snapshot;
    }

    /// Take a snapshot from runtime command data: `data.skill_advice` of
    /// `skills`, or the whole `data` of `skill_suggestion`. Returns whether
    /// it replaced the snapshot. An older daemon omits the field (`None`),
    /// and a malformed payload is logged; both keep the current snapshot.
    pub fn replace_from_payload(&mut self, payload: Option<&serde_json::Value>) -> bool {
        let Some(payload) = payload else {
            return false;
        };
        match serde_json::from_value(payload.clone()) {
            Ok(snapshot) => {
                self.replace(snapshot);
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
    use jcode_sdk::api::{ApiEvent, ModeStateSource};
    use serde_json::json;

    fn event(json: serde_json::Value) -> SkillAdvice {
        match serde_json::from_value(json).unwrap() {
            ApiEvent::SkillAdvice { advice, .. } => advice,
            other => panic!("not skill advice: {other:?}"),
        }
    }

    fn full() -> SkillAdvice {
        event(json!({
            "v": 1, "ev": "skill_advice", "session_id": "session_abc",
            "suggestion": {"id": "sug-3", "skill": "review-helper",
                "reason": "The parser is done and untested.", "is_mode": false},
            "mode_states": [{"mode": "flow-mode", "state": "build", "label": "Building",
                "icon": "🔨", "source": "todo"}],
            "muted": false
        }))
    }

    #[test]
    fn the_contract_event_parses_whole() {
        let mut advice = SessionAdvice::default();
        advice.replace(full());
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
        let empty = event(json!({"v": 1, "ev": "skill_advice", "session_id": "s",
            "suggestion": null, "mode_states": [], "muted": false}));
        let mut advice = SessionAdvice::default();
        advice.replace(empty);
        assert_eq!(advice, SessionAdvice::default());
        assert!(advice.suggestion().is_none());
        assert!(advice.mode_state("flow-mode").is_none());
        // A daemon that predates the feature sends no event and no field.
        let mut silent = SessionAdvice::default();
        let skills = json!({"skills": [], "pinned_skills": []});
        assert!(!silent.replace_from_payload(skills.get("skill_advice")));
        assert_eq!(silent, SessionAdvice::default());
    }

    #[test]
    fn unknown_fields_are_ignored() {
        let advice = event(json!({"v": 1, "ev": "skill_advice", "session_id": "s",
            "future": {"x": 1},
            "suggestion": {"id": "sug-1", "skill": "a", "reason": "", "is_mode": true, "score": 9},
            "mode_states": [{"mode": "m", "state": "plan", "label": "plan", "source": "judge",
                "color": "red"}],
            "muted": false}));
        assert_eq!(advice.suggestion.unwrap().skill, "a");
        assert_eq!(advice.mode_states[0].icon, None);
        let mut session = SessionAdvice::default();
        let skills = json!({"skills": [], "skill_advice": {
            "suggestion": {"id": "sug-2", "skill": "a", "reason": "", "is_mode": false},
            "mode_states": [], "muted": true, "later": []}});
        assert!(session.replace_from_payload(skills.get("skill_advice")));
        assert!(session.suggestion().is_none(), "muted, so nothing shows");
    }

    #[test]
    fn a_new_snapshot_replaces_the_old_one_never_merges() {
        let mut advice = SessionAdvice::default();
        advice.replace(full());
        assert!(advice.replace_from_payload(Some(&json!({
            "suggestion": null,
            "mode_states": [{"mode": "other-mode", "state": "plan", "label": "Planning",
                "source": "judge"}],
            "muted": false}))));
        assert!(advice.suggestion().is_none(), "the old suggestion is gone");
        assert!(advice.mode_state("flow-mode").is_none(), "the old state is gone");
        assert_eq!(advice.mode_state("other-mode").unwrap().label, "Planning");
        // The `skill_suggestion` reply carries the snapshot as `data` itself.
        assert!(advice.replace_from_payload(Some(&json!({
            "suggestion": null, "mode_states": [], "muted": true, "changed": true}))));
        assert!(advice.mode_state("other-mode").is_none());
    }

    #[test]
    fn a_malformed_payload_keeps_the_last_good_snapshot() {
        let mut advice = SessionAdvice::default();
        advice.replace(full());
        assert!(!advice.replace_from_payload(Some(&json!({
            "suggestion": {"skill": "no-id"}, "mode_states": [], "muted": false}))));
        assert_eq!(advice.suggestion().unwrap().id, "sug-3");
    }

    #[test]
    fn a_muted_snapshot_shows_no_suggestion() {
        let mut snapshot = full();
        snapshot.muted = true;
        let mut advice = SessionAdvice::default();
        advice.replace(snapshot);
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
            let mut advice = SessionAdvice::default();
            advice.replace(full());
            assert_eq!(advice.answer(action), Some(request), "{action:?}");
            assert!(advice.suggestion().is_none(), "{action:?} hides the row");
            assert_eq!(advice.answer(action), None, "{action:?} answers once");
            // A snapshot sent before the daemon saw the action stays hidden.
            advice.replace(full());
            assert!(advice.suggestion().is_none(), "{action:?} stays hidden");
            // The next suggestion has a new id and shows.
            let mut next = full();
            next.suggestion.as_mut().unwrap().id = "sug-4".into();
            advice.replace(next);
            assert_eq!(advice.suggestion().unwrap().id, "sug-4");
        }
    }
}
