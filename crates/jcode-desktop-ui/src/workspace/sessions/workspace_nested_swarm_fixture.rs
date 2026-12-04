use super::Workspace;
use gpui::Context;
use jcode_sdk::SessionInfo;

impl Workspace {
    pub(super) fn seed_nested_swarm_fixture(&mut self, cx: &mut Context<Self>) {
        let mut workers: Vec<SessionInfo> =
            serde_json::from_str(include_str!("nested_swarm_fixture.json"))
                .expect("valid nested swarm screenshot fixture");
        let working_dir = self.sessions[0].working_dir.clone();
        for worker in &mut workers {
            worker.working_dir.clone_from(&working_dir);
        }
        self.sessions.extend(workers);
        self.sync_swarm_strips(cx);
    }
}
