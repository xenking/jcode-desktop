use super::*;

const LOCAL_DRAFT: &str = "startup://draft/local-modes";
const PAIRED_DRAFT: &str = "startup://draft/remote/paired:0123456789abcdef0123456789abcdef/1";
const LOCAL_MODE: &str = "draft-mode-regression-fixture";
const LOCAL_MODE_ROW: &str = "/mode draft-mode-regression-fixture";

fn project_with_mode() -> tempfile::TempDir {
    let project = tempfile::tempdir().unwrap();
    let skill = project.path().join(".jcode/skills").join(LOCAL_MODE);
    std::fs::create_dir_all(&skill).unwrap();
    std::fs::write(
        skill.join("SKILL.md"),
        format!(
            "---\nname: {LOCAL_MODE}\ndescription: Local project mode\nmode: true\n---\nFixture.\n"
        ),
    )
    .unwrap();
    project
}

fn open_mode_rows(panel: &Panel, cx: &App) -> Vec<String> {
    let (_, picker) = panel.picker_search.as_ref().expect("open composer picker");
    picker
        .read(cx)
        .command_suggestion_values()
        .into_iter()
        .filter(|row| row.starts_with("/mode "))
        .collect()
}

fn open_draft(
    cx: &mut gpui::TestAppContext,
    id: &str,
    directory: &str,
    bridge: crate::harness::Bridge,
) -> Entity<Panel> {
    let panel = cx.new(|cx| Panel::new(id.into(), None, Some(directory.into()), bridge, cx));
    cx.update(|cx| Panel::connect_input(&panel, cx));
    panel.update(cx, |panel, cx| panel.defer_session(cx));
    panel
}

#[gpui::test]
fn composer_remote_draft_picker_does_not_offer_modes_from_local_disk(
    cx: &mut gpui::TestAppContext,
) {
    let project = project_with_mode();
    let directory = project.path().display().to_string();
    let drafts = [
        LOCAL_DRAFT,
        PAIRED_DRAFT,
        "startup://draft/remote/user@host/1",
    ]
    .map(|id| open_draft(cx, id, &directory, crate::harness::spawn_inert()));
    cx.run_until_parked();

    for (panel, is_local) in drafts.into_iter().zip([true, false, false]) {
        panel.update(cx, |panel, cx| {
            panel.open_picker_search(PickerKind::Context, cx);
            let rows = open_mode_rows(panel, cx);
            if is_local {
                assert!(rows.iter().any(|row| row == LOCAL_MODE_ROW), "{rows:?}");
            } else {
                assert_eq!(rows.first(), None, "remote draft offered local modes");
            }
        });
    }
}

#[gpui::test]
fn composer_retarget_refreshes_open_mode_picker_in_both_directions(cx: &mut gpui::TestAppContext) {
    let project = project_with_mode();
    let directory = project.path().display().to_string();
    let panel = open_draft(cx, LOCAL_DRAFT, &directory, crate::harness::spawn_inert());
    cx.run_until_parked();
    panel.update(cx, |panel, cx| {
        panel.open_picker_search(PickerKind::Context, cx);
        assert!(
            open_mode_rows(panel, cx)
                .iter()
                .any(|row| row == LOCAL_MODE_ROW)
        );
        // Leave a local read in flight when the machine changes at the same path.
        panel.retarget_draft(LOCAL_DRAFT.into(), directory.clone(), cx);
        panel.retarget_draft(PAIRED_DRAFT.into(), directory.clone(), cx);
    });
    cx.run_until_parked();
    panel.update(cx, |panel, cx| {
        let rows = open_mode_rows(panel, cx);
        assert_eq!(
            rows.first(),
            None,
            "retargeted remote draft offered local modes"
        );
        panel.retarget_draft("startup://draft/local-modes-returned".into(), directory, cx);
    });
    cx.run_until_parked();
    panel.update(cx, |panel, cx| {
        assert!(
            open_mode_rows(panel, cx)
                .iter()
                .any(|row| row == LOCAL_MODE_ROW)
        );
    });
}

#[gpui::test]
fn composer_retarget_does_not_send_a_locally_pinned_mode(cx: &mut gpui::TestAppContext) {
    let project = project_with_mode();
    let directory = project.path().display().to_string();
    let (bridge, commands) = crate::harness::spawn_recording();
    let panel = open_draft(cx, LOCAL_DRAFT, &directory, bridge);
    cx.run_until_parked();
    panel.update(cx, |panel, cx| {
        panel.handle_slash_command(&format!("/mode toggle {LOCAL_MODE}"), cx);
        assert_eq!(panel.mode_names(), [LOCAL_MODE], "local mode was pinned");
        panel.retarget_draft(PAIRED_DRAFT.into(), directory, cx);
        panel.request_deferred_session(cx);
        attach_paired_session(panel, cx);
    });
    assert_create_without_modes(commands.try_iter().collect());
}

#[gpui::test]
fn composer_restored_remote_draft_does_not_send_a_saved_local_mode(cx: &mut gpui::TestAppContext) {
    let project = project_with_mode();
    let (bridge, commands) = crate::harness::spawn_recording();
    let panel = open_draft(cx, PAIRED_DRAFT, project.path().to_str().unwrap(), bridge);
    panel.update(cx, |panel, cx| {
        let mut snapshot = panel.snapshot(cx);
        snapshot.draft_config.modes.push(LOCAL_MODE.into());
        panel.restore_snapshot(snapshot, cx);
        panel.resume_draft_session(true, cx);
        attach_paired_session(panel, cx);
    });
    assert_create_without_modes(commands.try_iter().collect());
}

fn attach_paired_session(panel: &mut Panel, cx: &mut Context<Panel>) {
    panel.attach_startup_session(
        serde_json::from_value(serde_json::json!({
            "session_id": "ssh://paired:0123456789abcdef0123456789abcdef/session-modes",
            "title": "Connected session",
            "status": "idle",
        }))
        .unwrap(),
        cx,
    );
}

fn assert_create_without_modes(sent: Vec<Command>) {
    assert!(
        sent.iter()
            .any(|cmd| matches!(cmd, Command::CreateRemoteSession { .. }))
    );
    let sent_mode_args: Vec<_> = sent
        .into_iter()
        .filter_map(|cmd| match cmd {
            Command::RuntimeCommand {
                command: jcode_sdk::api::RuntimeCommand::Mode,
                args,
                ..
            } => Some(args),
            _ => None,
        })
        .collect();
    assert!(
        sent_mode_args.is_empty(),
        "unexpected mode commands: {sent_mode_args:?}"
    );
}
