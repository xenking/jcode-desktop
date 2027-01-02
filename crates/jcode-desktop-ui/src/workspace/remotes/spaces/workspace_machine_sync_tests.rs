//! A machine's Desktop state in its own daemon: what this Desktop writes, what
//! it shows from another Desktop's changes, and how a machine that is lost or
//! too old leaves everything else working.
use super::*;
use jcode_desktop_harness::harness::{LinkStatus, MachineStateEvent};
use jcode_desktop_harness::paired;
use jcode_sdk::api::{DesktopStateChange, DesktopStateEntry};
use jcode_sdk::desktop_state::{DesktopStatePut, DesktopStateSnapshot};
use serde_json::{Value, json};
use std::sync::mpsc::Receiver;

const WORK: &str = "paired:0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a";

fn machine() -> paired::Destination {
    paired::Destination {
        id: "0a".repeat(16),
        endpoint: "https://work.example".into(),
        label: "work".into(),
        working_dir: "/work".into(),
    }
}

fn entry(key: &str, rev: u64, value: Option<Value>) -> DesktopStateEntry {
    DesktopStateEntry {
        key: key.into(),
        rev,
        value,
    }
}

fn draft(text: &str) -> Value {
    json!({"v": 1, "text": text, "cursor": text.len()})
}

fn panel(session: &str, title: &str) -> Value {
    json!({"v": 1, "kind": "session", "session_id": session, "title": title})
}

fn snapshot(rev: u64, entries: Vec<DesktopStateEntry>) -> MachineStateEvent {
    MachineStateEvent::Snapshot(DesktopStateSnapshot {
        space: "desktop".into(),
        rev,
        entries,
    })
}

fn new_workspace(
    cx: &mut gpui::TestAppContext,
    with_machine: bool,
) -> (
    Entity<Workspace>,
    &mut gpui::VisualTestContext,
    Receiver<Command>,
) {
    let (bridge, commands) = harness::spawn_recording();
    let (workspace, vcx) = cx.add_window_view(move |_, cx| {
        let mut w = Workspace::for_test(learning::Coach::new(), cx);
        w.bridge = bridge;
        if with_machine {
            w.remotes.paired = vec![machine()];
            paired::publish_labels(&w.remotes.paired);
            w.sync_spaces();
        }
        w
    });
    vcx.run_until_parked();
    (workspace, vcx, commands)
}

fn link(
    vcx: &mut gpui::VisualTestContext,
    w: &Entity<Workspace>,
    host: Option<&str>,
    status: LinkStatus,
) {
    w.update(vcx, |w, cx| {
        w.apply(
            Update::MachineLink {
                host: host.map(str::to_owned),
                status,
            },
            cx,
        );
    });
}

fn state(
    vcx: &mut gpui::VisualTestContext,
    w: &Entity<Workspace>,
    host: Option<&str>,
    event: MachineStateEvent,
) {
    w.update(vcx, |w, cx| {
        w.apply(
            Update::MachineState {
                host: host.map(str::to_owned),
                event,
            },
            cx,
        );
    });
}

fn changed(rev: u64, entries: Vec<DesktopStateEntry>) -> MachineStateEvent {
    MachineStateEvent::Changed {
        rev,
        device: "other".into(),
        entries,
    }
}

fn tick(vcx: &mut gpui::VisualTestContext, w: &Entity<Workspace>) {
    w.update_in(vcx, |w, window, cx| w.machine_sync_tick(window, cx));
}

/// Every write queued so far, as (expected revision, changes).
fn writes(commands: &Receiver<Command>) -> Vec<(u64, u64, Vec<DesktopStateChange>)> {
    commands
        .try_iter()
        .filter_map(|command| match command {
            Command::PutMachineState {
                token,
                expected_rev,
                changes,
                ..
            } => Some((token, expected_rev, changes)),
            _ => None,
        })
        .collect()
}

/// The daemon accepts a write: it answers with the entries that changed.
fn applied(
    vcx: &mut gpui::VisualTestContext,
    w: &Entity<Workspace>,
    host: Option<&str>,
    write: &(u64, u64, Vec<DesktopStateChange>),
    rev: u64,
) {
    let entries = write
        .2
        .iter()
        .map(|change| entry(&change.key, rev, change.value.clone()))
        .collect();
    w.update(vcx, |w, cx| {
        w.apply(
            Update::MachineStatePut {
                host: host.map(str::to_owned),
                token: write.0,
                result: Ok(DesktopStatePut::Applied { rev, entries }),
            },
            cx,
        );
    });
}

fn set_draft(vcx: &mut gpui::VisualTestContext, w: &Entity<Workspace>, index: usize, text: &str) {
    w.update(vcx, |w, cx| {
        let draft = serde_json::from_value(draft(text)).unwrap();
        w.slots[index]
            .panel
            .update_chat(cx, |panel, cx| panel.apply_shared_draft(Some(&draft), cx));
    });
}

fn draft_text(vcx: &mut gpui::VisualTestContext, w: &Entity<Workspace>, index: usize) -> String {
    w.read_with(vcx, |w, cx| {
        w.slots[index]
            .panel
            .read_chat(cx)
            .unwrap()
            .shared_draft(cx)
            .text
    })
}

fn put_value(changes: &[DesktopStateChange], key: &str) -> Option<Value> {
    changes.iter().find(|c| c.key == key)?.value.clone()
}

#[gpui::test]
fn a_draft_typed_here_is_written_to_the_machines_daemon(cx: &mut gpui::TestAppContext) {
    let (w, vcx, commands) = new_workspace(cx, false);
    w.update(vcx, |w, cx| w.push_test_panel("session_fox_1_aa", cx));
    link(vcx, &w, None, LinkStatus::Connected);
    state(vcx, &w, None, snapshot(0, vec![]));
    let seed = writes(&commands);
    assert_eq!(seed.len(), 1);
    let (_, expected_rev, changes) = &seed[0];
    assert_eq!(*expected_rev, 0);
    assert!(put_value(changes, "layout").is_some());
    assert_eq!(
        put_value(changes, "panel/session_fox_1_aa").unwrap()["session_id"],
        "session_fox_1_aa"
    );
    applied(vcx, &w, None, &seed[0], 1);

    set_draft(vcx, &w, 0, "dear daemon");
    tick(vcx, &w);
    let typed = writes(&commands);
    assert_eq!(typed.len(), 1, "only the changed entry is written");
    assert_eq!(typed[0].1, 1, "on top of the revision the machine is at");
    assert_eq!(
        put_value(&typed[0].2, "draft/session_fox_1_aa").unwrap()["text"],
        "dear daemon"
    );
    assert!(put_value(&typed[0].2, "layout").is_none());

    applied(vcx, &w, None, &typed[0], 2);
    tick(vcx, &w);
    tick(vcx, &w);
    assert!(writes(&commands).is_empty());
}

#[gpui::test]
fn another_desktops_draft_appears_in_the_panel_without_echoing_back(cx: &mut gpui::TestAppContext) {
    let (w, vcx, commands) = new_workspace(cx, false);
    w.update(vcx, |w, cx| w.push_test_panel("session_fox_1_aa", cx));
    link(vcx, &w, None, LinkStatus::Connected);
    state(vcx, &w, None, snapshot(0, vec![]));
    applied(vcx, &w, None, &writes(&commands)[0], 1);

    state(
        vcx,
        &w,
        None,
        changed(
            2,
            vec![entry(
                "draft/session_fox_1_aa",
                2,
                Some(draft("from the other desktop")),
            )],
        ),
    );
    assert_eq!(draft_text(vcx, &w, 0), "from the other desktop");
    tick(vcx, &w);
    tick(vcx, &w);
    assert!(
        writes(&commands).is_empty(),
        "showing it is not a change to write back"
    );
    state(
        vcx,
        &w,
        None,
        changed(3, vec![entry("draft/session_fox_1_aa", 3, None)]),
    );
    assert_eq!(draft_text(vcx, &w, 0), "");
}

#[gpui::test]
fn the_composer_being_typed_in_keeps_its_draft_over_another_desktops(
    cx: &mut gpui::TestAppContext,
) {
    let (w, vcx, commands) = new_workspace(cx, false);
    w.update(vcx, |w, cx| w.push_test_panel("session_fox_1_aa", cx));
    link(vcx, &w, None, LinkStatus::Connected);
    state(vcx, &w, None, snapshot(0, vec![]));
    applied(vcx, &w, None, &writes(&commands)[0], 1);
    set_draft(vcx, &w, 0, "mine, typing now");
    w.update(vcx, |w, _| {
        w.machine_sync
            .typing
            .insert("draft/session_fox_1_aa".into());
    });
    state(
        vcx,
        &w,
        None,
        changed(
            2,
            vec![entry("draft/session_fox_1_aa", 2, Some(draft("theirs")))],
        ),
    );
    assert_eq!(draft_text(vcx, &w, 0), "mine, typing now");
    let rewrites = writes(&commands);
    assert_eq!(
        rewrites.len(),
        1,
        "the focused draft is written over theirs"
    );
    assert_eq!(rewrites[0].1, 2, "on top of their revision, so it wins");
    assert_eq!(
        put_value(&rewrites[0].2, "draft/session_fox_1_aa").unwrap()["text"],
        "mine, typing now"
    );
}

#[gpui::test]
fn a_fresh_desktop_restores_a_paired_machines_panels_layout_and_drafts_from_its_daemon(
    cx: &mut gpui::TestAppContext,
) {
    let (w, vcx, commands) = new_workspace(cx, true);
    link(vcx, &w, Some(WORK), LinkStatus::Connected);
    state(
        vcx,
        &w,
        Some(WORK),
        snapshot(
            5,
            vec![
                entry(
                    "layout",
                    5,
                    Some(json!({"v": 1, "rows": [
                        [{"panel": "session_work_1", "width": 0.5}, {"panel": "session_work_2", "width": 0.5}],
                        [],
                        [{"panel": "session_work_3", "width": 1.0}],
                    ]})),
                ),
                entry(
                    "panel/session_work_1",
                    1,
                    Some(panel("session_work_1", "Deploy checks")),
                ),
                entry(
                    "panel/session_work_2",
                    2,
                    Some(panel("session_work_2", "Fix flaky CI")),
                ),
                entry(
                    "panel/session_work_3",
                    3,
                    Some(panel("session_work_3", "Triage alerts")),
                ),
                entry("draft/session_work_2", 4, Some(draft("half a thought"))),
            ],
        ),
    );
    let rows: Vec<(String, usize)> = w.read_with(vcx, |w, cx| {
        w.slots
            .iter()
            .map(|slot| (slot.panel.session_id(cx).to_owned(), slot.row))
            .collect()
    });
    let remote = |name: &str| harness::remote_session_id(WORK, name);
    assert_eq!(
        rows,
        [
            (remote("session_work_1"), ROWS_PER_SPACE),
            (remote("session_work_2"), ROWS_PER_SPACE),
            (remote("session_work_3"), ROWS_PER_SPACE + 2),
        ],
        "each panel is back in its own workspace of that machine, in order"
    );
    assert_eq!(draft_text(vcx, &w, 1), "half a thought");
    assert_eq!(w.read_with(vcx, |w, _| w.slots[0].width_fraction), 0.5);
    assert!(
        writes(&commands).is_empty(),
        "restoring changes nothing on the daemon"
    );
    assert!(
        w.read_with(vcx, |w, _| w.machine_state_applied(None))
            .is_none()
    );
}

#[gpui::test]
fn a_panel_another_desktop_closed_closes_here_and_a_moved_one_moves(cx: &mut gpui::TestAppContext) {
    let (w, vcx, _commands) = new_workspace(cx, true);
    link(vcx, &w, Some(WORK), LinkStatus::Connected);
    let layout = |rows: Value| entry("layout", 9, Some(json!({"v": 1, "rows": rows})));
    state(
        vcx,
        &w,
        Some(WORK),
        snapshot(
            4,
            vec![
                layout(
                    json!([[{"panel": "session_a", "width": 0.5}, {"panel": "session_b", "width": 0.5}]]),
                ),
                entry("panel/session_a", 1, Some(panel("session_a", "A"))),
                entry("panel/session_b", 2, Some(panel("session_b", "B"))),
            ],
        ),
    );
    state(
        vcx,
        &w,
        Some(WORK),
        changed(
            6,
            vec![
                layout(json!([[], [], [{"panel": "session_a", "width": 1.0}]])),
                entry("panel/session_b", 6, None),
            ],
        ),
    );
    w.read_with(vcx, |w, cx| {
        let a = w
            .slots
            .iter()
            .find(|s| s.panel.session_id(cx).ends_with("session_a"))
            .unwrap();
        assert_eq!((a.row, a.width_fraction), (ROWS_PER_SPACE + 2, 1.0));
        let b = harness::remote_session_id(WORK, "session_b");
        assert!(
            w.slots
                .iter()
                .filter(|s| s.panel.session_id(cx) == b)
                .all(|s| s.closing),
            "B starts closing at once"
        );
    });
}

#[gpui::test]
fn panels_reorder_to_the_order_another_desktop_chose(cx: &mut gpui::TestAppContext) {
    let (w, vcx, _commands) = new_workspace(cx, false);
    link(vcx, &w, None, LinkStatus::Connected);
    let layout = |order: [&str; 3]| {
        let slots: Vec<Value> = order
            .iter()
            .map(|id| json!({"panel": id, "width": 0.3}))
            .collect();
        entry("layout", 9, Some(json!({"v": 1, "rows": [slots]})))
    };
    let panels = ["session_a", "session_b", "session_c"]
        .map(|id| entry(&format!("panel/{id}"), 1, Some(panel(id, id))));
    let mut first = vec![layout(["session_a", "session_b", "session_c"])];
    first.extend(panels);
    state(vcx, &w, None, snapshot(3, first));
    state(
        vcx,
        &w,
        None,
        changed(4, vec![layout(["session_c", "session_a", "session_b"])]),
    );
    let order: Vec<String> = w.read_with(vcx, |w, cx| {
        w.slots
            .iter()
            .map(|slot| slot.panel.session_id(cx).to_owned())
            .collect()
    });
    assert_eq!(order, ["session_c", "session_a", "session_b"]);
}

#[gpui::test]
fn focus_comes_back_to_the_last_panel_only_inside_the_space_the_user_is_in(
    cx: &mut gpui::TestAppContext,
) {
    let (w, vcx, _commands) = new_workspace(cx, true);
    let entries = || {
        vec![
            entry(
                "layout",
                3,
                Some(
                    json!({"v": 1, "rows": [[{"panel": "session_a", "width": 0.5}, {"panel": "session_b", "width": 0.5}]]}),
                ),
            ),
            entry("panel/session_a", 1, Some(panel("session_a", "A"))),
            entry("panel/session_b", 2, Some(panel("session_b", "B"))),
            entry(
                "focus",
                3,
                Some(json!({"v": 1, "row": 0, "panel": "session_b"})),
            ),
        ]
    };
    link(vcx, &w, Some(WORK), LinkStatus::Connected);
    state(vcx, &w, Some(WORK), snapshot(3, entries()));
    assert_eq!(w.read_with(vcx, |w, _| w.active_row), 0);

    let (w, vcx, _commands) = new_workspace(cx, true);
    w.update(vcx, |w, _| w.select_row(ROWS_PER_SPACE, 0));
    link(vcx, &w, Some(WORK), LinkStatus::Connected);
    state(vcx, &w, Some(WORK), snapshot(3, entries()));
    w.read_with(vcx, |w, cx| {
        assert_eq!(w.active_row, ROWS_PER_SPACE);
        assert!(
            w.slots[w.active]
                .panel
                .session_id(cx)
                .ends_with("session_b")
        );
    });
}

#[gpui::test]
fn what_was_typed_while_the_machine_was_lost_is_written_after_it_comes_back(
    cx: &mut gpui::TestAppContext,
) {
    let (w, vcx, commands) = new_workspace(cx, false);
    w.update(vcx, |w, cx| {
        w.push_test_panel("session_a", cx);
        w.push_test_panel("session_b", cx);
    });
    link(vcx, &w, None, LinkStatus::Connected);
    state(vcx, &w, None, snapshot(0, vec![]));
    applied(vcx, &w, None, &writes(&commands)[0], 1);

    link(vcx, &w, None, LinkStatus::Lost);
    set_draft(vcx, &w, 0, "typed offline");
    tick(vcx, &w);
    assert!(
        writes(&commands).is_empty(),
        "nothing is sent while the machine is lost"
    );

    link(vcx, &w, None, LinkStatus::Connected);
    state(
        vcx,
        &w,
        None,
        snapshot(
            2,
            vec![
                entry("panel/session_a", 1, Some(panel("session_a", "session_a"))),
                entry("panel/session_b", 1, Some(panel("session_b", "session_b"))),
                entry(
                    "layout",
                    1,
                    Some(
                        json!({"v": 1, "rows": [[{"panel": "session_a", "width": 0.5}, {"panel": "session_b", "width": 0.5}]]}),
                    ),
                ),
                entry(
                    "focus",
                    1,
                    Some(json!({"v": 1, "row": 0, "panel": "session_b"})),
                ),
                entry("draft/session_b", 2, Some(draft("typed elsewhere"))),
            ],
        ),
    );
    assert_eq!(draft_text(vcx, &w, 1), "typed elsewhere");
    assert_eq!(draft_text(vcx, &w, 0), "typed offline");
    let sent = writes(&commands);
    assert_eq!(sent.len(), 1);
    assert_eq!(
        put_value(&sent[0].2, "draft/session_a").unwrap()["text"],
        "typed offline"
    );
    assert!(put_value(&sent[0].2, "draft/session_b").is_none());
}

#[gpui::test]
fn a_machine_that_needs_an_update_says_so_and_nothing_is_written_there(
    cx: &mut gpui::TestAppContext,
) {
    let (w, vcx, commands) = new_workspace(cx, true);
    w.update(vcx, |w, cx| w.push_test_panel("session_a", cx));
    link(vcx, &w, Some(WORK), LinkStatus::NeedsUpdate);
    tick(vcx, &w);
    assert!(vcx.debug_bounds("space-status-1").is_some());
    assert_eq!(
        w.read_with(vcx, |w, _| w.remotes.machine_status.get(WORK).copied()),
        Some(machines::MachineStatus::NeedsUpdate)
    );
    assert!(writes(&commands).is_empty());
    assert_eq!(w.read_with(vcx, |w, _| w.slots.len()), 1);
}

#[gpui::test]
fn this_machine_with_an_old_jcode_says_so_even_with_nothing_paired(cx: &mut gpui::TestAppContext) {
    let (w, vcx, _commands) = new_workspace(cx, false);
    assert!(vcx.debug_bounds("space-section-0").is_none());
    link(vcx, &w, None, LinkStatus::NeedsUpdate);
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("space-section-0").is_some());
    assert!(vcx.debug_bounds("space-status-0").is_some());
    link(vcx, &w, None, LinkStatus::Connected);
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("space-section-0").is_none());
}

#[gpui::test]
fn machines_attach_only_when_needed(cx: &mut gpui::TestAppContext) {
    let (w, vcx, commands) = new_workspace(cx, true);
    let attached = |commands: &Receiver<Command>| -> Vec<Option<String>> {
        commands
            .try_iter()
            .filter_map(|command| match command {
                Command::AttachMachine { host } => Some(host),
                _ => None,
            })
            .collect()
    };
    tick(vcx, &w);
    assert_eq!(
        attached(&commands),
        [None],
        "this machine always; the paired one waits"
    );
    tick(vcx, &w);
    assert!(
        attached(&commands).is_empty(),
        "each machine is asked for once"
    );
    w.update(vcx, |w, _| w.select_row(ROWS_PER_SPACE, 0));
    tick(vcx, &w);
    assert_eq!(
        attached(&commands),
        [Some(WORK.to_owned())],
        "in its space, it attaches"
    );
}

fn scratch(name: &str) -> std::path::PathBuf {
    let dir =
        std::env::temp_dir().join(format!("jcode-machine-sync-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.join("machine-sync.json")
}

fn keep(vcx: &mut gpui::VisualTestContext, w: &Entity<Workspace>, path: &std::path::Path) {
    w.update(vcx, |w, _| w.machine_sync.keep_at(path.to_owned()));
}

fn entries_of(changes: &[DesktopStateChange], rev: u64) -> Vec<DesktopStateEntry> {
    changes
        .iter()
        .map(|c| entry(&c.key, rev, c.value.clone()))
        .collect()
}

/// A Desktop that synced a draft with a machine and quit: the machine holds
/// `seed` and the file beside the snapshot remembers it. Returns the entries
/// the machine holds.
fn synced_once(
    cx: &mut gpui::TestAppContext,
    path: &std::path::Path,
    seed: &str,
) -> Vec<DesktopStateEntry> {
    let (w, vcx, commands) = new_workspace(cx, false);
    keep(vcx, &w, path);
    w.update(vcx, |w, cx| w.push_test_panel("session_fox_1_aa", cx));
    set_draft(vcx, &w, 0, seed);
    link(vcx, &w, None, LinkStatus::Connected);
    state(vcx, &w, None, snapshot(0, vec![]));
    let seed = writes(&commands);
    applied(vcx, &w, None, &seed[0], 1);
    tick(vcx, &w);
    entries_of(&seed[0].2, 1)
}

fn relaunched<'a>(
    cx: &'a mut gpui::TestAppContext,
    path: &std::path::Path,
    cached_draft: &str,
) -> (
    Entity<Workspace>,
    &'a mut gpui::VisualTestContext,
    Receiver<Command>,
) {
    let (w, vcx, commands) = new_workspace(cx, false);
    keep(vcx, &w, path);
    w.update(vcx, |w, cx| w.push_test_panel("session_fox_1_aa", cx));
    set_draft(vcx, &w, 0, cached_draft);
    (w, vcx, commands)
}

#[gpui::test]
fn a_draft_edited_by_a_build_without_sync_is_written_to_the_daemon_not_replaced(
    cx: &mut gpui::TestAppContext,
) {
    let path = scratch("rollback");
    let held = synced_once(cx, &path, "seed text");
    let (w, vcx, commands) = relaunched(cx, &path, "text typed under the older Desktop");
    link(vcx, &w, None, LinkStatus::Connected);
    state(vcx, &w, None, snapshot(1, held));
    assert_eq!(draft_text(vcx, &w, 0), "text typed under the older Desktop");
    let pushed = writes(&commands);
    assert_eq!(
        put_value(&pushed[0].2, "draft/session_fox_1_aa").unwrap()["text"],
        "text typed under the older Desktop"
    );
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

#[gpui::test]
fn a_draft_typed_while_the_machine_was_down_is_written_when_it_returns(
    cx: &mut gpui::TestAppContext,
) {
    let (w, vcx, commands) = new_workspace(cx, true);
    let routed = crate::harness::remote_session_id(WORK, "session_fox_1_aa");
    w.update(vcx, |w, cx| w.push_test_panel(&routed, cx));
    set_draft(vcx, &w, 0, "older, known to the machine");
    w.update(vcx, |w, _| w.slots[0].row = ROWS_PER_SPACE);
    link(vcx, &w, Some(WORK), LinkStatus::Connected);
    state(vcx, &w, Some(WORK), snapshot(0, vec![]));
    let seed = writes(&commands);
    applied(vcx, &w, Some(WORK), &seed[0], 1);
    let held = entries_of(&seed[0].2, 1);

    link(vcx, &w, Some(WORK), LinkStatus::Lost);
    set_draft(vcx, &w, 0, "typed while it was down");
    link(vcx, &w, Some(WORK), LinkStatus::Connected);
    state(vcx, &w, Some(WORK), snapshot(1, held));
    assert_eq!(draft_text(vcx, &w, 0), "typed while it was down");
    let pushed = writes(&commands);
    assert_eq!(
        put_value(&pushed[0].2, "draft/session_fox_1_aa").unwrap()["text"],
        "typed while it was down"
    );
}

#[gpui::test]
fn a_draft_changed_on_both_sides_keeps_this_text_and_the_other_stays_one_up_arrow_away(
    cx: &mut gpui::TestAppContext,
) {
    let path = scratch("both");
    let held = synced_once(cx, &path, "seed text");
    let (w, vcx, commands) = relaunched(cx, &path, "mine, typed offline");
    let theirs: Vec<_> = held
        .into_iter()
        .map(|e| {
            if e.key == "draft/session_fox_1_aa" {
                entry(&e.key, 2, Some(draft("theirs, typed on another Desktop")))
            } else {
                e
            }
        })
        .collect();
    link(vcx, &w, None, LinkStatus::Connected);
    state(vcx, &w, None, snapshot(2, theirs));
    assert_eq!(draft_text(vcx, &w, 0), "mine, typed offline");
    let pushed = writes(&commands);
    assert_eq!(
        put_value(&pushed[0].2, "draft/session_fox_1_aa").unwrap()["text"],
        "mine, typed offline"
    );
    let history = w.read_with(vcx, |w, cx| {
        w.slots[0].panel.read_chat(cx).unwrap().prompt_history(cx)
    });
    assert!(
        history.contains(&"theirs, typed on another Desktop".to_owned()),
        "{history:?}"
    );
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

#[gpui::test]
fn a_daemon_newer_than_an_untouched_desktop_wins_and_the_displaced_text_is_kept(
    cx: &mut gpui::TestAppContext,
) {
    let path = scratch("newer");
    let held = synced_once(cx, &path, "seed text");
    let (w, vcx, commands) = relaunched(cx, &path, "seed text");
    let newer: Vec<_> = held
        .into_iter()
        .map(|e| {
            if e.key == "draft/session_fox_1_aa" {
                entry(&e.key, 2, Some(draft("typed on another Desktop")))
            } else {
                e
            }
        })
        .collect();
    link(vcx, &w, None, LinkStatus::Connected);
    state(vcx, &w, None, snapshot(2, newer));
    assert_eq!(draft_text(vcx, &w, 0), "typed on another Desktop");
    assert!(
        writes(&commands).iter().all(|(_, _, changes)| put_value(
            changes,
            "draft/session_fox_1_aa"
        )
        .is_none()),
        "the untouched draft is not written back"
    );
    let history = w.read_with(vcx, |w, cx| {
        w.slots[0].panel.read_chat(cx).unwrap().prompt_history(cx)
    });
    assert!(history.contains(&"seed text".to_owned()));
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

#[gpui::test]
fn first_launch_with_both_stores_empty_writes_and_opens_nothing_of_a_draft_or_panel(
    cx: &mut gpui::TestAppContext,
) {
    let path = scratch("empty");
    let (w, vcx, commands) = new_workspace(cx, false);
    keep(vcx, &w, &path);
    link(vcx, &w, None, LinkStatus::Connected);
    state(vcx, &w, None, snapshot(0, vec![]));
    tick(vcx, &w);
    assert!(w.read_with(vcx, |w, _| w.slots.is_empty()));
    for (_, _, changes) in writes(&commands) {
        assert!(
            changes
                .iter()
                .all(|c| !c.key.starts_with("panel/") && !c.key.starts_with("draft/"))
        );
    }
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

#[gpui::test]
fn model_and_effort_round_trip_between_desktops_before_the_first_keystroke(
    cx: &mut gpui::TestAppContext,
) {
    let (w, vcx, commands) = new_workspace(cx, false);
    w.update(vcx, |w, cx| {
        w.open_local_draft(None, cx);
        w.slots[0].panel.update_chat(cx, |panel, cx| {
            panel.handle_slash_command_for_test(
                "/model claude-oauth:claude-fable-5-2 --effort low",
                cx,
            );
        });
    });
    link(vcx, &w, None, LinkStatus::Connected);
    state(vcx, &w, None, snapshot(0, vec![]));
    let seed = writes(&commands);
    let entries = entries_of(&seed[0].2, 1);
    let key = entries
        .iter()
        .find(|entry| entry.key.starts_with("draft/"))
        .unwrap()
        .key
        .clone();
    let expected = json!({"v":1,"text":"","cursor":0,"model":"claude-oauth:claude-fable-5-2","reasoning_effort":"low"});
    assert_eq!(put_value(&seed[0].2, &key).unwrap(), expected);

    let (other, vcx, commands) = new_workspace(cx, false);
    link(vcx, &other, None, LinkStatus::Connected);
    state(vcx, &other, None, snapshot(1, entries.clone()));
    tick(vcx, &other);
    other.read_with(vcx, |w, cx| {
        let panel = w.slots[0].panel.read_chat(cx).unwrap();
        let (model, effort) = panel.composer_identity_for_test();
        assert!(panel.session_deferred());
        assert!(model.contains("Fable"));
        assert_eq!(effort.as_deref(), Some("low"));
        assert_eq!(w.machine_entries(None, None, cx)[&key], expected);
    });
    assert!(!commands.try_iter().any(|command| matches!(
        command,
        Command::CreateSession { .. }
            | Command::SetModel { .. }
            | Command::SessionOperation { .. }
            | Command::PutMachineState { .. }
    )));

    vcx.update(|window, cx| window.blur(cx));
    tick(vcx, &other);
    let effort_only = json!({"v":1,"text":"","cursor":0,"reasoning_effort":"medium"});
    state(
        vcx,
        &other,
        None,
        changed(2, vec![entry(&key, 2, Some(effort_only.clone()))]),
    );
    tick(vcx, &other);
    other.read_with(vcx, |w, cx| {
        let panel = w.slots[0].panel.read_chat(cx).unwrap();
        let (model, effort) = panel.composer_identity_for_test();
        assert!(!model.contains("Fable"));
        assert_eq!(effort.as_deref(), Some("medium"));
        assert_eq!(w.machine_entries(None, None, cx)[&key], effort_only);
    });
    assert!(writes(&commands).is_empty());

    let (legacy, vcx, commands) = new_workspace(cx, false);
    link(vcx, &legacy, None, LinkStatus::Connected);
    let unselected = entries.into_iter().filter(|e| e.key != key).collect();
    state(vcx, &legacy, None, snapshot(1, unselected));
    tick(vcx, &legacy);
    legacy.read_with(vcx, |w, cx| {
        assert!(!w.machine_entries(None, None, cx).contains_key(&key));
    });
    assert!(writes(&commands).is_empty());
}

#[gpui::test]
fn an_older_clients_text_edit_preserves_the_choice_and_sync_settles(cx: &mut gpui::TestAppContext) {
    let (w, vcx, commands) = new_workspace(cx, false);
    link(vcx, &w, None, LinkStatus::Connected);
    let choice = json!({"v":1,"text":"before","cursor":6,"model":"openai-oauth:gpt-5.4","reasoning_effort":"high"});
    state(
        vcx,
        &w,
        None,
        snapshot(
            1,
            vec![
                entry(
                    "panel/c-test",
                    1,
                    Some(json!({"v":1,"kind":"compose","title":"New session"})),
                ),
                entry(
                    "layout",
                    1,
                    Some(json!({"v":1,"rows":[[{"panel":"c-test","width":1.0}]]})),
                ),
                entry("focus", 1, Some(json!({"v":1,"row":0,"panel":"c-test"}))),
                entry("draft/c-test", 1, Some(choice)),
            ],
        ),
    );
    assert!(writes(&commands).is_empty());
    state(
        vcx,
        &w,
        None,
        changed(2, vec![entry("draft/c-test", 2, Some(draft("after")))]),
    );
    tick(vcx, &w);
    assert_eq!(draft_text(vcx, &w, 0), "after");
    let updates = writes(&commands);
    assert_eq!(updates.len(), 1);
    let saved = put_value(&updates[0].2, "draft/c-test").unwrap();
    assert_eq!(saved["text"], "after");
    assert_eq!(saved["model"], "openai-oauth:gpt-5.4");
    assert_eq!(saved["reasoning_effort"], "high");
    applied(vcx, &w, None, &updates[0], 3);
    tick(vcx, &w);
    assert!(writes(&commands).is_empty());

    set_draft(vcx, &w, 0, "still typing");
    let revision = |vcx: &mut gpui::VisualTestContext| {
        w.read_with(vcx, |w, cx| {
            w.slots[0]
                .panel
                .read_chat(cx)
                .unwrap()
                .draft_fingerprint(cx)
                .1
        })
    };
    let before = revision(vcx);
    w.update(vcx, |w, _| {
        w.machine_sync.typing.insert("draft/c-test".into());
    });
    let mut new_choice = saved;
    new_choice["model"] = json!("claude-oauth:claude-fable-5-2");
    new_choice["reasoning_effort"] = json!("low");
    state(
        vcx,
        &w,
        None,
        changed(4, vec![entry("draft/c-test", 4, Some(new_choice))]),
    );
    assert!(writes(&commands).is_empty());
    assert_eq!(draft_text(vcx, &w, 0), "still typing");
    w.read_with(vcx, |w, cx| {
        let local = w.machine_entries(None, None, cx);
        assert_eq!(local["draft/c-test"]["reasoning_effort"], "low");
    });
    assert_eq!(revision(vcx), before);
    tick(vcx, &w);
    assert_eq!(revision(vcx), before);
    let combined = writes(&commands);
    assert_eq!(combined.len(), 1);
    let saved = put_value(&combined[0].2, "draft/c-test").unwrap();
    assert_eq!(saved["text"], "still typing");
    assert_eq!(saved["model"], "claude-oauth:claude-fable-5-2");
    assert_eq!(saved["reasoning_effort"], "low");
    applied(vcx, &w, None, &combined[0], 5);
    tick(vcx, &w);
    assert!(writes(&commands).is_empty());

    w.update(vcx, |w, _| {
        w.machine_sync.typing.insert("draft/c-test".into());
    });
    let mut effort_change = saved;
    effort_change["reasoning_effort"] = json!("medium");
    state(
        vcx,
        &w,
        None,
        changed(6, vec![entry("draft/c-test", 6, Some(effort_change))]),
    );
    w.read_with(vcx, |w, cx| {
        let local = w.machine_entries(None, None, cx);
        assert_eq!(local["draft/c-test"]["reasoning_effort"], "medium");
    });
    assert_eq!(draft_text(vcx, &w, 0), "still typing");
    assert_eq!(revision(vcx), before);
    tick(vcx, &w);
    assert!(writes(&commands).is_empty());
}

#[gpui::test]
fn a_new_session_panel_keeps_its_name_and_directory_across_a_restart(
    cx: &mut gpui::TestAppContext,
) {
    let (w, vcx, _commands) = new_workspace(cx, false);
    w.update(vcx, |w, cx| {
        w.open_local_draft(Some("/home/me/project".into()), cx)
    });
    tick(vcx, &w);
    let before = w.read_with(vcx, |w, cx| w.machine_entries(None, None, cx));
    let panel_key = before
        .keys()
        .find(|k| k.starts_with("panel/c-"))
        .cloned()
        .expect("compose panel is shared");
    assert_eq!(before[&panel_key]["working_dir"], "/home/me/project");

    let snap = w.update_in(vcx, |w, window, cx| w.snapshot(window, cx).unwrap());
    let snap: crate::workspace::WorkspaceSnapshot =
        serde_json::from_value(serde_json::to_value(snap).unwrap()).unwrap();
    let (again, vcx, _commands) = new_workspace(cx, false);
    again.update(vcx, |w, cx| w.apply_snapshot(snap, cx));
    tick(vcx, &again);
    let after = again.read_with(vcx, |w, cx| w.machine_entries(None, None, cx));
    assert_eq!(
        after
            .keys()
            .filter(|k| k.starts_with("panel/"))
            .collect::<Vec<_>>(),
        before
            .keys()
            .filter(|k| k.starts_with("panel/"))
            .collect::<Vec<_>>(),
        "the same entry, not a second one"
    );
    assert_eq!(after[&panel_key]["working_dir"], "/home/me/project");
}

#[gpui::test]
fn a_new_session_panel_of_a_paired_machine_keeps_its_directory_across_a_restart_and_writes_none_elsewhere(
    cx: &mut gpui::TestAppContext,
) {
    let (w, vcx, _commands) = new_workspace(cx, true);
    w.update(vcx, |w, cx| {
        w.open_remote_draft_in(WORK.to_owned(), Some("/work/proj".into()), cx)
    });
    w.update(vcx, |w, cx| {
        w.slots[w.active].panel.update_chat(cx, |panel, cx| {
            panel.pick_draft_model("claude-oauth@work-only:claude-fable-5-2", cx)
        });
    });
    tick(vcx, &w);
    let local = w.read_with(vcx, |w, cx| w.machine_entries(None, None, cx));
    assert!(
        local
            .keys()
            .all(|k| !k.starts_with("panel/") && !k.starts_with("draft/")),
        "a path on the paired machine never goes into this machine's daemon"
    );
    let snap = w.update_in(vcx, |w, window, cx| w.snapshot(window, cx).unwrap());
    let snap: crate::workspace::WorkspaceSnapshot =
        serde_json::from_value(serde_json::to_value(snap).unwrap()).unwrap();
    let (again, vcx, _commands) = new_workspace(cx, true);
    again.update(vcx, |w, cx| w.apply_snapshot(snap, cx));
    let dirs = again.read_with(vcx, |w, cx| {
        w.slots
            .iter()
            .filter_map(|slot| slot.panel.read_chat(cx).map(|p| p.working_dir.clone()))
            .collect::<Vec<_>>()
    });
    assert_eq!(dirs, [Some("/work/proj".to_owned())]);
}

#[gpui::test]
fn a_rejected_choice_does_not_loop_or_overwrite_the_composer(cx: &mut gpui::TestAppContext) {
    rejected_choice(cx, true);
}

#[gpui::test]
fn rejected_first_write_does_not_close_the_unsynced_panel(cx: &mut gpui::TestAppContext) {
    rejected_choice(cx, false);
}

fn rejected_choice(cx: &mut gpui::TestAppContext, published: bool) {
    let (w, vcx, commands) = new_workspace(cx, false);
    w.update(vcx, |w, cx| w.open_local_draft(None, cx));
    set_draft(vcx, &w, 0, "remember me");
    if published {
        link(vcx, &w, None, LinkStatus::Connected);
        state(vcx, &w, None, snapshot(0, vec![]));
        applied(vcx, &w, None, &writes(&commands)[0], 1);
    }
    w.update(vcx, |w, cx| {
        w.slots[0].panel.update_chat(cx, |p, cx| {
            p.handle_slash_command_for_test(
                "/model claude-oauth:claude-fable-5-2 --effort low",
                cx,
            );
        });
    });
    if !published {
        link(vcx, &w, None, LinkStatus::Connected);
        state(vcx, &w, None, snapshot(0, vec![]));
    }
    tick(vcx, &w);
    let queued = writes(&commands);
    let modified = queued
        .iter()
        .find(|(_, _, edits)| {
            edits.iter().any(|it| {
                it.key.starts_with("draft/")
                    && it.value.as_ref().is_some_and(|v| v.get("model").is_some())
            })
        })
        .unwrap();
    if !published {
        assert!(modified.2.iter().any(|it| it.key.starts_with("panel/")));
        assert!(modified.2.iter().any(|it| it.key == "layout"));
    }
    vcx.update(|window, cx| window.blur(cx));
    w.update(vcx, |w, cx| {
        w.apply(
            Update::MachineStatePut {
                host: None,
                token: modified.0,
                result: Ok(DesktopStatePut::Rejected {
                    reason: jcode_session_types::desktop_state::DesktopStateRejection::Invalid,
                    message: "entry `draft/compose`: unknown field `model`, expected `text`".into(),
                }),
            },
            cx,
        )
    });
    for _ in 0..4 {
        tick(vcx, &w);
    }
    let retry = writes(&commands);
    if !published {
        assert_eq!(
            retry.len(),
            1,
            "retry the layout with just the supported fields"
        );
        let edits = &retry[0].2;
        assert!(edits.iter().any(|change| change.key == "layout"));
        let draft = edits
            .iter()
            .find(|change| change.key.starts_with("draft/"))
            .unwrap()
            .value
            .as_ref()
            .unwrap();
        assert_eq!(draft["text"], "remember me");
        assert!(draft.get("model").is_none() && draft.get("reasoning_effort").is_none());
        applied(vcx, &w, None, &retry[0], 1);
    } else {
        assert!(retry.is_empty(), "unchanged refused draft was retried");
    }
    w.read_with(vcx, |w, cx| {
        let (model, effort) = w.slots[0]
            .panel
            .read_chat(cx)
            .unwrap()
            .composer_identity_for_test();
        assert!(model.contains("Fable"));
        assert_eq!(effort.as_deref(), Some("low"));
    });
    assert_eq!(draft_text(vcx, &w, 0), "remember me");
    set_draft(vcx, &w, 0, "changed");
    tick(vcx, &w);
    assert!(
        writes(&commands)
            .iter()
            .any(|(_, _, edits)| edits.iter().any(|it| it.key.starts_with("draft/")))
    );
}

#[gpui::test]
fn a_daemon_that_refuses_the_compose_directory_is_written_without_it(
    cx: &mut gpui::TestAppContext,
) {
    let (w, vcx, commands) = new_workspace(cx, false);
    w.update(vcx, |w, cx| {
        w.open_local_draft(Some("/home/me/project".into()), cx)
    });
    tick(vcx, &w);
    link(vcx, &w, None, LinkStatus::Connected);
    state(vcx, &w, None, snapshot(0, vec![]));
    let first = writes(&commands);
    assert!(first[0].2.iter().any(|c| {
        c.value
            .as_ref()
            .is_some_and(|v| v.get("working_dir").is_some())
    }));
    w.update(vcx, |w, cx| {
        w.apply(
            Update::MachineStatePut {
                host: None,
                token: first[0].0,
                result: Ok(DesktopStatePut::Rejected {
                    reason: jcode_session_types::desktop_state::DesktopStateRejection::Invalid,
                    message: "unknown field `working_dir`".into(),
                }),
            },
            cx,
        );
    });
    tick(vcx, &w);
    let again = writes(&commands);
    assert!(!again.is_empty(), "the panel is written again");
    assert!(
        again.iter().flat_map(|(_, _, c)| c).all(|c| c
            .value
            .as_ref()
            .is_none_or(|v| v.get("working_dir").is_none())),
        "without the field the daemon refused"
    );
}

/// Every deletion among the writes queued so far.
fn deleted(commands: &Receiver<Command>) -> Vec<String> {
    writes(commands)
        .into_iter()
        .flat_map(|(_, _, changes)| changes)
        .filter(|c| c.value.is_none())
        .map(|c| c.key)
        .collect()
}

fn open_panels(vcx: &mut gpui::VisualTestContext, w: &Entity<Workspace>) -> usize {
    w.read_with(vcx, |w, _| w.slots.len())
}

#[gpui::test]
fn a_lost_snapshot_with_a_surviving_record_adopts_the_daemons_state_and_deletes_nothing(
    cx: &mut gpui::TestAppContext,
) {
    let path = scratch("lost-snapshot");
    let held = synced_once(cx, &path, "draft kept by the daemon");
    // A fresh window: nothing restored from a missing, corrupt or refused snapshot.
    let (w, vcx, commands) = new_workspace(cx, false);
    keep(vcx, &w, &path);
    link(vcx, &w, None, LinkStatus::Connected);
    state(vcx, &w, None, snapshot(1, held));
    tick(vcx, &w);
    tick(vcx, &w);
    assert_eq!(
        deleted(&commands),
        Vec::<String>::new(),
        "the daemon's state is not deleted"
    );
    assert_eq!(open_panels(vcx, &w), 1, "its panel is shown again");
    assert_eq!(draft_text(vcx, &w, 0), "draft kept by the daemon");
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

#[gpui::test]
fn a_snapshot_with_fewer_panels_than_the_record_gets_the_missing_ones_back(
    cx: &mut gpui::TestAppContext,
) {
    let path = scratch("truncated");
    let (w, vcx, commands) = new_workspace(cx, false);
    keep(vcx, &w, &path);
    w.update(vcx, |w, cx| {
        w.push_test_panel("session_fox_1_aa", cx);
        w.push_test_panel("session_owl_2_bb", cx);
    });
    link(vcx, &w, None, LinkStatus::Connected);
    state(vcx, &w, None, snapshot(0, vec![]));
    let seed = writes(&commands);
    applied(vcx, &w, None, &seed[0], 1);
    tick(vcx, &w);
    let held = entries_of(&seed[0].2, 1);

    let (again, vcx, commands) = new_workspace(cx, false);
    keep(vcx, &again, &path);
    again.update(vcx, |w, cx| w.push_test_panel("session_fox_1_aa", cx));
    link(vcx, &again, None, LinkStatus::Connected);
    state(vcx, &again, None, snapshot(1, held));
    tick(vcx, &again);
    assert_eq!(deleted(&commands), Vec::<String>::new());
    assert_eq!(open_panels(vcx, &again), 2);
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

#[gpui::test]
fn a_panel_the_user_closes_is_deleted_from_the_daemon_and_stays_closed_after_a_restart(
    cx: &mut gpui::TestAppContext,
) {
    let path = scratch("closed");
    let (w, vcx, commands) = new_workspace(cx, false);
    keep(vcx, &w, &path);
    w.update(vcx, |w, cx| {
        w.push_test_panel("session_fox_1_aa", cx);
        w.push_test_panel("session_owl_2_bb", cx);
    });
    link(vcx, &w, None, LinkStatus::Connected);
    state(vcx, &w, None, snapshot(0, vec![]));
    let seed = writes(&commands);
    applied(vcx, &w, None, &seed[0], 1);
    tick(vcx, &w);
    let held = entries_of(&seed[0].2, 1);

    link(vcx, &w, None, LinkStatus::Lost);
    w.update(vcx, |w, _| {
        w.slots.remove(1);
    });
    tick(vcx, &w);
    let (again, vcx, commands) = new_workspace(cx, false);
    keep(vcx, &again, &path);
    again.update(vcx, |w, cx| w.push_test_panel("session_fox_1_aa", cx));
    link(vcx, &again, None, LinkStatus::Connected);
    state(vcx, &again, None, snapshot(1, held));
    tick(vcx, &again);
    assert!(
        deleted(&commands).contains(&"panel/session_owl_2_bb".to_owned()),
        "the removal reaches the daemon"
    );
    assert_eq!(
        open_panels(vcx, &again),
        1,
        "and the panel is not brought back"
    );
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

#[gpui::test]
fn a_corrupt_or_missing_record_with_good_local_state_deletes_nothing_on_either_side(
    cx: &mut gpui::TestAppContext,
) {
    let path = scratch("lost-record");
    let held = synced_once(cx, &path, "kept");
    std::fs::write(&path, b"{ not json").unwrap();
    let (w, vcx, commands) = relaunched(cx, &path, "kept");
    w.update(vcx, |w, cx| w.push_test_panel("session_extra_9_zz", cx));
    link(vcx, &w, None, LinkStatus::Connected);
    state(vcx, &w, None, snapshot(1, held));
    tick(vcx, &w);
    assert_eq!(deleted(&commands), Vec::<String>::new());
    assert_eq!(open_panels(vcx, &w), 2, "nothing local is closed");
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

#[gpui::test]
fn with_the_snapshot_and_the_record_both_lost_the_daemons_state_is_adopted(
    cx: &mut gpui::TestAppContext,
) {
    let path = scratch("both-lost");
    let held = synced_once(cx, &path, "kept by the daemon");
    std::fs::write(&path, b"garbage").unwrap();
    let (w, vcx, commands) = new_workspace(cx, false);
    keep(vcx, &w, &path);
    link(vcx, &w, None, LinkStatus::Connected);
    state(vcx, &w, None, snapshot(1, held));
    tick(vcx, &w);
    assert_eq!(deleted(&commands), Vec::<String>::new());
    assert_eq!(open_panels(vcx, &w), 1);
    assert_eq!(draft_text(vcx, &w, 0), "kept by the daemon");
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

#[gpui::test]
fn a_record_written_before_removals_were_kept_is_still_read(cx: &mut gpui::TestAppContext) {
    let path = scratch("old-record");
    let held = synced_once(cx, &path, "kept");
    // The earlier format: fingerprints only, no removals.
    let now: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let old: serde_json::Map<String, Value> = now["machines"]["local"]["applied"]
        .as_object()
        .unwrap()
        .clone();
    std::fs::write(
        &path,
        serde_json::to_vec(&json!({"v": 1, "machines": {"local": old}})).unwrap(),
    )
    .unwrap();
    let (w, vcx, commands) = new_workspace(cx, false);
    keep(vcx, &w, &path);
    link(vcx, &w, None, LinkStatus::Connected);
    state(vcx, &w, None, snapshot(1, held));
    tick(vcx, &w);
    assert_eq!(deleted(&commands), Vec::<String>::new());
    assert_eq!(open_panels(vcx, &w), 1);
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

#[gpui::test]
fn own_unacknowledged_write_never_comes_back_over_newer_local_edits(cx: &mut gpui::TestAppContext) {
    let (w, vcx, commands) = new_workspace(cx, false);
    w.update(vcx, |w, cx| w.push_test_panel("session_fox_1_aa", cx));
    link(vcx, &w, None, LinkStatus::Connected);
    state(vcx, &w, None, snapshot(0, vec![]));
    let seed = writes(&commands);
    applied(vcx, &w, None, &seed[0], 1);

    set_draft(vcx, &w, 0, "message being sent");
    tick(vcx, &w);
    let typed = writes(&commands);
    assert_eq!(typed.len(), 1);
    set_draft(vcx, &w, 0, "");
    state(vcx, &w, None, changed(2, entries_of(&typed[0].2, 2)));
    tick(vcx, &w);
    assert_eq!(
        draft_text(vcx, &w, 0),
        "",
        "the sent text came back into the composer"
    );
    applied(vcx, &w, None, &typed[0], 2);
    tick(vcx, &w);
    assert_eq!(draft_text(vcx, &w, 0), "");
    let cleared = writes(&commands);
    assert!(
        cleared.iter().any(|write| write
            .2
            .iter()
            .any(|c| c.key == "draft/session_fox_1_aa" && c.value.is_none())),
        "the cleared draft reaches the daemon: {cleared:?}"
    );
}

fn dismiss_gone(vcx: &mut gpui::VisualTestContext, w: &Entity<Workspace>) {
    for _ in 0..2 {
        w.update_in(vcx, |w, window, cx| {
            w.remove_finished_closing_panels(Instant::now() + Duration::from_secs(2), window, cx)
        });
    }
}

fn shows_open(vcx: &mut gpui::VisualTestContext, w: &Entity<Workspace>, session: &str) -> bool {
    w.read_with(vcx, |w, cx| {
        w.gone_sessions.is_empty()
            && w.slots
                .iter()
                .any(|s| !s.closing && s.panel.session_id(cx) == session)
    })
}

#[gpui::test]
fn a_session_another_desktop_closed_can_be_opened_here_again(cx: &mut gpui::TestAppContext) {
    let (w, vcx, commands) = new_workspace(cx, false);
    w.update(vcx, |w, cx| {
        w.push_test_panel("session_fox_1_aa", cx);
        w.push_test_panel("session_owl_2_bb", cx);
    });
    link(vcx, &w, None, LinkStatus::Connected);
    state(vcx, &w, None, snapshot(0, vec![]));
    let seed = writes(&commands);
    applied(vcx, &w, None, &seed[0], 1);

    let closed = seed[0]
        .2
        .iter()
        .filter(|c| c.key.ends_with("session_fox_1_aa"))
        .map(|c| entry(&c.key, 2, None))
        .collect();
    state(vcx, &w, None, changed(2, closed));
    dismiss_gone(vcx, &w);
    tick(vcx, &w);
    let mut rev = 2;
    for write in writes(&commands) {
        rev += 1;
        applied(vcx, &w, None, &write, rev);
    }
    tick(vcx, &w);
    assert!(!shows_open(vcx, &w, "session_fox_1_aa"));

    // The user opens it again here. The earlier close must not be replayed.
    w.update(vcx, |w, cx| w.push_test_panel("session_fox_1_aa", cx));
    tick(vcx, &w);
    dismiss_gone(vcx, &w);
    tick(vcx, &w);
    assert!(
        shows_open(vcx, &w, "session_fox_1_aa"),
        "the reopened panel was closed again"
    );
    let mut written = Vec::new();
    for write in writes(&commands) {
        rev += 1;
        applied(vcx, &w, None, &write, rev);
        written.push(write);
    }
    tick(vcx, &w);
    written.extend(writes(&commands));
    assert!(
        written.iter().any(|write| write
            .2
            .iter()
            .any(|c| c.key == "panel/session_fox_1_aa" && c.value.is_some())),
        "the reopened panel is written back to the machine: {written:?}"
    );
}

#[gpui::test]
fn a_stale_record_of_a_panel_neither_side_holds_does_not_close_it_when_opened(
    cx: &mut gpui::TestAppContext,
) {
    let path = scratch("stale-record");
    // A record left by an older build: it still remembers a fox panel that
    // neither the daemon nor this Desktop holds any more.
    std::fs::write(
        &path,
        serde_json::to_vec(&json!({
            "v": 1,
            "machines": {"local": {"applied": {"panel/session_fox_1_aa": 12345}}}
        }))
        .unwrap(),
    )
    .unwrap();
    let (w, vcx, commands) = new_workspace(cx, false);
    keep(vcx, &w, &path);
    w.update(vcx, |w, cx| w.push_test_panel("session_owl_2_bb", cx));
    link(vcx, &w, None, LinkStatus::Connected);
    state(
        vcx,
        &w,
        None,
        snapshot(
            1,
            vec![entry(
                "panel/session_owl_2_bb",
                1,
                Some(panel("session_owl_2_bb", "session_owl_2_bb")),
            )],
        ),
    );
    tick(vcx, &w);
    let _ = writes(&commands);

    w.update(vcx, |w, cx| w.push_test_panel("session_fox_1_aa", cx));
    tick(vcx, &w);
    dismiss_gone(vcx, &w);
    tick(vcx, &w);
    assert!(
        shows_open(vcx, &w, "session_fox_1_aa"),
        "a stale record closed the panel the user opened"
    );
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

#[gpui::test]
fn a_panel_the_user_closes_stays_closed_while_the_machine_is_connected(
    cx: &mut gpui::TestAppContext,
) {
    let (w, vcx, commands) = new_workspace(cx, false);
    w.update(vcx, |w, cx| {
        w.push_test_panel("session_fox_1_aa", cx);
        w.push_test_panel("session_owl_2_bb", cx);
    });
    link(vcx, &w, None, LinkStatus::Connected);
    state(vcx, &w, None, snapshot(0, vec![]));
    let seed = writes(&commands);
    applied(vcx, &w, None, &seed[0], 1);
    tick(vcx, &w);
    let mut rev = 1;
    for write in writes(&commands) {
        rev += 1;
        applied(vcx, &w, None, &write, rev);
    }

    w.update_in(vcx, |w, window, cx| {
        w.set_active(1, cx);
        w.close_panel(&ClosePanel, window, cx);
    });
    for _ in 0..6 {
        tick(vcx, &w);
        for write in writes(&commands) {
            assert!(
                !write
                    .2
                    .iter()
                    .any(|c| c.key == "panel/session_owl_2_bb" && c.value.is_some()),
                "the closed panel was written back: {write:?}"
            );
            rev += 1;
            applied(vcx, &w, None, &write, rev);
        }
        dismiss_gone(vcx, &w);
        vcx.run_until_parked();
    }
    assert!(
        !shows_open(vcx, &w, "session_owl_2_bb"),
        "the closed panel came back"
    );
}

#[gpui::test]
fn a_panel_another_desktop_closed_is_not_written_back_before_this_window_paints(
    cx: &mut gpui::TestAppContext,
) {
    let (w, vcx, commands) = new_workspace(cx, false);
    w.update(vcx, |w, cx| {
        w.push_test_panel("session_fox_1_aa", cx);
        w.push_test_panel("session_owl_2_bb", cx);
    });
    link(vcx, &w, None, LinkStatus::Connected);
    state(vcx, &w, None, snapshot(0, vec![]));
    let seed = writes(&commands);
    applied(vcx, &w, None, &seed[0], 1);
    tick(vcx, &w);
    assert!(writes(&commands).is_empty(), "nothing left to write");

    // Another Desktop closes the fox panel. This window is occluded or asleep,
    // so it does not paint, while the sync timer keeps running.
    let closed = seed[0]
        .2
        .iter()
        .filter(|c| c.key.ends_with("session_fox_1_aa"))
        .map(|c| entry(&c.key, 2, None))
        .collect();
    w.update_in(vcx, |w, window, cx| {
        w.apply(
            Update::MachineState {
                host: None,
                event: changed(2, closed),
            },
            cx,
        );
        w.machine_sync_tick(window, cx);
        w.machine_sync_tick(window, cx);
    });
    let mut rev = 2;
    for _ in 0..4 {
        for write in writes(&commands) {
            assert!(
                !write
                    .2
                    .iter()
                    .any(|c| c.key == "panel/session_fox_1_aa" && c.value.is_some()),
                "the panel the other Desktop closed was written back: {write:?}"
            );
            rev += 1;
            applied(vcx, &w, None, &write, rev);
        }
        tick(vcx, &w);
    }
    assert!(!shows_open(vcx, &w, "session_fox_1_aa"));
}
