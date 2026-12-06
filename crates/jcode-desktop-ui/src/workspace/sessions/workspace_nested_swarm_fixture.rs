use super::Workspace;
use gpui::Context;
use jcode_sdk::{SessionInfo, SwarmMemberInfo};
use jcode_session_types::{SpawnGrant, SpawnLimits, SpawnRights, WorkerIsolation};

impl Workspace {
    pub(super) fn seed_nested_swarm_fixture(&mut self, cx: &mut Context<Self>) {
        let mut workers: Vec<SessionInfo> =
            serde_json::from_str(include_str!("nested_swarm_fixture.json"))
                .expect("valid nested swarm screenshot fixture");
        let lead = &mut self.sessions[0];
        lead.swarm_status = Some("ready".into());
        lead.spawn_grant = Some(SpawnGrant {
            spawn: Some(SpawnRights {
                depth: 3,
                max_agents: 8,
                models: vec!["openai:example".into()],
                profiles: vec!["task".into(), "scout".into()],
            }),
            limits: SpawnLimits {
                tool_calls: Some(300),
                runtime_secs: Some(1800),
                ..Default::default()
            },
            ..Default::default()
        });
        let working_dir = lead.working_dir.clone();
        for worker in &mut workers {
            worker.working_dir.clone_from(&working_dir);
        }
        let members = workers
            .iter()
            .map(|worker| {
                let (isolation, working_dir) = match worker.session_id.as_str() {
                    "session_heron_100_fixture" => (Some(WorkerIsolation::Shared), None),
                    "session_owl_103_fixture" => (
                        Some(WorkerIsolation::Worktree),
                        Some("/workspace/.jcode/wt/api-review-desktop".into()),
                    ),
                    "session_fox_102_fixture" => (Some(WorkerIsolation::ReadOnly), None),
                    _ => (None, None),
                };
                SwarmMemberInfo {
                    session_id: worker.session_id.clone(),
                    status: worker.swarm_status.clone().unwrap_or_default(),
                    parent_session_id: worker.parent_session_id.clone(),
                    agent_label: worker.agent_label.clone(),
                    spawn_grant: worker.spawn_grant.clone(),
                    isolation,
                    working_dir,
                    model: None,
                    pending_model: None,
                    provider: None,
                    effort: None,
                }
            })
            .collect::<Vec<_>>();
        self.live_swarm_status
            .apply(&self.sessions[0].session_id, 1, &members);
        self.live_swarm_status
            .merge_worker_meta(&mut self.worker_meta);
        self.sessions.extend(workers);
        self.sync_swarm_strips(cx);
    }
}
