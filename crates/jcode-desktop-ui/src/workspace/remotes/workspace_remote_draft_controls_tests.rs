//! A new draft on a paired machine offers the composer controls a local draft
//! has, with every value read from that machine before its session exists.
use super::*;

const WORK_ID: &str = "0123456789abcdef0123456789abcdef";
const WORK_HOST: &str = "paired:0123456789abcdef0123456789abcdef";
/// The route the owner picked on WORK, as the saved draft records it.
const FOX_OPUS: &str = "claude-oauth@claude-fox:claude-opus-5-5";

fn work_workspace(
    cx: &mut gpui::TestAppContext,
) -> (
    Entity<Workspace>,
    &mut gpui::VisualTestContext,
    std::sync::mpsc::Receiver<Command>,
) {
    cx.update(crate::bind_workspace_keys);
    let (bridge, commands) = harness::spawn_recording();
    let (workspace, vcx) = cx.add_window_view(|_, cx| {
        let mut w = Workspace::for_test(learning::Coach::new(), cx);
        w.bridge = bridge;
        w.remotes = Machines::default();
        w.remotes.paired.push(paired::Destination {
            id: WORK_ID.into(),
            endpoint: "https://work.example".into(),
            label: "WORK".into(),
            working_dir: "/work/default".into(),
        });
        w
    });
    (workspace, vcx, commands)
}

fn claude_route(account: &str, icon: &str) -> jcode_sdk::ModelRouteInfo {
    jcode_sdk::ModelRouteInfo {
        model: "claude-opus-5-5".into(),
        provider: "Anthropic".into(),
        api_method: format!("claude-oauth@{account}"),
        available: true,
        detail: String::new(),
        speed_options: Vec::new(),
        reasoning_efforts: Some(
            ["none", "low", "medium", "high", "xhigh", "max"]
                .map(str::to_owned)
                .to_vec(),
        ),
        usage: None,
        account: Some(format!("claude:{account}")),
        icon: Some(icon.into()),
    }
}

/// WORK's two Claude logins, in the shape its daemon lists them.
fn work_catalog() -> harness::DraftModelCatalog {
    harness::DraftModelCatalog {
        current: Some("claude-opus-5-5".into()),
        routes: vec![
            claude_route("claude-fox", "🦊"),
            claude_route("claude-otter", "🦦"),
        ],
    }
}

/// A new WORK draft with WORK's catalog loaded and the fox login picked.
struct WorkDraft<'a> {
    workspace: Entity<Workspace>,
    panel: Entity<Panel>,
    vcx: &'a mut gpui::VisualTestContext,
    /// The skills request the draft sent WORK: its id and folder.
    skills_request: Option<(String, Option<String>)>,
}

fn work_draft(cx: &mut gpui::TestAppContext) -> WorkDraft<'_> {
    let (workspace, vcx, commands) = work_workspace(cx);
    workspace.update(vcx, |w, cx| w.open_remote_draft(WORK_HOST.into(), cx));
    vcx.run_until_parked();
    let (mut catalog, mut skills) = (None, None);
    for command in commands.try_iter() {
        match command {
            Command::LoadRemoteDraftModels { request_id } => catalog = Some(request_id),
            Command::LoadRemoteDraftSkills {
                request_id,
                working_dir,
            } => skills = Some((request_id, working_dir)),
            _ => {}
        }
    }
    let catalog = catalog.expect("a WORK draft asks WORK for its model catalog");
    workspace.update(vcx, |w, cx| {
        w.apply(
            Update::RemoteDraftModels {
                request_id: catalog,
                result: Ok(work_catalog()),
            },
            cx,
        );
    });
    vcx.run_until_parked();
    let panel = workspace.read_with(vcx, |w, _| {
        w.slots[w.active].panel.chat().expect("chat panel").clone()
    });
    panel.update(vcx, |panel, cx| panel.pick_draft_model(FOX_OPUS, cx));
    vcx.run_until_parked();
    panel.read_with(vcx, |panel, _| {
        assert!(panel.session_deferred() && panel.is_remote_draft());
        assert_eq!(panel.composer_identity_for_test().0, "Opus 5.5");
    });
    WorkDraft {
        workspace,
        panel,
        vcx,
        skills_request: skills,
    }
}

fn answer_skills(
    workspace: &Entity<Workspace>,
    vcx: &mut gpui::VisualTestContext,
    request: Option<(String, Option<String>)>,
    skills: Vec<serde_json::Value>,
) {
    let (request_id, working_dir) = request.expect("a WORK draft asks WORK for its skills");
    assert_eq!(working_dir, None, "no folder chosen yet");
    workspace.update(vcx, |w, cx| {
        w.apply(
            Update::RemoteDraftSkills {
                request_id,
                working_dir,
                result: Ok(skills),
            },
            cx,
        );
    });
    vcx.run_until_parked();
}

fn context_menu_values(panel: &Entity<Panel>, vcx: &mut gpui::VisualTestContext) -> Vec<String> {
    let plus = vcx
        .debug_bounds("composer-context-plus")
        .expect("the + menu trigger");
    vcx.simulate_click(plus.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    panel.read_with(vcx, |panel, cx| panel.context_menu_values_for_test(cx))
}

#[gpui::test]
fn work_draft_lists_work_skills_in_the_plus_menu(cx: &mut gpui::TestAppContext) {
    let WorkDraft {
        workspace,
        panel,
        vcx,
        skills_request,
    } = work_draft(cx);
    answer_skills(
        &workspace,
        vcx,
        skills_request,
        vec![
            serde_json::json!({"name": "work-review", "description": "WORK's review skill",
                "mode": false, "source": "user", "path": "/home/work/.jcode/skills/work-review/SKILL.md"}),
            serde_json::json!({"name": "work-plan", "description": "WORK's planning mode",
                "mode": true, "source": "user"}),
        ],
    );
    let values = context_menu_values(&panel, vcx);
    for skill in ["work-review", "work-plan"] {
        assert!(
            values.iter().any(|value| value.contains(skill)),
            "{skill} missing from the + menu: {values:?}"
        );
    }
}

#[gpui::test]
fn work_draft_offers_the_effort_control(cx: &mut gpui::TestAppContext) {
    let WorkDraft { vcx, .. } = work_draft(cx);
    let effort = vcx
        .debug_bounds("panel-model-effort")
        .expect("a WORK draft offers the effort control a local draft has");
    let model = vcx.debug_bounds("panel-model").unwrap();
    assert!(effort.right() <= model.left(), "effort leads the model");
}

#[gpui::test]
fn work_draft_chip_shows_the_picked_account_icon(cx: &mut gpui::TestAppContext) {
    let WorkDraft { panel, vcx, .. } = work_draft(cx);
    assert_eq!(
        panel.read_with(vcx, |panel, cx| panel.serving_account_icon(cx)),
        Some("🦊".to_owned()),
        "the chip names the WORK login the draft will start on"
    );
    assert!(vcx.debug_bounds("panel-model-account-icon").is_some());
}

#[gpui::test]
fn work_draft_keeps_its_controls_while_its_session_starts(cx: &mut gpui::TestAppContext) {
    let WorkDraft {
        workspace,
        panel,
        vcx,
        skills_request,
    } = work_draft(cx);
    // Sending the first prompt asks WORK for the session. Until it attaches,
    // which takes a network round trip, the draft still owns these choices.
    panel.update(vcx, |panel, cx| panel.request_deferred_session(cx));
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("panel-model-effort").is_some(),
        "the effort control stays while WORK creates the session"
    );
    panel.read_with(vcx, |panel, cx| {
        assert!(panel.is_pending_session() && !panel.session_deferred());
        assert_eq!(panel.serving_account_icon(cx).as_deref(), Some("🦊"));
    });
    // WORK's answer may land after the create request went out.
    answer_skills(
        &workspace,
        vcx,
        skills_request,
        vec![serde_json::json!({"name": "work-review"})],
    );
    let values = context_menu_values(&panel, vcx);
    assert!(values.iter().any(|value| value.contains("work-review")));
}
