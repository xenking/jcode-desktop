//! Ordered live swarm facts, shared by the sidebar and composer through the
//! workspace session catalog. Polling durable metadata cannot roll these back.

use jcode_sdk::{SessionInfo, SwarmMemberInfo, WorkerMeta};
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub struct LiveSwarmStatus {
    snapshots: HashMap<String, (u64, HashSet<String>)>,
    members: HashMap<String, (u64, SwarmMemberInfo)>,
    pending_titles: HashMap<String, String>,
}

impl LiveSwarmStatus {
    /// Apply the complete snapshot in daemon publication order. A member
    /// missing from a newer snapshot was removed, not left running forever.
    pub fn apply(&mut self, source: &str, updated_at: u64, members: &[SwarmMemberInfo]) -> bool {
        if self
            .snapshots
            .get(source)
            .is_some_and(|(seen, _)| *seen >= updated_at)
        {
            return false;
        }
        let ids = members
            .iter()
            .map(|member| member.session_id.clone())
            .collect::<HashSet<_>>();
        let mut changed = false;
        if let Some((_, previous)) = self
            .snapshots
            .insert(source.to_owned(), (updated_at, ids.clone()))
        {
            for id in previous.difference(&ids) {
                if let Some((seen, member)) = self.members.get_mut(id)
                    && *seen < updated_at
                {
                    *seen = updated_at;
                    if member.status != "stopped" {
                        member.status = "stopped".into();
                        changed = true;
                    }
                }
            }
        }
        for member in members {
            if let Some((seen, previous)) = self.members.get_mut(&member.session_id) {
                if *seen < updated_at {
                    *seen = updated_at;
                    if previous != member {
                        previous.clone_from(member);
                        changed = true;
                    }
                }
            } else {
                self.members
                    .insert(member.session_id.clone(), (updated_at, member.clone()));
                changed = true;
            }
        }
        changed
    }

    /// Protect a live rename from a catalog read already in flight. Once a
    /// poll observes the rename, later durable title changes may win normally.
    pub fn note_title(&mut self, session_id: &str, title: &str) {
        self.pending_titles
            .insert(session_id.to_owned(), title.to_owned());
    }

    pub fn merge_catalog(&mut self, sessions: &mut Vec<SessionInfo>) {
        for session in sessions.iter() {
            if self.pending_titles.get(&session.session_id) == session.title.as_ref() {
                self.pending_titles.remove(&session.session_id);
            }
        }
        self.merge(sessions);
    }

    /// Overlay after each poll as well as each live event.
    pub fn merge(&self, sessions: &mut Vec<SessionInfo>) {
        self.add_unlisted_remote_workers(sessions);
        for session in sessions {
            if let Some(title) = self.pending_titles.get(&session.session_id) {
                session.title = Some(title.clone());
            }
            let Some((_, member)) = self.members.get(&session.session_id) else {
                continue;
            };
            session.swarm_status = Some(member.status.clone());
            session
                .parent_session_id
                .clone_from(&member.parent_session_id);
            if member.agent_label.is_some() {
                session.agent_label.clone_from(&member.agent_label);
            }
            if member.spawn_grant.is_some() {
                session.spawn_grant.clone_from(&member.spawn_grant);
            }
        }
    }

    fn add_unlisted_remote_workers(&self, sessions: &mut Vec<SessionInfo>) {
        if self.members.is_empty() {
            return;
        }
        let known: HashSet<_> = sessions
            .iter()
            .map(|session| session.session_id.as_str())
            .collect();
        let published: HashSet<_> = self
            .snapshots
            .values()
            .flat_map(|(_, ids)| ids.iter().map(String::as_str))
            .collect();
        let mut missing = self
            .members
            .values()
            .filter_map(|(seen, member)| {
                let id = &member.session_id;
                let parent = member.parent_session_id.as_deref()?;
                if known.contains(id.as_str())
                    || !published.contains(id.as_str())
                    || !(known.contains(parent) || published.contains(parent))
                {
                    return None;
                }
                let host = crate::harness::remote_host(id)?;
                if crate::harness::remote_host(parent).as_deref() != Some(host.as_str()) {
                    return None;
                }
                Some(SessionInfo {
                    session_id: id.clone(),
                    status: "active".into(),
                    working_dir: member.working_dir.clone(),
                    updated_at_ms: i64::try_from(*seen).ok(),
                    user_connected: false,
                    title: None,
                    transcript_bytes: None,
                    last_active_at_ms: None,
                    saved: false,
                    save_label: None,
                    archived: false,
                    archived_at_ms: None,
                    parent_session_id: None,
                    agent_label: None,
                    swarm_status: None,
                    spawn_grant: None,
                    edit_stats: None,
                    context: None,
                })
            })
            .collect::<Vec<_>>();
        missing.sort_unstable_by(|a, b| a.session_id.cmp(&b.session_id));
        sessions.extend(missing);
    }

    pub fn merge_worker_meta(&self, workers: &mut HashMap<String, WorkerMeta>) {
        for (id, (_, member)) in &self.members {
            if member.parent_session_id.is_none()
                || (member.model.is_none()
                    && member.isolation.is_none()
                    && member.working_dir.is_none())
            {
                continue;
            }
            let meta = workers.entry(id.clone()).or_default();
            if let Some(isolation) = member.isolation {
                meta.isolation = Some(isolation);
            }
            if member.working_dir.is_some() {
                meta.working_dir.clone_from(&member.working_dir);
            }
            if member.model.is_none() {
                continue;
            }
            // A live roster entry that names no effort is silent, not a clear,
            // for the model the record already runs: the roster can read a
            // provider handle that is not the session's own. A different model
            // starts from its own default, so the old level must not carry over.
            let same_model = meta.model == member.model;
            meta.model.clone_from(&member.model);
            if member.provider.is_some() {
                meta.provider.clone_from(&member.provider);
            }
            if member.effort.is_some() || !same_model {
                meta.effort.clone_from(&member.effort);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn member(status: &str) -> SwarmMemberInfo {
        SwarmMemberInfo {
            session_id: "worker".into(),
            spawn_grant: None,
            isolation: None,
            working_dir: None,
            status: status.into(),
            parent_session_id: Some("lead".into()),
            agent_label: Some("task".into()),
            model: None,
            pending_model: None,
            provider: None,
            effort: None,
        }
    }

    #[test]
    fn isolation_and_worktree_path_are_visible_without_a_live_model_route() {
        let mut live = LiveSwarmStatus::default();
        let worker = SwarmMemberInfo {
            isolation: Some(jcode_session_types::WorkerIsolation::Worktree),
            working_dir: Some("/worktrees/api".into()),
            ..member("running")
        };
        assert!(live.apply("lead", 10, &[worker]));
        let mut facts = HashMap::new();
        live.merge_worker_meta(&mut facts);
        assert_eq!(
            facts["worker"].isolation,
            Some(jcode_session_types::WorkerIsolation::Worktree)
        );
        assert_eq!(
            facts["worker"].working_dir.as_deref(),
            Some("/worktrees/api")
        );
        assert_eq!(facts["worker"].model, None);

        let mut legacy = LiveSwarmStatus::default();
        assert!(legacy.apply("lead", 10, &[member("running")]));
        let mut legacy_facts = HashMap::new();
        legacy.merge_worker_meta(&mut legacy_facts);
        assert!(!legacy_facts.contains_key("worker"));
    }

    fn catalog() -> Vec<SessionInfo> {
        serde_json::from_str(
            r#"[{"session_id":"worker","status":"Active","swarm_status":"ready"}]"#,
        )
        .unwrap()
    }

    #[test]
    fn bounded_paired_catalog_keeps_the_workers_in_the_current_roster() {
        let host = "paired:0123456789abcdef0123456789abcdef";
        let remote_id = |id| crate::harness::remote_session_id(host, id);
        let parent = remote_id("lead");
        let mut lead = catalog().remove(0);
        lead.session_id = parent.clone();
        lead.working_dir = Some("/coordinator-only".into());
        let mut members = ["worker-a", "worker-b"].map(|id| SwarmMemberInfo {
            session_id: remote_id(id),
            parent_session_id: Some(parent.clone()),
            ..member("running")
        });
        members[0].working_dir = Some("/worktrees/worker-a".into());
        let mut live = LiveSwarmStatus::default();
        assert!(live.apply(&parent, 100, &members));
        let mut listed = vec![lead.clone()];
        live.merge_catalog(&mut listed);
        assert_eq!(listed.len(), 3);
        for (row, worker) in listed[1..].iter().zip(&members) {
            assert_eq!(row.session_id, worker.session_id);
            assert_eq!(row.parent_session_id.as_deref(), Some(parent.as_str()));
            assert_eq!(row.swarm_status.as_deref(), Some("running"));
            assert_eq!(row.working_dir, worker.working_dir);
        }
        assert!(live.apply(&parent, 200, &members[..1]));
        let mut listed = vec![lead];
        live.merge_catalog(&mut listed);
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[1].session_id, members[0].session_id);
    }

    #[test]
    fn rapid_status_updates_win_over_older_events_duplicate_connections_and_slow_polls() {
        let mut live = LiveSwarmStatus::default();
        assert!(live.apply("lead", 1_000, &[member("ready")]));
        assert!(live.apply("lead", 1_065, &[member("running")]));
        assert!(!live.apply("lead", 1_000, &[member("ready")]));
        live.apply("other-attachment", 1_000, &[member("ready")]);
        let mut sessions = catalog();
        live.merge(&mut sessions);
        assert_eq!(sessions[0].swarm_status.as_deref(), Some("running"));
        live.apply("lead", 1_100, &[member("ready")]);
        live.merge(&mut sessions);
        assert_eq!(sessions[0].swarm_status.as_deref(), Some("ready"));
    }

    #[test]
    fn newer_duplicate_advances_the_watermark_without_a_visible_change() {
        let mut live = LiveSwarmStatus::default();
        assert!(live.apply("lead", 10, &[member("running")]));
        assert!(!live.apply("lead", 30, &[member("running")]));
        assert!(!live.apply("other", 20, &[member("ready")]));
        assert!(live.apply("lead", 40, &[member("ready")]));
    }

    #[test]
    fn removed_worker_cannot_be_resurrected_by_a_stale_catalog_or_snapshot() {
        let mut live = LiveSwarmStatus::default();
        live.apply("lead", 100, &[member("running")]);
        live.apply("lead", 200, &[]);
        live.apply("lead", 150, &[member("running")]);
        let mut sessions = catalog();
        live.merge(&mut sessions);
        assert_eq!(sessions[0].swarm_status.as_deref(), Some("stopped"));
    }

    #[test]
    fn live_event_before_catalog_is_retained() {
        let mut live = LiveSwarmStatus::default();
        live.apply("lead", 100, &[member("running")]);
        live.merge(&mut Vec::new());
        let mut sessions = catalog();
        live.merge(&mut sessions);
        assert_eq!(sessions[0].swarm_status.as_deref(), Some("running"));
    }

    #[test]
    fn a_live_grant_is_visible_before_the_catalog_poll_catches_up() {
        let mut live = LiveSwarmStatus::default();
        let grant = jcode_session_types::SpawnGrant {
            modes: vec!["swarm".into()],
            ..Default::default()
        };
        let worker = SwarmMemberInfo {
            spawn_grant: Some(grant.clone()),
            ..member("running")
        };
        live.apply("lead", 100, &[worker]);
        let mut sessions = catalog();
        live.merge_catalog(&mut sessions);
        assert_eq!(sessions[0].spawn_grant, Some(grant));
    }

    #[test]
    fn live_title_survives_a_read_in_flight_until_catalog_catches_up() {
        let mut live = LiveSwarmStatus::default();
        let mut sessions = catalog();
        sessions[0].title = Some("old".into());
        live.note_title("worker", "new");
        live.merge(&mut sessions);
        assert_eq!(sessions[0].title.as_deref(), Some("new"));
        live.merge(&mut sessions);
        live.merge_catalog(&mut sessions);
        sessions[0].title = Some("later durable title".into());
        live.merge_catalog(&mut sessions);
        assert_eq!(sessions[0].title.as_deref(), Some("later durable title"));
    }

    #[test]
    fn live_worker_route_wins_over_stale_sidebar_poll_without_losing_usage() {
        let mut live = LiveSwarmStatus::default();
        let mut worker = member("running");
        worker.model = Some("new-model".into());
        worker.provider = Some("new-provider".into());
        assert!(live.apply("lead", 200, &[worker]));
        assert!(!live.apply("other-attachment", 100, &[member("running")]));
        let mut facts = HashMap::from([(
            "worker".into(),
            WorkerMeta {
                model: Some("old-model".into()),
                effort: Some("high".into()),
                input_tokens: Some(100),
                ..Default::default()
            },
        )]);
        live.merge_worker_meta(&mut facts);
        let worker = &facts["worker"];
        assert_eq!(worker.model.as_deref(), Some("new-model"));
        assert_eq!(worker.provider.as_deref(), Some("new-provider"));
        assert_eq!(worker.effort, None);
        assert_eq!(worker.input_tokens, Some(100));
    }

    /// A live roster entry can name the model yet omit the effort: the daemon
    /// reads it from a provider handle that is not the session's own, or from
    /// a busy agent. For the model the record already names, that silence is
    /// not a clear, or the composer's effort pill vanishes while the session
    /// record still says `high`.
    #[test]
    fn live_route_without_an_effort_keeps_the_records_effort_for_the_same_model() {
        let mut live = LiveSwarmStatus::default();
        let mut worker = member("running");
        worker.model = Some("claude-opus-5-5".into());
        worker.provider = Some("claude-oauth".into());
        assert!(live.apply("lead", 200, &[worker]));
        let mut facts = HashMap::from([(
            "worker".into(),
            WorkerMeta {
                model: Some("claude-opus-5-5".into()),
                provider: Some("claude-oauth".into()),
                effort: Some("high".into()),
                ..Default::default()
            },
        )]);
        live.merge_worker_meta(&mut facts);
        assert_eq!(facts["worker"].effort.as_deref(), Some("high"));
    }
}
