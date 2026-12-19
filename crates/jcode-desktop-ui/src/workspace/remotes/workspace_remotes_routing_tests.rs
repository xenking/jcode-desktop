//! Cloud and paired-machine routing through the machines panel.
use super::super::remote_tests::{click, session};
use super::*;

const WORK_ID: &str = "0123456789abcdef0123456789abcdef";
const WORK_HOST: &str = "paired:0123456789abcdef0123456789abcdef";
const OTHER_ID: &str = "abcdef0123456789abcdef0123456789";
const OTHER_HOST: &str = "paired:abcdef0123456789abcdef0123456789";

fn draft_route(model: &str, account: &str) -> jcode_sdk::ModelRouteInfo {
    jcode_sdk::ModelRouteInfo {
        model: model.into(),
        provider: "openai".into(),
        api_method: format!("openai-oauth@{account}"),
        available: true,
        detail: String::new(),
        speed_options: Vec::new(),
        reasoning_efforts: None,
        usage: None,
        account: Some(format!("openai:{account}")),
        icon: None,
    }
}

fn reply_catalog(
    w: &mut Workspace,
    cx: &mut Context<Workspace>,
    id: &str,
    model: &str,
    account: &str,
) {
    w.apply(
        Update::RemoteDraftModels {
            request_id: id.into(),
            result: Ok(harness::DraftModelCatalog {
                current: Some(model.into()),
                routes: vec![draft_route(model, account)],
            }),
        },
        cx,
    );
}

fn requested_catalog(commands: &std::sync::mpsc::Receiver<Command>, host: &str) -> String {
    let mut ids = commands.try_iter().filter_map(|command| match command {
        Command::LoadRemoteDraftModels { request_id } => Some(request_id),
        Command::CreateSession { .. } | Command::CreateRemoteSession { .. } => {
            panic!("draft catalog must not create a session")
        }
        _ => None,
    });
    let id = ids.next().expect("draft requested its model catalog");
    assert!(
        ids.next().is_none(),
        "one catalog lookup per draft identity"
    );
    assert_eq!(pending::remote_draft_host(&id), Some(host));
    id
}

fn assert_picker_account(
    workspace: &Entity<Workspace>,
    cx: &gpui::VisualTestContext,
    account: &str,
) {
    let labels = workspace.read_with(cx, |w, cx| {
        w.slots[w.active]
            .panel
            .read(cx)
            .model_source_labels_for_test(cx)
    });
    assert_eq!(labels, [account]);
}

fn pick_draft_machine(
    workspace: &Entity<Workspace>,
    vcx: &mut gpui::VisualTestContext,
    source: gpui::EntityId,
    choice: &'static str,
) {
    workspace.update_in(vcx, |w, window, cx| {
        w.show_folder_picker(Some(source), None, window, cx);
    });
    click(vcx, choice);
    click(vcx, "folder-picker-open");
    workspace.read_with(vcx, |w, _| {
        assert_eq!(w.slots[w.active].panel.entity_id(), source)
    });
}

#[gpui::test]
fn default_work_tab_never_shows_local_model_or_accounts_before_send(cx: &mut gpui::TestAppContext) {
    cx.update(crate::bind_workspace_keys);
    let (workspace, vcx, commands) = paired_workspace(cx);
    workspace.update(vcx, |w, cx| {
        w.remotes.default_host = Some(WORK_HOST.into());
        w.sync_spaces();
        w.select_row(w.space_first_row(WORK_HOST).unwrap(), 0);
        w.apply(
            Update::DraftModels {
                current: Some("gpt-local-only".into()),
                routes: vec![draft_route("gpt-local-only", "local-only")],
            },
            cx,
        );
    });
    click(vcx, "tab-new-session");
    click(vcx, "panel-model");
    let chip = workspace.read_with(vcx, |w, cx| {
        let panel = w.slots[w.active].panel.read(cx);
        assert_eq!(
            pending::remote_draft_host(&panel.session_id),
            Some(WORK_HOST)
        );
        assert!(panel.session_deferred());
        panel.composer_identity_for_test().0
    });
    assert_eq!(
        (
            chip.as_str(),
            vcx.debug_bounds("model-picker-group-label-0").is_some()
        ),
        ("Choose model", false),
        "pending Work catalog must not render the Local chip or account group",
    );
    let id = requested_catalog(&commands, WORK_HOST);
    workspace.update(vcx, |w, cx| {
        reply_catalog(w, cx, &id, "gpt-work-only", "work-only")
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("model-picker-group-label-0").is_some());
    assert_picker_account(&workspace, vcx, "work-only");
    workspace.read_with(vcx, |w, cx| {
        let panel = w.slots[w.active].panel.read(cx);
        assert_eq!(panel.composer_identity_for_test().0, "Gpt Work Only");
        assert!(panel.session_deferred());
    });
}

#[gpui::test]
fn retarget_draft_switches_catalogs_and_rejects_stale_replies(cx: &mut gpui::TestAppContext) {
    let (workspace, vcx, commands) = paired_workspace(cx);
    let directory = tempfile::tempdir().unwrap();
    let source = workspace.update(vcx, |w, cx| {
        w.remotes.paired.push(paired::Destination {
            id: OTHER_ID.into(),
            endpoint: "https://other.example".into(),
            label: "Z Other".into(),
            working_dir: "/other/default".into(),
        });
        w.sync_spaces();
        w.apply(
            Update::DraftModels {
                current: Some("gpt-local-only".into()),
                routes: vec![draft_route("gpt-local-only", "local-only")],
            },
            cx,
        );
        w.open_local_draft(Some(directory.path().display().to_string()), cx);
        w.slots[w.active].panel.entity_id()
    });
    pick_draft_machine(&workspace, vcx, source, "draft-machine-1");
    let first_work = requested_catalog(&commands, WORK_HOST);
    pick_draft_machine(&workspace, vcx, source, "draft-machine-2");
    let other = requested_catalog(&commands, OTHER_HOST);
    workspace.update(vcx, |w, cx| {
        reply_catalog(w, cx, &other, "gpt-other-only", "other-only");
        reply_catalog(w, cx, &first_work, "gpt-stale", "stale-work");
    });
    click(vcx, "panel-model");
    assert_picker_account(&workspace, vcx, "other-only");
    click(vcx, "panel-model");
    pick_draft_machine(&workspace, vcx, source, "draft-machine-0");
    click(vcx, "panel-model");
    assert_picker_account(&workspace, vcx, "local-only");
    click(vcx, "panel-model");
    pick_draft_machine(&workspace, vcx, source, "draft-machine-1");
    let second_work = requested_catalog(&commands, WORK_HOST);
    assert_ne!(first_work, second_work);
    workspace.update(vcx, |w, cx| {
        reply_catalog(w, cx, &first_work, "gpt-stale", "stale-work")
    });
    click(vcx, "panel-model");
    assert!(vcx.debug_bounds("recovery-model-message").is_some());
    assert!(vcx.debug_bounds("model-picker-group-label-0").is_none());
    workspace.update(vcx, |w, cx| {
        reply_catalog(w, cx, &second_work, "gpt-work-only", "work-only")
    });
    vcx.run_until_parked();
    assert_picker_account(&workspace, vcx, "work-only");
}

#[gpui::test]
fn legacy_work_catalog_does_not_block_first_send(cx: &mut gpui::TestAppContext) {
    cx.update(crate::bind_workspace_keys);
    let (workspace, vcx, commands) = paired_workspace(cx);
    workspace.update(vcx, |w, cx| w.open_remote_draft(WORK_HOST.into(), cx));
    click(vcx, "panel-model");
    let id = requested_catalog(&commands, WORK_HOST);
    workspace.update(vcx, |w, cx| {
        w.apply(
            Update::RemoteDraftModels {
                request_id: id.clone(),
                result: Ok(harness::DraftModelCatalog {
                    current: None,
                    routes: vec![],
                }),
            },
            cx,
        );
    });
    click(vcx, "recovery-model-close");
    click(vcx, "prompt-editor");
    vcx.simulate_input("first prompt");
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    assert!(commands.try_iter().any(|command| matches!(command,
        Command::CreateRemoteSession { host, request_id: Some(request), .. }
            if host == WORK_HOST && request == id
    )));
    let real = harness::remote_session_id(WORK_HOST, "session_ready");
    workspace.update(vcx, |w, cx| {
        w.apply(
            Update::SessionCreated {
                session: session(&real),
                request_id: Some(id),
            },
            cx,
        );
        w.slots[w.active]
            .panel
            .update(cx, |panel, cx| panel.load_history(vec![], vec![], cx));
    });
    let sent: Vec<_> = commands.try_iter().collect();
    assert!(
        !sent
            .iter()
            .any(|command| matches!(command, Command::SetModel { .. }))
    );
    assert_eq!(sent.iter().filter(|command| matches!(command,
        Command::Send { session_id, content, .. } if session_id == &real && content == "first prompt"
    )).count(), 1);
}

#[gpui::test]
fn work_draft_sends_chosen_model_effort_and_speed_before_first_prompt(
    cx: &mut gpui::TestAppContext,
) {
    use jcode_provider_core::{SpeedAvailability, SpeedMode, SpeedOption};

    cx.update(crate::bind_workspace_keys);
    let (workspace, vcx, commands) = paired_workspace(cx);
    let directory = tempfile::tempdir().unwrap();
    let source = workspace.update(vcx, |w, cx| {
        w.apply(
            Update::DraftModels {
                current: Some("gpt-local-only".into()),
                routes: vec![draft_route("gpt-local-only", "local-only")],
            },
            cx,
        );
        w.open_local_draft(Some(directory.path().display().to_string()), cx);
        w.slots[w.active].panel.entity_id()
    });
    pick_draft_machine(&workspace, vcx, source, "draft-machine-1");
    let id = requested_catalog(&commands, WORK_HOST);
    let catalog = || {
        let mut choice = draft_route("gpt-5.6-sol", "work-choice");
        choice.speed_options = vec![SpeedOption {
            mode: SpeedMode::Fast,
            availability: SpeedAvailability::Available,
            reason: None,
        }];
        harness::DraftModelCatalog {
            current: Some("gpt-5.6-terra".into()),
            routes: vec![draft_route("gpt-5.6-terra", "work-default"), choice],
        }
    };
    let reply = |w: &mut Workspace, cx: &mut Context<Workspace>, request_id| {
        w.apply(
            Update::RemoteDraftModels {
                request_id,
                result: Ok(catalog()),
            },
            cx,
        );
    };
    workspace.update(vcx, |w, cx| reply(w, cx, id));
    click(vcx, "panel-model");
    click(vcx, "model-row-speed-gpt-5.6-sol-Fast-off");
    click(vcx, "prompt-editor");
    vcx.simulate_keystrokes("cmd-a backspace");
    vcx.simulate_input("/effort high");
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("speed-mode-Fast").is_some());
    assert!(
        commands.try_recv().is_err(),
        "explicit choices still do not create a session"
    );
    vcx.simulate_input("first prompt");
    pick_draft_machine(&workspace, vcx, source, "draft-machine-0");
    workspace.read_with(vcx, |w, cx| {
        assert_eq!(
            w.slots[w.active]
                .panel
                .read(cx)
                .composer_identity_for_test(),
            ("Gpt Local Only".into(), None)
        );
    });
    pick_draft_machine(&workspace, vcx, source, "draft-machine-1");
    let id = requested_catalog(&commands, WORK_HOST);
    workspace.update(vcx, |w, cx| reply(w, cx, id.clone()));
    click(vcx, "prompt-editor");
    assert!(vcx.debug_bounds("speed-mode-Fast").is_some());
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    assert!(commands.try_iter().any(|command| matches!(command,
        Command::CreateRemoteSession { host, request_id: Some(request), .. }
            if host == WORK_HOST && request == id
    )));
    let real = harness::remote_session_id(WORK_HOST, "session_ready");
    workspace.update(vcx, |w, cx| {
        w.apply(
            Update::SessionCreated {
                session: session(&real),
                request_id: Some(id),
            },
            cx,
        );
        w.slots[w.active]
            .panel
            .update(cx, |panel, cx| panel.load_history(vec![], vec![], cx));
    });
    let order: Vec<_> = commands
        .try_iter()
        .filter_map(|command| match command {
            Command::SessionOperation {
                session_id,
                operation:
                    harness::SessionOperation::SetModelWithSpeed {
                        model,
                        effort,
                        mode,
                        ..
                    },
            } if session_id == real => {
                assert!(model.ends_with("gpt-5.6-sol"));
                assert_eq!(effort.as_deref(), Some("high"));
                assert_eq!(mode, SpeedMode::Fast);
                Some("choices")
            }
            Command::Send {
                session_id,
                content,
                ..
            } if session_id == real && content == "first prompt" => Some("prompt"),
            _ => None,
        })
        .collect();
    assert_eq!(order, ["choices", "prompt"]);
}

#[gpui::test]
fn plus_and_shortcut_create_on_work_after_leaving_a_local_panel(cx: &mut gpui::TestAppContext) {
    cx.update(crate::bind_workspace_keys);
    let (workspace, vcx, commands) = paired_workspace(cx);
    workspace.update_in(vcx, |w, window, cx| {
        w.push_test_panel("local-existing", cx);
        w.sync_spaces();
        let row = w.space_first_row(WORK_HOST).unwrap();
        w.select_row(row, 0);
        window.focus(&w.focus_handle, cx);
    });
    while commands.try_recv().is_ok() {}
    vcx.run_until_parked();
    let plus = vcx
        .debug_bounds("tab-new-session")
        .expect("new session button");
    vcx.simulate_click(plus.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    requested_catalog(&commands, WORK_HOST);
    workspace.update(vcx, |w, cx| w.request_deferred_sessions(cx));
    assert!(
        matches!(commands.try_recv(), Ok(Command::CreateRemoteSession { host, .. }) if host == WORK_HOST)
    );
    workspace.read_with(vcx, |w, _| {
        assert_eq!(w.row_host(w.active_row), Some(WORK_HOST));
        assert_eq!(w.slots[w.active].row, w.active_row);
    });
    vcx.simulate_keystrokes("super-enter");
    vcx.run_until_parked();
    requested_catalog(&commands, WORK_HOST);
    workspace.update(vcx, |w, cx| w.request_deferred_sessions(cx));
    assert!(
        matches!(commands.try_recv(), Ok(Command::CreateRemoteSession { host, .. }) if host == WORK_HOST)
    );
    workspace.read_with(vcx, |w, _| {
        assert_eq!(w.row_host(w.active_row), Some(WORK_HOST))
    });
}

#[gpui::test]
fn work_row_startup_and_reply_stay_on_work(cx: &mut gpui::TestAppContext) {
    let (workspace, vcx, commands) = paired_workspace(cx);
    workspace.update(vcx, |w, cx| {
        w.sync_spaces();
        w.remotes.default_host = Some(WORK_HOST.into());
        w.select_row(1, 0);
        w.open_startup_draft(cx);
        w.start_default_startup(cx);
        let expected = w.space_first_row(WORK_HOST).unwrap() + 1;
        assert_eq!(w.slots[w.active].row, expected, "draft appeared in Local");
        assert_eq!(w.active_row, expected);
        w.request_deferred_sessions(cx);
        let requests: Vec<_> = commands
            .try_iter()
            .filter_map(|cmd| match cmd {
                Command::CreateRemoteSession {
                    host, request_id, ..
                } => Some((host, request_id)),
                _ => None,
            })
            .collect();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].0, WORK_HOST);
        let id = harness::remote_session_id(WORK_HOST, "session_work");
        w.apply(
            Update::SessionCreated {
                session: session(&id),
                request_id: requests[0].1.clone(),
            },
            cx,
        );
        assert_eq!(w.slots[w.active].panel.session_id(cx), id);
        assert_eq!(w.slots[w.active].row, expected);
    });
}

#[gpui::test]
fn folder_picker_keeps_a_deferred_draft_in_its_machines_workspace(cx: &mut gpui::TestAppContext) {
    cx.update(crate::bind_workspace_keys);
    let (workspace, vcx, _) = paired_workspace(cx);
    let directory = tempfile::tempdir().unwrap();
    let local_row = 1;
    let (source, work_row) = workspace.update(vcx, |w, cx| {
        w.sync_spaces();
        w.select_row(local_row, 0);
        w.open_local_draft(Some(directory.path().display().to_string()), cx);
        (
            w.slots[w.active].panel.entity_id(),
            w.space_first_row(WORK_HOST).unwrap() + local_row,
        )
    });

    for (choice, host, row) in [
        ("draft-machine-1", Some(WORK_HOST), work_row),
        ("draft-machine-1", Some(WORK_HOST), work_row),
        ("draft-machine-0", None, local_row),
    ] {
        workspace.update_in(vcx, |w, window, cx| {
            w.show_folder_picker(Some(source), None, window, cx);
        });
        click(vcx, choice);
        click(vcx, "folder-picker-open");

        workspace.read_with(vcx, |w, cx| {
            let slot = &w.slots[w.active];
            assert_eq!(slot.panel.entity_id(), source, "reuse and focus the draft");
            assert_eq!(pending::remote_draft_host(&slot.panel.session_id(cx)), host);
            assert_eq!((slot.row, w.active_row), (row, row), "destination {host:?}");
            assert_eq!(w.new_session_destination().as_deref(), host);
        });
    }
}

#[gpui::test]
fn work_row_restore_repairs_a_misplaced_work_tab(cx: &mut gpui::TestAppContext) {
    let (workspace, vcx, _) = paired_workspace(cx);
    workspace.update_in(vcx, |w, window, cx| {
        w.sync_spaces();
        w.push_test_panel("session_local_tab", cx);
        let local_row = w.active_row;
        let id = harness::remote_session_id(WORK_HOST, "session_work");
        let tab = w.open_session(session(&id), cx);
        w.set_active(tab, cx);
        let mut saved = w.snapshot_inner(window, cx, true).unwrap();
        let active = saved.active;
        saved.slots[active].row = local_row;
        saved.active_row = local_row;
        saved.row_focus[local_row] = Some(active);
        let row = w.space_first_row(WORK_HOST).unwrap() + local_row;
        w.apply_snapshot(saved, cx);
        assert_eq!(w.slots[w.active].panel.session_id(cx), id);
        assert_eq!(
            w.slots[w.active].row, row,
            "saved WORK tab reopened in Local"
        );
        assert_eq!(w.active_row, row);
        assert!(
            w.slots
                .iter()
                .any(|s| s.row == local_row && s.panel.session_id(cx) == "session_local_tab")
        );
    });
}

#[gpui::test]
fn remote_picker_accepts_a_fresh_absolute_path(cx: &mut gpui::TestAppContext) {
    cx.update(crate::bind_workspace_keys);
    let (workspace, vcx, commands) = paired_workspace(cx);
    workspace.update_in(vcx, |w, window, cx| {
        w.sync_spaces();
        w.select_row(w.space_first_row(WORK_HOST).unwrap(), 0);
        w.show_folder_picker(None, None, window, cx);
        let picker = w.folder_picker(cx).unwrap();
        let search = picker.read(cx).search.clone();
        search.update(cx, |search, cx| {
            search.set_content("/work/never-before-used".into(), cx);
        });
    });
    vcx.run_until_parked();
    while matches!(
        commands.try_recv(),
        Ok(Command::ListRemoteProjectDirectories { .. })
    ) {}
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    requested_catalog(&commands, WORK_HOST);
    workspace.update(vcx, |w, cx| w.request_deferred_sessions(cx));
    assert!(
        matches!(commands.try_recv(), Ok(Command::CreateRemoteSession { host, working_dir: Some(dir), .. }) if host == WORK_HOST && dir == "/work/never-before-used")
    );
}

#[gpui::test]
fn remote_picker_browses_directories_from_the_remote_runtime(cx: &mut gpui::TestAppContext) {
    let (workspace, vcx, commands) = paired_workspace(cx);
    workspace.update_in(vcx, |w, window, cx| {
        w.sync_spaces();
        w.select_row(w.space_first_row(WORK_HOST).unwrap(), 0);
        w.show_folder_picker(None, None, window, cx);
    });
    vcx.run_until_parked();
    let request_id = match commands.try_recv() {
        Ok(Command::ListRemoteProjectDirectories {
            host,
            directory,
            request_id,
        }) => {
            assert_eq!(host, WORK_HOST);
            assert_eq!(directory, "/work/default");
            request_id
        }
        _ => panic!("expected remote listing"),
    };
    workspace.update(vcx, |w, cx| {
        w.apply(
            Update::RemoteProjectDirectories {
                request_id,
                result: Ok(vec!["/work/default/new-project".into()]),
            },
            cx,
        );
    });
    vcx.run_until_parked();
    let entry = vcx
        .debug_bounds("folder-picker-entry-0")
        .expect("remote directory entry");
    vcx.simulate_click(entry.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    workspace.read_with(vcx, |w, cx| {
        assert_eq!(
            w.folder_picker(cx).unwrap().read(cx).dir,
            PathBuf::from("/work/default/new-project")
        );
    });
}

#[gpui::test]
fn explicit_remote_project_paths_reach_non_paired_targets(cx: &mut gpui::TestAppContext) {
    let (workspace, vcx, commands) = paired_workspace(cx);
    for host in ["my-ssh-machine", MANAGED_CLOUD_HOST] {
        workspace.update(vcx, |w, cx| {
            w.open_remote_draft_in(host.into(), Some("/remote/project".into()), cx);
        });
        requested_catalog(&commands, host);
        workspace.update(vcx, |w, cx| w.request_deferred_sessions(cx));
        assert!(
            matches!(commands.try_recv(), Ok(Command::CreateRemoteSession { host: actual, working_dir: Some(dir), .. }) if actual == host && dir == "/remote/project")
        );
    }
}

#[gpui::test]
fn new_session_action_and_button_use_the_active_machine(cx: &mut gpui::TestAppContext) {
    let (workspace, vcx, commands) = paired_workspace(cx);
    workspace.update_in(vcx, |w, window, cx| {
        w.sync_spaces();
        w.active_row = w.space_first_row(WORK_HOST).unwrap();
        w.new_panel(&NewPanel, window, cx);
        w.open_new_session(cx);
    });
    for _ in 0..2 {
        assert!(
            matches!(commands.try_recv(), Ok(Command::LoadRemoteDraftModels { request_id })
            if pending::remote_draft_host(&request_id) == Some(WORK_HOST))
        );
        assert!(matches!(
            commands.try_recv(),
            Ok(Command::LoadRemoteDraftSkills { .. })
        ));
    }
    assert!(commands.try_recv().is_err());
    workspace.update(vcx, |w, cx| w.request_deferred_sessions(cx));
    for _ in 0..2 {
        assert!(
            matches!(commands.try_recv(), Ok(Command::CreateRemoteSession { host, .. })
            if host == WORK_HOST)
        );
    }
}

#[gpui::test]
fn project_picker_creates_on_the_selected_remote_machine(cx: &mut gpui::TestAppContext) {
    let (workspace, vcx, commands) = paired_workspace(cx);
    workspace.update_in(vcx, |w, window, cx| {
        w.sync_spaces();
        w.active_row = w.space_first_row(WORK_HOST).unwrap();
        w.show_folder_picker(None, None, window, cx);
        let picker = w.folder_picker(cx).unwrap();
        picker.update(cx, |picker, cx| {
            assert_eq!(picker.remote_host(), Some(WORK_HOST));
            assert_eq!(picker.dir, PathBuf::from("/work/default"));
            picker.browse_to(PathBuf::from("/remote/project"), cx);
            picker.choose(cx);
        });
    });
    vcx.run_until_parked();
    requested_catalog(&commands, WORK_HOST);
    workspace.update(vcx, |w, cx| w.request_deferred_sessions(cx));
    assert!(
        matches!(commands.try_recv(), Ok(Command::CreateRemoteSession {
        host, working_dir: Some(dir), ..
    }) if host == WORK_HOST && dir == "/remote/project")
    );
}

#[gpui::test]
fn remote_project_picker_keeps_its_machine_after_reload(cx: &mut gpui::TestAppContext) {
    let (workspace, vcx, commands) = paired_workspace(cx);
    workspace.update_in(vcx, |w, window, cx| {
        w.sync_spaces();
        w.active_row = w.space_first_row(WORK_HOST).unwrap();
        w.show_folder_picker(None, None, window, cx);
    });
    let snapshot = vcx.update(|window, cx| workspace.read(cx).snapshot(window, cx).unwrap());
    assert_eq!(
        snapshot.folder_picker_remote_host.as_deref(),
        Some(WORK_HOST)
    );
    let restored = WorkspaceSnapshot::decode(&snapshot.encode().unwrap()).unwrap();
    workspace.update(vcx, |w, cx| w.apply_snapshot(restored, cx));
    vcx.run_until_parked();
    while commands.try_recv().is_ok() {}
    let open = vcx
        .debug_bounds("folder-picker-open")
        .expect("restored picker");
    vcx.simulate_click(open.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    workspace.update(vcx, |w, cx| w.request_deferred_sessions(cx));
    assert!(commands.try_iter().any(|command| matches!(command,
        Command::CreateRemoteSession { host, working_dir: Some(dir), .. }
            if host == WORK_HOST && dir == "/work/default"
    )));
}

/// The routing view speaks for this desktop's daemon. A panel whose session
/// belongs to a paired machine must not receive it, while a local panel still
/// does, so the paired panel never offers this machine's accounts or pool.
#[gpui::test]
fn paired_panels_never_receive_this_machines_routing_view(cx: &mut gpui::TestAppContext) {
    let (workspace, vcx, _commands) = paired_workspace(cx);
    let remote_id = harness::remote_session_id(WORK_HOST, "session_work");
    let late_remote_id = harness::remote_session_id(WORK_HOST, "session_late");
    workspace.update(vcx, |w, cx| {
        w.open_session(session(&remote_id), cx);
        w.open_session(session("session_local"), cx);
        w.set_test_routing_view(crate::routing::feed::panel_fixture(), cx);
        w.open_session(session(&late_remote_id), cx);
    });
    vcx.run_until_parked();
    workspace.read_with(vcx, |w, cx| {
        assert!(
            w.routing_view.is_some(),
            "the local daemon reported a routing view"
        );
        let panel = |id: &str| {
            w.slots
                .iter()
                .find(|slot| slot.panel.session_id(cx) == id)
                .unwrap_or_else(|| panic!("no slot for {id}"))
        };
        assert!(
            !panel(&remote_id).panel.read(cx).test_has_routing_view(),
            "a paired session is served by its own runtime"
        );
        assert!(
            !panel(&late_remote_id)
                .panel
                .read(cx)
                .test_has_routing_view(),
            "a paired session opened after the view arrived"
        );
        assert!(
            panel("session_local")
                .panel
                .read(cx)
                .test_has_routing_view(),
            "a local session still reads the view"
        );
    });
}

fn paired_workspace(
    cx: &mut gpui::TestAppContext,
) -> (
    Entity<Workspace>,
    &mut gpui::VisualTestContext,
    std::sync::mpsc::Receiver<Command>,
) {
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
        w.show_machines(cx);
        w
    });
    (workspace, vcx, commands)
}

fn fail(
    workspace: &Entity<Workspace>,
    vcx: &mut gpui::VisualTestContext,
    kind: jcode_sdk::PairedFailure,
) {
    workspace.update(vcx, |w, cx| {
        w.apply(
            Update::RemoteStatus {
                host: WORK_HOST.into(),
                message: format!("Remote session failed: {kind:?}"),
                request_id: None,
                failed: true,
                failure: Some(crate::connect_failure::ConnectFailure::from_error(
                    &jcode_sdk::Error::new(jcode_sdk::ErrorKind::Paired(kind), "cause"),
                )),
            },
            cx,
        );
    });
    vcx.run_until_parked();
    // Machines slides into view. Settle it so the row has painted bounds.
    vcx.executor().advance_clock(Duration::from_secs(2));
    vcx.run_until_parked();
}

#[test]
fn labels_published_by_another_thread_never_rename_this_threads_machine() {
    let destination = |label: &str| paired::Destination {
        id: WORK_ID.into(),
        endpoint: "https://work.example".into(),
        label: label.into(),
        working_dir: "/work/default".into(),
    };
    jcode_desktop_harness::paired::publish_labels(&[destination("WORK")]);
    // A parallel test building its own workspace publishes its own machines.
    std::thread::spawn(|| jcode_desktop_harness::paired::publish_labels(&[]))
        .join()
        .unwrap();
    assert_eq!(machines::machine_label(WORK_HOST), "WORK");
}

#[gpui::test]
fn paired_machine_creates_sessions_in_multiple_remote_projects(cx: &mut gpui::TestAppContext) {
    let (workspace, vcx, commands) = paired_workspace(cx);
    for path in ["/work/one", "/work/two"] {
        workspace.update(vcx, |w, cx| {
            w.remotes.path_inputs[WORK_HOST]
                .update(cx, |input, cx| input.set_content(path.into(), cx));
        });
        click(vcx, "machine-connect-2");
        assert!(
            matches!(commands.try_recv(), Ok(Command::CreateRemoteSession { host, working_dir: Some(dir), .. })
            if host == WORK_HOST && dir == path)
        );
    }
}

#[gpui::test]
fn machine_rows_keep_their_actions_inside_the_row_at_narrow_and_wide_widths(
    cx: &mut gpui::TestAppContext,
) {
    let (workspace, vcx, _commands) = paired_workspace(cx);
    fail(&workspace, vcx, jcode_sdk::PairedFailure::Unresolved);
    for width in [420.0, 700.0, 1600.0] {
        vcx.simulate_resize(gpui::size(px(width), px(900.0)));
        vcx.executor().advance_clock(Duration::from_secs(2));
        vcx.run_until_parked();
        let row = vcx.debug_bounds("machine-row-2").unwrap();
        let mut previous_right = None;
        for selector in [
            "machine-connect-2",
            "machine-sessions-2",
            "machine-default-2",
        ] {
            let pill = vcx.debug_bounds(selector).unwrap();
            assert!(
                pill.left() >= row.left() && pill.right() <= row.right(),
                "{selector} escapes its row at {width}: {pill:?} vs {row:?}"
            );
            if let Some(right) = previous_right {
                assert!(
                    pill.left() >= right,
                    "{selector} overlaps its neighbour at {width}"
                );
            }
            previous_right = Some(pill.right());
        }
        let status = vcx.debug_bounds("machine-status-2").unwrap();
        let connect = vcx.debug_bounds("machine-connect-2").unwrap();
        let same_line = status.top() < connect.bottom() && connect.top() < status.bottom();
        assert!(
            !same_line || status.right() <= connect.left(),
            "status runs under the actions at {width}: {status:?} vs {connect:?}"
        );
    }
}

#[gpui::test]
fn a_second_paired_machine_can_be_renamed_in_place(cx: &mut gpui::TestAppContext) {
    let store = tempfile::tempdir().unwrap();
    let _isolated = paired::isolate_store_for_tests(store.path());
    let (workspace, vcx, commands) = paired_workspace(cx);
    let lab = paired::Destination {
        id: "fedcba9876543210fedcba9876543210".into(),
        endpoint: "https://lab.example".into(),
        label: "LAB".into(),
        working_dir: "/lab".into(),
    };
    let lab_host = lab.host();
    let work = workspace.read_with(vcx, |w, _| w.remotes.paired[0].clone());
    paired::write_all_for_tests(&[work.clone(), lab.clone()]).unwrap();
    workspace.update(vcx, |w, cx| {
        w.remotes.paired.push(lab.clone());
        w.remotes.default_host = Some(WORK_HOST.into());
        w.show_machines(cx);
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("machine-pair").is_some());
    assert!(vcx.debug_bounds("machine-name-2").is_some());
    assert!(vcx.debug_bounds("machine-name-3").is_some());
    assert!(vcx.debug_bounds("machine-rename-3").is_none());

    let rename = |vcx: &mut gpui::VisualTestContext, text: &str| {
        workspace.update(vcx, |w, cx| {
            w.remotes.label_inputs[&lab_host]
                .update(cx, |input, cx| input.set_content(text.into(), cx));
        });
        vcx.run_until_parked();
        click(vcx, "machine-rename-3");
    };
    for bad in ["   ", "two\u{7}bells"] {
        rename(vcx, bad);
        workspace.read_with(vcx, |w, _| {
            assert_eq!(w.remotes.paired[1].label, "LAB");
            assert!(w.remotes.row_notices.contains_key(&lab_host));
        });
    }
    rename(vcx, "GPU box");
    workspace.read_with(vcx, |w, _| {
        assert_eq!(
            w.remotes.paired,
            vec![
                work.clone(),
                paired::Destination {
                    label: "GPU box".into(),
                    ..lab.clone()
                }
            ]
        );
        assert_eq!(w.remotes.default_host.as_deref(), Some(WORK_HOST));
        assert!(!w.remotes.row_notices.contains_key(&lab_host));
    });
    assert_eq!(machines::machine_label(&lab_host), "GPU box");
    assert_eq!(machines::machine_label(WORK_HOST), "WORK");
    let stored = paired::list().unwrap();
    assert_eq!(stored[1].label, "GPU box");
    assert_eq!(
        (stored[1].id.as_str(), stored[1].endpoint.as_str()),
        (lab.id.as_str(), "https://lab.example")
    );
    assert_eq!(stored[0], work);
    // Renaming neither re-pairs nor connects.
    assert!(commands.try_recv().is_err());
    assert!(workspace.read_with(vcx, |w, _| w.remotes.pairing.is_none()));
}

#[gpui::test]
fn paired_machine_path_is_editable_and_must_be_absolute(cx: &mut gpui::TestAppContext) {
    let (workspace, vcx, commands) = paired_workspace(cx);
    assert!(vcx.debug_bounds("machine-path-save-2").is_none());
    workspace.update(vcx, |w, cx| {
        w.remotes.path_inputs[WORK_HOST]
            .update(cx, |input, cx| input.set_content("relative".into(), cx));
    });
    click(vcx, "machine-connect-2");
    assert!(commands.try_recv().is_err());
    assert!(vcx.debug_bounds("machine-notice-2").is_some());
    assert!(vcx.debug_bounds("machine-path-save-2").is_some());
}

#[gpui::test]
fn unreachable_paired_machine_shows_its_cause_inside_its_row_and_retry_reconnects(
    cx: &mut gpui::TestAppContext,
) {
    let (workspace, vcx, commands) = paired_workspace(cx);
    fail(&workspace, vcx, jcode_sdk::PairedFailure::Unresolved);
    workspace.read_with(vcx, |w, _| {
        let notice = &w.remotes.row_notices[WORK_HOST];
        assert_eq!(
            notice.summary,
            "Can't reach WORK (name did not resolve). Is Tailscale or the VPN on?"
        );
        assert!(!w.remotes.status.clone().unwrap().contains("paired:"));
    });
    assert!(vcx.debug_bounds("machine-notice-2").is_some());
    assert!(vcx.debug_bounds("machine-connection-status").is_none());
    click(vcx, "machine-notice-action-2");
    assert!(
        matches!(commands.try_recv(), Ok(Command::CreateRemoteSession { host, .. }) if host == WORK_HOST)
    );
    assert!(vcx.debug_bounds("machines-picker").is_some());
    // The next attempt's progress clears the old error from the row.
    workspace.update(vcx, |w, cx| {
        w.apply(
            Update::RemoteStatus {
                host: WORK_HOST.into(),
                message: "Connected to WORK".into(),
                request_id: None,
                failed: false,
                failure: None,
            },
            cx,
        );
    });
    vcx.run_until_parked();
    vcx.executor().advance_clock(Duration::from_secs(2));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("machine-notice-2").is_none());
    workspace.read_with(vcx, |w, _| assert!(w.remotes.reachable.contains(WORK_HOST)));
}

#[gpui::test]
fn revoked_paired_machine_offers_repair_inside_its_row(cx: &mut gpui::TestAppContext) {
    let (workspace, vcx, commands) = paired_workspace(cx);
    fail(&workspace, vcx, jcode_sdk::PairedFailure::Revoked);
    workspace.read_with(vcx, |w, _| {
        assert_eq!(
            w.remotes.row_notices[WORK_HOST].summary,
            "WORK no longer accepts this device. Pair it again."
        );
    });
    click(vcx, "machine-notice-action-2");
    assert!(commands.try_recv().is_err());
    workspace.read_with(vcx, |w, cx| {
        let form = w.remotes.pairing.as_ref().unwrap();
        assert_eq!(form.repair.as_deref(), Some(WORK_HOST));
        assert_eq!(
            form.endpoint.read(cx).snapshot().content,
            "https://work.example"
        );
        assert_eq!(form.label.read(cx).snapshot().content, "WORK");
    });
    assert!(vcx.debug_bounds("machine-pairing-form").is_some());
}

#[gpui::test]
fn iroh_machine_row_lists_and_opens_sessions_on_that_machine(cx: &mut gpui::TestAppContext) {
    let endpoint = format!("iroh:{}", "a1".repeat(32));
    let (bridge, commands) = harness::spawn_recording();
    let (workspace, vcx) = cx.add_window_view(|_, cx| {
        let mut workspace = Workspace::for_test(learning::Coach::new(), cx);
        workspace.bridge = bridge;
        workspace.remotes = Machines::default();
        workspace.remotes.hosts.push(endpoint.clone());
        workspace.show_machines(cx);
        workspace
    });

    vcx.run_until_parked();
    click(vcx, "machine-sessions-1");
    let request_id = commands
        .try_iter()
        .find_map(|command| match command {
            Command::ListRemoteSessions { host, request_id } if host == endpoint => {
                Some(request_id)
            }
            _ => None,
        })
        .expect("the iroh row must request that endpoint's sessions");

    let id = harness::remote_session_id(&endpoint, "session_remote");
    vcx.update(|_, cx| {
        Workspace::dispatch_bridge_batch(
            &workspace,
            vec![Update::RemoteSessions {
                request_id,
                result: Ok(vec![session(&id)]),
            }],
            cx,
        );
    });
    vcx.run_until_parked();
    click(vcx, "cloud-open-session-0");
    assert!(commands.try_iter().any(|command| matches!(
        command, Command::Watch { session_id } if session_id == id
    )));
}

#[gpui::test]
fn machines_picker_routes_named_cloud_connect_default_and_session_open(
    cx: &mut gpui::TestAppContext,
) {
    let (bridge, commands) = harness::spawn_recording();
    let (workspace, vcx) = cx.add_window_view(|_, cx| {
        let mut workspace = Workspace::for_test(learning::Coach::new(), cx);
        workspace.bridge = bridge;
        workspace.remotes = Machines::default();
        workspace.show_machines(cx);
        workspace
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("machine-connect-1").is_some());
    assert!(vcx.debug_bounds("machine-connect-2").is_none());

    workspace.update(vcx, |w, cx| {
        w.remotes.registered = vec![
            RegisteredMachine {
                name: "ai-core".into(),
                is_default: true,
                last_seen_at: Some(1_795_236_600_000),
            },
            RegisteredMachine {
                name: "studio".into(),
                is_default: false,
                last_seen_at: None,
            },
        ];
        cx.notify();
    });
    click(vcx, "machine-default-2");
    workspace.read_with(vcx, |w, _| {
        assert_eq!(w.remotes.default_host.as_deref(), Some("cloud:ai-core"))
    });
    assert!(commands.try_recv().is_err());
    click(vcx, "machine-sessions-2");
    let first = match commands.try_recv().unwrap() {
        Command::ListRemoteSessions { host, request_id } if host == "cloud:ai-core" => request_id,
        _ => panic!("expected ai-core catalog request"),
    };
    click(vcx, "machine-sessions-3");
    let second = match commands.try_recv().unwrap() {
        Command::ListRemoteSessions { host, request_id } if host == "cloud:studio" => request_id,
        _ => panic!("expected studio catalog request"),
    };
    workspace.update(vcx, |w, cx| {
        w.apply_machine_sessions(first, Ok(vec![session("cloud://ai-core/not-current")]));
        cx.notify();
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("cloud-open-session-0").is_none());
    workspace.update(vcx, |w, cx| {
        w.apply_machine_sessions(second, Ok(vec![session("cloud://studio/session-existing")]));
        cx.notify();
    });
    click(vcx, "cloud-open-session-0");
    assert!(
        matches!(commands.try_recv(), Ok(Command::Watch { session_id }) if session_id == "cloud://studio/session-existing")
    );

    tests::open_test_machines(&workspace, vcx);
    click(vcx, "machine-connect-3");
    assert!(
        matches!(commands.try_recv(), Ok(Command::CreateRemoteSession { host, working_dir: None, .. }) if host == "cloud:studio")
    );
    workspace.update(vcx, |w, cx| w.open_default_draft(None, cx));
    requested_catalog(&commands, "cloud:ai-core");
    workspace.update(vcx, |w, cx| w.request_deferred_sessions(cx));
    assert!(
        matches!(commands.try_recv(), Ok(Command::CreateRemoteSession { host, working_dir: None, .. }) if host == "cloud:ai-core")
    );
}

#[test]
fn cloud_active_detector_requires_connected_nonclosing_exact_namespace() {
    let id = "ssh://jcode-cloud-alpha/session";
    assert!(live_cloud_panel(false, id, true, false, true));
    assert!(!live_cloud_panel(false, id, true, false, false));
    assert!(live_cloud_panel(false, id, true, false, true));
    // A lost old panel must not keep checks alive once a new live one closes.
    assert!(
        ![(false, false), (true, true)]
            .into_iter()
            .any(|(closing, connected)| live_cloud_panel(closing, id, true, false, connected))
    );
    assert!(!live_cloud_panel(true, id, true, false, true));
    assert!(!live_cloud_panel(false, id, false, false, true));
    assert!(!live_cloud_panel(false, id, true, true, true));
    for id in [
        "local",
        "startup://draft",
        "ssh://other/session",
        "ssh://jcode-cloud-alpha-evil/session",
        "ssh://jcode-cloud-alpha/",
    ] {
        assert!(!live_cloud_panel(false, id, true, false, true));
    }
}

#[gpui::test]
fn managed_and_legacy_cloud_defaults_connect_only_to_managed_cloud(cx: &mut gpui::TestAppContext) {
    let (bridge, commands) = harness::spawn_recording();
    let workspace = cx.new(|cx| {
        let mut workspace = Workspace::for_test(learning::Coach::new(), cx);
        workspace.bridge = bridge;
        workspace
    });
    workspace.update(cx, |workspace, cx| {
        for host in [MANAGED_CLOUD_HOST, cloud_alpha::HOST] {
            workspace.remotes.default_host = Some(host.into());
            workspace.create_default_session(
                Some("/local-only".into()),
                Some(Panel::STARTUP_SESSION_ID.into()),
                cx,
            );
            assert!(
                matches!(
                    commands.try_recv(),
                    Ok(Command::CreateRemoteSession { host, working_dir: None, request_id: Some(id) })
                        if host == MANAGED_CLOUD_HOST && id == Panel::STARTUP_SESSION_ID
                ),
                "cloud must never fall back to SSH aliases, the AWS alpha, or local"
            );
            assert!(commands.try_recv().is_err());
            assert!(
                workspace.remotes.cloud.take_updates().is_empty(),
                "must not invoke the personal AWS helper"
            );
            assert!(!workspace.remotes.startup_failed);
            assert_eq!(
                workspace.remotes.default_host.as_deref(),
                Some(MANAGED_CLOUD_HOST)
            );
        }
    });
}

#[gpui::test]
fn managed_and_legacy_cloud_connect_open_a_managed_draft(cx: &mut gpui::TestAppContext) {
    let (bridge, commands) = harness::spawn_recording();
    let workspace = cx.new(|cx| {
        let mut workspace = Workspace::for_test(learning::Coach::new(), cx);
        workspace.bridge = bridge;
        workspace
    });
    workspace.update(cx, |workspace, cx| {
        for host in [MANAGED_CLOUD_HOST, cloud_alpha::HOST] {
            workspace.connect_machine(Some(host.into()), cx);
            let panel = workspace.slots[workspace.active].panel.read(cx);
            let id = panel.session_id.clone();
            assert_eq!(pending::remote_draft_host(&id), Some(MANAGED_CLOUD_HOST));
            assert!(panel.status.contains(MANAGED_CLOUD_STARTING));
            assert!(matches!(
                commands.try_recv(),
                Ok(Command::CreateRemoteSession { host, request_id: Some(request), .. })
                    if host == MANAGED_CLOUD_HOST && request == id
            ));
            assert!(workspace.remotes.cloud.take_updates().is_empty());
        }
    });
}

#[test]
fn managed_names_never_rewrite_existing_ssh_session_ids() {
    assert_eq!(new_session_host(cloud_alpha::HOST), MANAGED_CLOUD_HOST);
    assert_eq!(new_session_host("my-server"), "my-server");
    assert!(!managed_destination("jcode-cloud-evil"));
    assert!(!managed_destination("ssh://jcode-cloud-alpha/session"));
}
