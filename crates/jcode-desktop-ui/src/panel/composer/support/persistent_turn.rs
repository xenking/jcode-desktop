use chrono::{DateTime, Utc};
use gpui::{Context, Task};
use jcode_sdk::api::PersistentTurnState;
use std::time::Duration;

#[derive(Default)]
pub(super) struct Badge {
    state: State,
    tick: Option<Task<()>>,
}

#[derive(Default)]
enum State {
    #[default]
    Idle,
    Live(PersistentTurnState),
    LastTurnFellBack,
}

pub(super) struct Display {
    pub label: String,
    pub tooltip: String,
    pub mark: &'static str,
}

impl Badge {
    pub(super) fn observe<V: 'static>(&mut self, state: PersistentTurnState, cx: &mut Context<V>) {
        self.state = State::Live(state);
        if matches!(state, PersistentTurnState::FellBackToMax) {
            self.tick = None;
        } else if self.tick.is_none() {
            self.tick = Some(cx.spawn(async move |panel, cx| {
                loop {
                    crate::animation_clock::next_tick(
                        cx.background_executor(),
                        Duration::from_secs(1),
                    )
                    .await;
                    if panel.update(cx, |_, cx| cx.notify()).is_err() {
                        break;
                    }
                }
            }));
        }
    }

    pub(super) fn start(&mut self) {
        if matches!(self.state, State::LastTurnFellBack) {
            self.state = State::Idle;
        }
    }

    pub(super) fn finish(&mut self) {
        self.tick = None;
        self.state = match self.state {
            State::Live(PersistentTurnState::FellBackToMax) | State::LastTurnFellBack => {
                State::LastTurnFellBack
            }
            _ => State::Idle,
        };
    }

    pub(super) fn display(&self, now: DateTime<Utc>) -> Option<Display> {
        match self.state {
            State::Idle => None,
            State::Live(PersistentTurnState::Persistent {
                started_at,
                deadline,
            }) => {
                let elapsed = clock((now - started_at).num_seconds().max(0));
                let budget = clock((deadline - started_at).num_seconds().max(0));
                let label = if now >= deadline {
                    "Persistent · deadline reached".into()
                } else {
                    format!("Persistent · {elapsed} / {budget}")
                };
                Some(Display {
                    mark: "persistent",
                    label,
                    tooltip: format!(
                        "Persistent reasoning\n{elapsed} elapsed · deadline {} UTC",
                        deadline.format("%Y-%m-%d %H:%M")
                    ),
                })
            }
            State::Live(PersistentTurnState::FellBackToMax) | State::LastTurnFellBack => {
                Some(Display {
                    mark: "max",
                    label: "Persistent → Max".into(),
                    tooltip: "This turn fell back to Max. Your selected effort has not changed."
                        .into(),
                })
            }
        }
    }
}

fn clock(seconds: i64) -> String {
    format!(
        "{}:{:02}:{:02}",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn persistent_badge_shows_elapsed_time_deadline_and_max_fallback() {
        let started_at = "2026-12-15T00:00:00Z".parse::<DateTime<Utc>>().unwrap();
        let deadline = started_at + chrono::Duration::hours(24);
        let mut badge = Badge {
            state: State::Live(PersistentTurnState::Persistent {
                started_at,
                deadline,
            }),
            ..Default::default()
        };
        let one_second = started_at + chrono::Duration::seconds(1);
        assert_eq!(
            badge.display(one_second).unwrap().label,
            "Persistent · 0:00:01 / 24:00:00"
        );
        assert_eq!(
            badge.display(deadline).unwrap().label,
            "Persistent · deadline reached"
        );
        badge.finish();
        assert!(badge.display(deadline).is_none());

        badge.state = State::Live(PersistentTurnState::FellBackToMax);
        assert_eq!(badge.display(one_second).unwrap().mark, "max");
        badge.finish();
        assert_eq!(badge.display(deadline).unwrap().label, "Persistent → Max");
        badge.start();
        assert!(badge.display(deadline).is_none());
    }
}
