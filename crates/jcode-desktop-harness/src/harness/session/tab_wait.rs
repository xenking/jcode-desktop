use std::time::{Duration, Instant};

use jcode_sdk::JcodeClient;
use jcode_sdk::api::{BackgroundTaskStatus, BackgroundTasksSnapshot};
use jcode_sdk::todo::{
    TodoSnapshot, is_incomplete_todo, todo_assigned_elsewhere, todo_goal_cannot_complete,
    todo_waits_on_running_task,
};

use crate::harness::protocol::Update;
use crate::harness::remote::remote_host;
use crate::harness::updates::UpdateSender;

const RECHECK: Duration = Duration::from_secs(3);
const RECHECK_MAX: Duration = Duration::from_secs(30);

#[derive(Default)]
pub(super) struct State {
    waiting: bool,
    recheck_at: Option<Instant>,
    recheck_delay: Duration,
    running_tasks: Vec<String>,
}

impl State {
    pub(super) fn refresh_due(&self) -> bool {
        self.recheck_at.is_some_and(|at| Instant::now() >= at)
    }

    /// A pushed task snapshot changes every few seconds while a task runs, so
    /// only a different set of running tasks can end a wait. Then the wait is
    /// re-read now and polled from the short interval again.
    pub(super) fn observe_tasks(&mut self, snapshot: &BackgroundTasksSnapshot, now: Instant) {
        let running = snapshot
            .tasks
            .iter()
            .filter(|task| task.status == BackgroundTaskStatus::Running)
            .map(|task| task.task_id.clone())
            .collect();
        if self.running_tasks != running {
            self.running_tasks = running;
            if self.waiting {
                self.recheck_delay = Duration::ZERO;
                self.recheck_at = Some(now);
            }
        }
    }

    /// A wait that goes on is polled ever more rarely, up to `RECHECK_MAX`.
    fn schedule(&mut self, now: Instant) {
        self.recheck_delay = if self.waiting {
            (self.recheck_delay * 2).clamp(RECHECK, RECHECK_MAX)
        } else {
            Duration::ZERO
        };
        self.recheck_at = self.waiting.then(|| now + self.recheck_delay);
    }

    pub(super) fn refresh(
        &mut self,
        client: &JcodeClient,
        real_id: &str,
        display_id: &str,
        updates: &UpdateSender,
    ) {
        if !client.supports("todo_state") {
            return;
        }
        if let Ok(snapshot) = client.todo_state(real_id) {
            let waiting =
                waiting_on_dependencies(&snapshot, real_id, remote_host(display_id).is_some());
            if std::mem::replace(&mut self.waiting, waiting) != waiting {
                let _ = updates.send(Update::TabWaitingState {
                    session_id: display_id.to_string(),
                    waiting,
                });
            }
        }
        // A known wait may expire without streaming an event. Keep polling
        // only those sessions, not every open tab, and retry transient errors.
        self.schedule(Instant::now());
    }
}

fn waiting_on_dependencies(state: &TodoSnapshot, session_id: &str, remote: bool) -> bool {
    // Local tabs follow the named registrations in the workspace. Remote tabs
    // cannot see those files and use the bridge's boolean instead.
    (remote && state.pending_swarm_await == Some(true))
        || state.todos.iter().any(|todo| {
            is_incomplete_todo(todo)
                && !todo_assigned_elsewhere(todo, session_id)
                && !todo_goal_cannot_complete(todo, &state.goals)
                && todo_waits_on_running_task(todo, |id| {
                    state
                        .running_background_tasks
                        .iter()
                        .any(|running| running == id)
                })
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_live_owned_dependency_or_pending_swarm_await_marks_waiting() {
        let mut state: TodoSnapshot = serde_json::from_value(serde_json::json!({
            "session_id":"s1", "running_background_tasks":["build"],
            "todos":[{"id":"a","content":"Check", "priority":"high", "status":"pending", "waiting_on":["build"]}]
        })).unwrap();
        assert!(waiting_on_dependencies(&state, "s1", false));
        state.todos[0].assigned_to = Some("some-other-session".into());
        assert!(!waiting_on_dependencies(&state, "s1", false));
        state.todos[0].assigned_to = None;
        state.todos[0].status = "completed".into();
        assert!(!waiting_on_dependencies(&state, "s1", false));
        state.todos[0].status = "pending".into();
        state.running_background_tasks.clear();
        assert!(!waiting_on_dependencies(&state, "s1", false));
        state.pending_swarm_await = Some(true);
        assert!(waiting_on_dependencies(&state, "s1", true));
        assert!(!waiting_on_dependencies(&state, "s1", false));
        state.pending_swarm_await = Some(false);
        assert!(!waiting_on_dependencies(&state, "s1", true));
    }

    #[test]
    fn a_long_wait_is_polled_ever_more_rarely_until_the_running_tasks_change() {
        let snapshot = |tasks: &[(&str, f64)]| -> BackgroundTasksSnapshot {
            let tasks = tasks.iter().map(|(id, secs)| {
                serde_json::json!({
                    "task_id": id, "label": id, "status": "running", "started_at": "t",
                    "duration_secs": secs, "stalled": false, "can_cancel": true,
                })
            });
            serde_json::from_value(serde_json::json!({"tasks": tasks.collect::<Vec<_>>()})).unwrap()
        };
        let now = Instant::now();
        let mut state = State {
            waiting: true,
            ..State::default()
        };
        state.observe_tasks(&snapshot(&[("build", 1.0)]), now);
        let mut gaps = Vec::new();
        for _ in 0..6 {
            state.schedule(now);
            gaps.push(state.recheck_at.unwrap() - now);
        }
        assert_eq!(gaps, [3, 6, 12, 24, 30, 30].map(Duration::from_secs));
        // The server pushes a new snapshot every few seconds while a task runs.
        state.observe_tasks(&snapshot(&[("build", 9.0)]), now);
        assert_eq!(state.recheck_at, Some(now + RECHECK_MAX));
        state.observe_tasks(&snapshot(&[]), now);
        assert_eq!(state.recheck_at, Some(now));
        state.schedule(now);
        assert_eq!(state.recheck_at, Some(now + RECHECK));
        state.waiting = false;
        state.observe_tasks(&snapshot(&[("test", 1.0)]), now);
        state.schedule(now);
        assert_eq!(state.recheck_at, None);
    }
}
