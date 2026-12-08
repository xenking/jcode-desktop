//! The sidebar's workspace sections and their screenshot fixture. Leaf view
//! code: the workspace's data model lives in `workspace_spaces`.
use super::*;
use jcode_desktop_harness::paired;

impl Workspace {
    /// Which machine a session belongs to: 0 is this one (and every SSH or
    /// Cloud destination), `n` the paired machine whose workspaces are space `n`.
    pub(super) fn session_machine(&self, session: &jcode_sdk::SessionInfo) -> usize {
        crate::harness::remote_host(&session.session_id)
            .and_then(|host| self.space_hosts.iter().position(|known| *known == host))
            .map_or(0, |space| space + 1)
    }

    /// Machines get a name in the session list only once one is paired.
    pub(super) fn machines_shown(&self) -> bool {
        !self.space_hosts.is_empty()
            || self.remotes.local_link == Some(machines::MachineStatus::NeedsUpdate)
    }

    /// A machine's heading in the session list: its name and link status, and
    /// its four workspaces. A machine that is not connected shows dimmed. The
    /// sessions under it are the list's own rows, never repeated here.
    /// Whether a machine's link is down or unusable, so its content shows dimmed.
    pub(super) fn machine_offline(&self, space: usize) -> bool {
        let Some(host) = self.row_host(space * ROWS_PER_SPACE) else {
            return false;
        };
        matches!(
            self.remotes.machine_status.get(host),
            Some(machines::MachineStatus::Lost | machines::MachineStatus::NeedsUpdate)
        )
    }

    /// `dim` is false where the caller dims the header together with the rows
    /// that belong to it, so it is not dimmed twice.
    pub(super) fn render_machine_header(
        &self,
        space: usize,
        dim: bool,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let theme = Theme::global();
        let first = space * ROWS_PER_SPACE;
        let host = self.row_host(first);
        let name = host.map_or_else(|| "Local".to_owned(), machines::machine_label);
        // This machine says nothing about its link unless Jcode must be updated.
        let link = match host {
            Some(host) => self.remotes.machine_status.get(host).copied(),
            None => self
                .remotes
                .local_link
                .filter(|link| *link == machines::MachineStatus::NeedsUpdate),
        };
        // A machine that answers but cannot list its sessions shows only what is
        // open here, so say so instead of looking complete.
        let listing_failed =
            host.is_some_and(|host| self.remotes.listing_failed.contains_key(host));
        let status = link.and_then(|link| link.header_label(listing_failed));
        let connected_dot = (link == Some(machines::MachineStatus::Connected) && status.is_none())
            .then(|| {
                div()
                    .id(("space-connected", space))
                    .debug_selector(move || format!("space-connected-{space}"))
                    .role(gpui::Role::Status)
                    .aria_label(format!("{name}: Connected"))
                    .tooltip(crate::components::Tooltip::text("Connected").builder())
                    .flex_none()
                    .size(px(6.0))
                    .rounded_full()
                    .bg(theme.OK)
            });
        let offline = dim && self.machine_offline(space);
        let pills = (0..ROWS_PER_SPACE).map(|offset| {
            let row = first + offset;
            let active = row == self.active_row;
            let occupied = self
                .row_indices(row)
                .any(|index| !self.slots[index].closing);
            crate::keyboard::button(div().id(("space-workspace", row)))
                .role(gpui::Role::Button)
                .aria_label(format!("Workspace {} on {name}", offset + 1))
                .debug_selector(move || format!("space-workspace-{row}"))
                .flex_none()
                .w(px(22.0))
                .h(px(sidebar_atoms::density::CONNECTION_HEIGHT))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .cursor_pointer()
                .text_size(px(11.0))
                .text_color(if occupied || active {
                    theme.TEXT
                } else {
                    theme.TEXT_DIM
                })
                .when(active, |el| el.bg(theme.HEADER_BG))
                .hover(|el| el.bg(theme.HEADER_BG))
                .relative()
                .child((offset + 1).to_string())
                .children(crate::fixture_control_targets::marker(
                    move || format!("space-workspace-{row}"),
                    || None,
                ))
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.select_row(row, 0);
                    this.focus_active(window, cx);
                    cx.notify();
                }))
        });
        div()
            .id(("space-section", space))
            .debug_selector(move || format!("space-section-{space}"))
            .w_full()
            .min_w_0()
            .flex_none()
            .px_3()
            .pt(px(sidebar_atoms::density::GROUP_GAP))
            .flex()
            .items_center()
            .gap_1()
            .when(offline, |el| el.opacity(0.55))
            .child(
                div()
                    .debug_selector(move || format!("space-name-{space}"))
                    .min_w_0()
                    .max_w(px(90.0))
                    .truncate()
                    .text_size(px(11.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(theme.TEXT)
                    .child(name.clone()),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap_0p5()
                    .children(pills),
            )
            .children(connected_dot)
            .children(status.map(|status| {
                div()
                    .debug_selector(move || format!("space-status-{space}"))
                    .min_w_0()
                    .truncate()
                    .text_size(px(10.0))
                    .text_color(theme.TEXT_DIM)
                    .child(status)
            }))
            .into_any_element()
    }

    pub(super) fn show_sidebar_catalog_fixture(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.show_spaces_fixture("one", window, cx);
        let before = swarm_now_ms() as i64;
        let model_routes = [
            ("claude", "fox", "claude-opus-4-8", "🦊"),
            ("claude", "otter", "claude-opus-4-8", "🦦"),
            ("openai", "solo", "gpt-5.6", "🦉"),
        ]
        .map(|(provider, label, model, icon)| jcode_sdk::ModelRouteInfo {
            account: Some(format!("{provider}:{label}")),
            icon: Some(icon.into()),
            speed_options: Vec::new(),
            reasoning_efforts: None,
            model: model.into(),
            provider: provider.into(),
            api_method: format!("{provider}-oauth@{label}"),
            available: true,
            detail: String::new(),
            usage: None,
        });
        let work = self
            .space_first_row(&format!("paired:{}", "aa".repeat(16)))
            .unwrap();
        for (row, titles) in [
            (2, ["Audit pipeline", "Runtime notes", "Release artifacts"]),
            (3, ["Check logs", "Rerun staging", "Update playbook"]),
        ] {
            for title in titles {
                let id = format!(
                    "paired://{}/session_{}",
                    "aa".repeat(16),
                    title.replace(' ', "_").to_lowercase()
                );
                self.open_session_with_identity(id, Some(title.into()), None, work + row, cx);
            }
        }
        let mut accounts = crate::accounts::parse(r#"{"providers":[{"id":"claude","status":"available"},{"id":"openai","status":"available"}]}"#).unwrap();
        for (account, usage_percent) in accounts.iter_mut().zip([41.0, 23.0]) {
            account.limits.push(crate::accounts::UsageLimit {
                name: "5-hour window".into(),
                usage_percent,
                reset_in: Some("42m".into()),
            });
        }
        self.active_row = 0;
        self.active = 0;
        cx.set_global(crate::account_status::StatusAccounts(accounts));
        let mut template = self.sessions[0].clone();
        template.user_connected = false;
        template.parent_session_id = None;
        let lead_checkout = std::env::var("JCODE_DESKTOP_CONTROL_CATALOG_LEAD").ok();
        let worker_checkout = std::env::var("JCODE_DESKTOP_CONTROL_CATALOG_WORKER").ok();
        for (index, slot) in self.slots.iter().enumerate() {
            let panel_id = slot.panel.session_id(cx).to_owned();
            let (title, folder, age, cache) = match panel_id.as_str() {
                "screenshot-fixture" => (
                    "Confirm the release",
                    worker_checkout.as_deref().unwrap_or("/projects/desktop"),
                    14 * 60 + 3,
                    None,
                ),
                "session_refactor_the_parser" => {
                    ("Refactor the parser", "/projects/desktop", 3, Some(60_000))
                }
                "session_review_the_migration" => (
                    "Review the migration",
                    "/projects/infra",
                    6 * 24 * 60 + 3,
                    Some(86_400_000),
                ),
                id if id.ends_with("/session_deploy_checks") => {
                    ("Deploy checks", "/work", 35, Some(45 * 60_000))
                }
                _ => ("", "/work", 32 + index as i64, None),
            };
            let mut info = template.clone();
            info.session_id = panel_id.clone();
            info.working_dir = Some(folder.into());
            info.last_active_at_ms = Some(before - age * 60_000);
            info.transcript_bytes = Some(if cache == Some(60_000) {
                44_400_000
            } else {
                17_600
            });
            let title = if title.is_empty() {
                slot.panel.profile().title(cx).to_string()
            } else {
                title.to_owned()
            };
            info.title = Some(title.clone());
            if panel_id == "screenshot-fixture" {
                info.parent_session_id = Some("fixture-closed-coordinator".into());
                info.swarm_status = Some("blocked".into());
                info.agent_label = Some("Confirm the release".into());
            }
            slot.panel.update_chat(cx, |panel, cx| {
                let (model, provider, label, effort) = if panel_id == "session_refactor_the_parser"
                {
                    ("claude-opus-4-8", "claude", "fox", "high")
                } else {
                    ("gpt-5.6", "openai", "solo", "medium")
                };
                panel.seed_model_route_fixture(model, provider, label, effort, &model_routes, cx);
                panel.set_working_dir(Some(folder.into()), cx);
                panel.set_title(title, cx);
                if let Some(age) = cache {
                    panel.seed_sidebar_cache_fixture(age, cx);
                }
                if panel_id == "screenshot-fixture" {
                    let event = serde_json::from_value(serde_json::json!({
                        "ev":"ask_request", "session_id":panel_id,
                        "request_id":"sidebar-fixture-ask", "tool_call_id":"sidebar-fixture-tool",
                        "questions":[{"header":"Release", "question":"Publish the release notes?",
                            "options":[{"label":"Publish"},{"label":"Keep as draft"}]}]
                    }))
                    .expect("valid sidebar fixture question");
                    panel.apply(&event, cx);
                }
            });
            if let Some(old) = self
                .sessions
                .iter_mut()
                .find(|old| old.session_id == panel_id)
            {
                *old = info;
            } else {
                self.sessions.push(info);
            }
            if cache == Some(60_000) {
                self.sidebar_todo_progress.insert(panel_id, (2, 4));
            }
        }
        let mut coordinator = template.clone();
        coordinator.session_id = "fixture-closed-coordinator".into();
        coordinator.title = Some("Release coordinator".into());
        coordinator.working_dir = Some(lead_checkout.unwrap_or_else(|| "/projects/release".into()));
        coordinator.last_active_at_ms = Some(before - 2 * 86_400_000);
        coordinator.status = "closed".into();
        self.sessions.push(coordinator);
        for index in 0..7 {
            let mut worker = template.clone();
            worker.session_id = format!("fixture-finished-{index}");
            worker.title = Some(format!("Finished check {}", index + 1));
            worker.parent_session_id = Some(if index == 0 {
                "screenshot-fixture".into()
            } else {
                "fixture-closed-coordinator".into()
            });
            worker.status = "closed".into();
            worker.last_active_at_ms = Some(before - (index + 1) * 60_000);
            worker.working_dir = Some("/work/other-checkout".into());
            self.sessions.push(worker);
        }
        let mut orphan = template;
        orphan.session_id = "fixture-deleted-spawner-worker".into();
        orphan.title = Some("Recovered orphan".into());
        orphan.parent_session_id = Some("fixture-deleted-spawner".into());
        orphan.working_dir = Some("/projects/infra".into());
        orphan.status = "closed".into();
        orphan.last_active_at_ms = Some(before - 86_400_000);
        self.sidebar_closed_sessions
            .insert(orphan.session_id.clone());
        self.sessions.push(orphan);
    }

    /// Screenshot fixture: this machine and paired machines side by side, with
    /// sessions in each. Offline Desktop: no daemon, an inert bridge.
    /// Variants: `one`, `two` (two machines), `offline` (the work machine's
    /// link is lost), `update` (needs a newer Jcode), `migrated` (a version 1
    /// snapshot with `paired://` panels, restored through the real decode path).
    pub(super) fn show_spaces_fixture(
        &mut self,
        variant: &str,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let machine = |id: &str, label: &str| paired::Destination {
            id: id.repeat(32 / id.len()),
            endpoint: format!("https://{label}.example"),
            label: label.into(),
            working_dir: "/work".into(),
        };
        let remote = |id: &str, name: &str| format!("paired://{}/{name}", id.repeat(32 / id.len()));
        let two = matches!(variant, "two");
        let machines = if two {
            vec![machine("aa", "work"), machine("bb", "lab")]
        } else {
            vec![machine("aa", "work")]
        };
        let titles = [
            (0, None, "Refactor the parser"),
            (1, None, "Review the migration"),
            (0, Some("aa"), "Deploy checks"),
            (1, Some("aa"), "Fix flaky CI"),
            (1, Some("aa"), "Triage alerts"),
            (0, Some("bb"), "Benchmark run"),
        ];
        let open = |this: &mut Self,
                    host: Option<&str>,
                    row: usize,
                    title: &str,
                    cx: &mut Context<Self>| {
            let session_id = match host {
                Some(id) => remote(
                    id,
                    &format!("session_{}", title.replace(' ', "_").to_lowercase()),
                ),
                None => format!("session_{}", title.replace(' ', "_").to_lowercase()),
            };
            let first = host.map_or(0, |id| {
                let known = this.space_first_row(&format!("paired:{}", id.repeat(32 / id.len())));
                known.unwrap_or(0)
            });
            this.open_session_with_identity(session_id, Some(title.into()), None, first + row, cx);
        };
        if variant == "migrated" {
            // A flat window as version 1 saved it: every panel in rows 0..3.
            for (row, host, title) in titles.iter().filter(|(_, host, _)| *host != Some("bb")) {
                open(self, *host, *row, title, cx);
            }
            let mut v1 =
                serde_json::to_value(self.snapshot_inner(window, cx, true).unwrap()).unwrap();
            v1["format_version"] = 1.into();
            v1.as_object_mut().unwrap().remove("space_hosts");
            let snapshot = WorkspaceSnapshot::decode(&serde_json::to_vec(&v1).unwrap()).unwrap();
            self.remotes.paired = machines;
            paired::publish_labels(&self.remotes.paired);
            self.apply_snapshot(snapshot, cx);
        } else {
            self.remotes.paired = machines;
            paired::publish_labels(&self.remotes.paired);
            self.sync_spaces();
            for (row, host, title) in &titles {
                if *host != Some("bb") || two {
                    open(self, *host, *row, title, cx);
                }
            }
        }
        let status = |status| (format!("paired:{}", "aa".repeat(16)), status);
        let (host, status) = match variant {
            "offline" => status(machines::MachineStatus::Lost),
            "update" => status(machines::MachineStatus::NeedsUpdate),
            _ => status(machines::MachineStatus::Connected),
        };
        self.remotes.machine_status.insert(host, status);
        if two {
            self.remotes.machine_status.insert(
                format!("paired:{}", "bb".repeat(16)),
                machines::MachineStatus::Connecting,
            );
        }
        self.active_row = 0;
        self.active = 0;
        self.sidebar_view = SidebarView::Sessions;
    }
}
