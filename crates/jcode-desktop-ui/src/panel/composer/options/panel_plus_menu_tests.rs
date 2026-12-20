//! The `+` menu: modes with their own icons, groups split by separators, a
//! popup that never changes size, and the MCP submenu.
use super::*;
use crate::input::mcp_servers::Server;

fn open_menu<'a>(
    cx: &'a mut gpui::TestAppContext,
    skills: &[(&str, &str)],
    mcp: Option<Vec<Server>>,
) -> (Entity<Panel>, &'a mut gpui::VisualTestContext) {
    cx.update(crate::input::bind_keys);
    let (panel, vcx) = cx.add_window_view(|_, cx| Panel::new_preview(PreviewState::Empty, cx));
    vcx.run_until_parked();
    panel.update(vcx, |panel, cx| {
        panel.skills = skills
            .iter()
            .map(|(name, help)| ((*name).into(), (*help).into()))
            .collect();
        panel.mcp_servers = mcp;
        panel.sync_mode_menu(cx);
        cx.notify();
    });
    vcx.run_until_parked();
    panel.update(vcx, |panel, cx| {
        panel.open_picker_search(PickerKind::Context, cx)
    });
    (panel, vcx)
}

fn values(panel: &Entity<Panel>, vcx: &mut gpui::VisualTestContext) -> Vec<String> {
    panel.read_with(vcx, |panel, cx| {
        let (_, search) = panel.picker_search.as_ref().expect("menu open");
        search.read(cx).command_suggestion_values()
    })
}

const FOUR: [(&str, &str); 4] = [
    ("plan", "Generate an implementation plan"),
    ("debug", "Pinpoint the root cause of an issue"),
    ("multitask", "Orchestrate multiple subagents in parallel"),
    ("ask", "Answer questions without making edits"),
];

#[gpui::test]
fn three_modes_toggle_in_one_visit_without_losing_search_or_selection(
    cx: &mut gpui::TestAppContext,
) {
    use jcode_sdk::api::RuntimeCommand;

    cx.update(crate::input::bind_keys);
    let (bridge, commands) = crate::harness::spawn_recording();
    let (panel, vcx) = cx
        .add_window_view(|_, cx| Panel::new("multi-toggle-picker".into(), None, None, bridge, cx));
    let names = ["review-alpha", "review-beta", "review-gamma"];
    let description = "Review the changes for missing requirements, ask for a repro before diagnosing confusing behavior, and verify the result with a test that would have failed before the fix.";
    panel.update(vcx, |panel, cx| {
        panel.apply_event(
            &ApiEvent::RuntimeCommandResult {
                session_id: panel.session_id.clone(),
                command: RuntimeCommand::Skills,
                data: serde_json::json!({"pinned_skills": [], "skills": names.map(|name| {
                    serde_json::json!({"name": name, "mode": true, "description": description,
                        "source": "project", "path": format!("/workspace/.jcode/skills/{name}/SKILL.md")})
                })}),
                message: String::new(),
            },
            cx,
        );
    });
    vcx.run_until_parked();
    let plus = vcx.debug_bounds("composer-context-plus").unwrap();
    vcx.simulate_click(plus.center(), Default::default());
    vcx.simulate_input("review-");
    vcx.run_until_parked();
    while commands.try_recv().is_ok() {}
    let rows = names.map(|name| format!("/mode {name}"));
    let list = vcx.debug_bounds("slash-command-scroll").unwrap();
    let beta = vcx.debug_bounds("slash-command-row-1").unwrap();
    vcx.simulate_mouse_move(beta.center(), None, Default::default());
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("context-picker-detail-name:review-beta")
            .is_some()
    );
    assert!(vcx.debug_bounds("context-picker-detail-inactive").is_some());
    assert!(vcx.debug_bounds("context-picker-detail-path").is_some());
    assert!(
        vcx.debug_bounds("context-picker-detail-description")
            .unwrap()
            .size
            .height
            > px(18.)
    );
    let detail = vcx.debug_bounds("context-picker-detail").unwrap();
    assert!(
        detail.right() < list.left()
            || detail.left() > list.right()
            || detail.top() > list.bottom()
    );
    assert!(vcx.debug_bounds("context-primary").is_some());
    assert!(vcx.debug_bounds("context-alternate").is_some());
    assert!(vcx.debug_bounds("picker-origin-1").is_some());
    assert!(vcx.debug_bounds("picker-help-1").is_none());

    let mut active = Vec::new();
    for (index, selector, detail_title, checkmark) in [
        (
            1,
            Some("slash-command-row-1"),
            "context-picker-detail-name:review-beta",
            "mode-picker-active-1",
        ),
        (
            2,
            None,
            "context-picker-detail-name:review-gamma",
            "mode-picker-active-2",
        ),
        (
            0,
            Some("slash-command-row-0"),
            "context-picker-detail-name:review-alpha",
            "mode-picker-active-0",
        ),
    ] {
        if let Some(selector) = selector {
            let row = vcx.debug_bounds(selector).unwrap();
            vcx.simulate_click(row.center(), Default::default());
        } else {
            vcx.simulate_keystrokes("down enter");
        }
        vcx.run_until_parked();
        assert!(matches!(
            commands.try_recv(),
            Ok(Command::RuntimeCommand { command: RuntimeCommand::Mode, args, .. })
                if args == ["toggle", names[index]]
        ));
        assert!(vcx.debug_bounds("picker-search-field").is_some());
        active.push(names[index]);
        panel.update(vcx, |panel, cx| {
            panel.apply_event(
                &ApiEvent::RuntimeCommandResult {
                    session_id: panel.session_id.clone(),
                    command: RuntimeCommand::Mode,
                    data: serde_json::json!({"pinned_skills": active}),
                    message: String::new(),
                },
                cx,
            );
        });
        vcx.run_until_parked();
        assert_eq!(values(&panel, vcx), rows);
        panel.read_with(vcx, |panel, cx| {
            let (_, search) = panel.picker_search.as_ref().unwrap();
            let search = search.read(cx);
            assert_eq!(search.snapshot().content, "review-");
            assert_eq!(
                search.selected_command_value().as_deref(),
                Some(rows[index].as_str())
            );
        });
        assert!(vcx.debug_bounds(checkmark).is_some());
        assert!(vcx.debug_bounds(detail_title).is_some());
        assert!(vcx.debug_bounds("context-picker-detail-active").is_some());
        assert_eq!(vcx.debug_bounds("slash-command-scroll"), Some(list));
    }

    vcx.simulate_click(detail.center(), Default::default());
    assert!(vcx.debug_bounds("picker-search-field").is_some());
    vcx.simulate_keystrokes("escape");
    assert!(panel.read_with(vcx, |panel, _| panel.picker_search.is_none()));
    vcx.simulate_click(plus.center(), Default::default());
    assert!(!values(&panel, vcx).iter().any(|row| row == "/mode off"));
    vcx.simulate_click(gpui::point(px(1.), px(1.)), Default::default());
    vcx.run_until_parked();
    assert!(panel.read_with(vcx, |panel, _| panel.picker_search.is_none()));
}

#[gpui::test]
fn every_mode_row_has_its_own_icon_and_the_groups_have_no_titles(cx: &mut gpui::TestAppContext) {
    let (panel, vcx) = open_menu(cx, &FOUR, Some(vec![Server::fixture("alpha", true, &[])]));
    vcx.run_until_parked();
    let rows = values(&panel, vcx);
    for (mode, icon) in [
        ("plan", "plan"),
        ("debug", "bug"),
        ("multitask", "multitask"),
        ("ask", "help"),
    ] {
        let index = rows
            .iter()
            .position(|row| *row == format!("/mode {mode}"))
            .expect("listed");
        let selector = format!("mode-picker-icon-{icon}-{index}");
        assert!(
            vcx.debug_bounds(Box::leak(selector.clone().into_boxed_str()))
                .is_some(),
            "{selector} drawn"
        );
    }
    assert!(
        (0..rows.len()).all(|index| vcx
            .debug_bounds(Box::leak(
                format!("model-picker-group-{index}").into_boxed_str()
            ))
            .is_none()),
        "no section title rows, only separators"
    );
    let tools = rows
        .iter()
        .position(|row| row == "Attach…")
        .expect("tools listed");
    let skills = rows
        .iter()
        .position(|row| row == "/mode plan")
        .expect("skills listed");
    assert_eq!(
        tools, 0,
        "no modes are active, so the tools lead and need no separator"
    );
    assert!(vcx.debug_bounds("picker-separator-0").is_none());
    assert!(
        vcx.debug_bounds(Box::leak(
            format!("picker-separator-{skills}").into_boxed_str()
        ))
        .is_some(),
        "a separator before the skills"
    );
}

#[gpui::test]
fn the_menu_is_exactly_as_tall_as_its_rows_from_the_first_frame(cx: &mut gpui::TestAppContext) {
    // A list that fits has no slack below its last row: no row height is an
    // estimate. A list that scrolls fills its cap. Both hold on every frame.
    for rows in [1, 3, 6, 40] {
        let skills: Vec<_> = (0..rows)
            .map(|index| {
                (
                    format!("skill-{index}"),
                    "A one line description".to_owned(),
                )
            })
            .collect();
        let borrowed: Vec<_> = skills
            .iter()
            .map(|(n, h)| (n.as_str(), h.as_str()))
            .collect();
        let (panel, vcx) = open_menu(
            cx,
            &borrowed,
            Some(vec![Server::fixture("alpha", true, &[])]),
        );
        let count = values(&panel, vcx).len();
        let mut frames = Vec::new();
        for _ in 0..3 {
            let menu = vcx
                .debug_bounds("slash-command-overlay")
                .expect("menu drawn");
            let list = vcx
                .debug_bounds("slash-command-scroll")
                .expect("list drawn");
            let last = vcx.debug_bounds(Box::leak(
                format!("slash-command-row-{}", count - 1).into_boxed_str(),
            ));
            if let Some(last) = last.filter(|last| last.bottom() <= list.bottom()) {
                assert!(
                    list.bottom() - last.bottom() < px(2.),
                    "{rows} skills: {} of slack under the last row, so a height was estimated",
                    list.bottom() - last.bottom()
                );
            }
            frames.push((menu, list));
            vcx.update(|window, cx| window.draw(cx).clear(cx));
        }
        assert!(
            frames.windows(2).all(|pair| pair[0] == pair[1]),
            "{rows} skills: {frames:?}"
        );
    }
}

#[gpui::test]
fn the_mcp_row_opens_the_configured_servers_and_escape_comes_back(cx: &mut gpui::TestAppContext) {
    let servers = vec![
        Server::fixture("alpha", true, &["search", "fetch"]),
        Server::fixture("beta", false, &[]),
    ];
    let (panel, vcx) = open_menu(cx, &FOUR, Some(servers));
    vcx.run_until_parked();
    let all = values(&panel, vcx);
    let mcp = all
        .iter()
        .position(|row| row == "MCP")
        .expect("MCP row after Attach");
    assert_eq!(all[mcp - 1], "Attach…");
    let row = vcx
        .debug_bounds(Box::leak(
            format!("slash-command-row-{mcp}").into_boxed_str(),
        ))
        .unwrap();
    let chevron = vcx
        .debug_bounds("picker-submenu-chevron")
        .expect("a chevron on the MCP row");
    assert!(row.contains(&chevron.center()) && chevron.left() > row.center().x);

    vcx.simulate_click(row.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    assert_eq!(values(&panel, vcx), ["Back", "alpha", "beta"]);
    assert!(
        vcx.debug_bounds("picker-help-1").is_some(),
        "tools shown beside the server"
    );

    let alpha = vcx.debug_bounds("slash-command-row-1").unwrap();
    vcx.simulate_click(alpha.center(), Default::default());
    vcx.run_until_parked();
    assert_eq!(
        values(&panel, vcx),
        [
            "Back",
            "Refresh tools and skills",
            "Disable for new sessions",
            "search",
            "fetch"
        ]
    );
    let tool = vcx
        .debug_bounds("slash-command-row-3")
        .expect("cached tool");
    vcx.simulate_mouse_move(tool.center(), None, Default::default());
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("context-picker-detail-name:search")
            .is_some()
    );
    assert!(vcx.debug_bounds("picker-help-3").is_none());
    panel.update(vcx, |panel, cx| {
        let (_, search) = panel.picker_search.as_ref().unwrap();
        search.update(cx, |search, cx| {
            search.set_content("skill://team/docs/SKILL.md".into(), cx)
        });
    });
    vcx.run_until_parked();
    assert_eq!(values(&panel, vcx), ["Back", "Find skill by URI"]);
    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    assert_eq!(values(&panel, vcx), ["Back", "alpha", "beta"]);
    let beta = vcx.debug_bounds("slash-command-row-2").unwrap();
    vcx.simulate_click(beta.center(), Default::default());
    vcx.run_until_parked();
    assert_eq!(values(&panel, vcx), ["Back", "Enable for new sessions"]);
    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    assert_eq!(
        values(&panel, vcx),
        all,
        "Esc leaves the submenu, not the menu"
    );
    vcx.simulate_keystrokes("escape");
    assert!(panel.read_with(vcx, |panel, _| panel.picker_search.is_none()));
}

#[gpui::test]
fn the_mcp_row_exists_only_once_a_server_is_known(cx: &mut gpui::TestAppContext) {
    let (panel, vcx) = open_menu(cx, &FOUR, Some(Vec::new()));
    assert!(!values(&panel, vcx).contains(&"MCP".to_owned()));
    let (panel, vcx) = open_menu(cx, &FOUR, None);
    assert!(
        !values(&panel, vcx).contains(&"MCP".to_owned()),
        "nothing to list before the files are read"
    );
}

#[gpui::test]
fn mcp_back_click_returns_one_level_at_a_time(cx: &mut gpui::TestAppContext) {
    let servers = vec![
        Server::fixture("alpha", true, &["search", "fetch"]),
        Server::fixture("beta", false, &[]),
    ];
    let (panel, vcx) = open_menu(cx, &FOUR, Some(servers));
    vcx.run_until_parked();
    let all = values(&panel, vcx);
    let click_row = |vcx: &mut gpui::VisualTestContext, value: &str| {
        let index = values(&panel, vcx).iter().position(|s| s == value).unwrap();
        let selector = Box::leak(format!("slash-command-row-{index}").into_boxed_str());
        let point = vcx.debug_bounds(selector).unwrap().center();
        vcx.simulate_mouse_move(point, None, Default::default());
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("context-primary").is_none(), "{value}");
        if value == "Back" {
            assert!(vcx.debug_bounds("context-picker-detail").is_none());
        }
        vcx.simulate_click(point, Default::default());
        vcx.run_until_parked();
    };
    click_row(vcx, "MCP");
    click_row(vcx, "alpha");
    assert!(values(&panel, vcx).iter().any(|s| s == "search"));
    click_row(vcx, "Back");
    assert_eq!(values(&panel, vcx), ["Back", "alpha", "beta"]);
    click_row(vcx, "Back");
    assert_eq!(values(&panel, vcx), all);
}
