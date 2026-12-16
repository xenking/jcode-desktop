//! The sidebar, painted.
use super::*;
use sidebar_atoms::density;
use sidebar_row_metadata::{Field, Fields};

impl Workspace {
    pub(super) fn render_files_sidebar(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        if self.pending_remote_files(cx) {
            return div()
                .p_3()
                .text_size(px(11.0))
                .text_color(Theme::global().TEXT_DIM)
                .child("Files will be available when the remote session connects.")
                .into_any_element();
        }
        if self.slots.get(self.active).is_some_and(|slot| {
            harness::is_remote_session(slot.panel.session_id(cx))
                && self.remote_files_source(cx).is_none()
        }) {
            return div()
                .p_3()
                .text_size(px(11.0))
                .text_color(Theme::global().TEXT_DIM)
                .child("The remote session has no working directory.")
                .into_any_element();
        }
        let root = self.file_browser_root(cx);
        self.set_file_tree_root(&root, cx);
        let error = self.file_tree.borrow().error.clone();
        div()
            .id("sidebar-file-list")
            .debug_selector(|| "sidebar-file-list".into())
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.sidebar_scroll)
            .child(
                div()
                    .px_3()
                    .py_2()
                    .font_family(Theme::global().FONT_MONO)
                    .text_size(px(10.0))
                    .text_color(Theme::global().TEXT_DIM)
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(root.display().to_string()),
            )
            .when_some(error, |list, error| {
                list.child(
                    div()
                        .px_3()
                        .py_2()
                        .text_size(px(11.0))
                        .text_color(Theme::global().TEXT_DIM)
                        .child(error),
                )
            })
            .children(self.render_file_entries(&root, 0, cx))
            .into_any_element()
    }

    pub(super) fn render_sidebar_scrollbar(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let sessions = self.sidebar_view == SidebarView::Sessions;
        let outset = if self.layout_mode == crate::config::LayoutMode::FolderTabs {
            SIDEBAR_SCROLLBAR_OUTSET
        } else {
            0.0
        };
        div()
            .id("sidebar-scroll-gutter")
            .debug_selector(|| "sidebar-scroll-gutter".into())
            .absolute()
            .top_0()
            .bottom_0()
            .right(px(-outset))
            .w(px(crate::scrollbar::GUTTER))
            // The gutter is a sibling overlay, not part of the scrollable
            // content. Handle its wheel input just like the folder-tab strip,
            // and consume it so the list underneath cannot scroll twice.
            .on_scroll(
                cx.listener(move |this, event: &gpui::ScrollEvent, window, cx| {
                    let dy = event.delta.pixel_delta(window.line_height()).y;
                    if sessions {
                        this.sidebar_sessions_list.scroll_by(-dy);
                    } else {
                        let handle = &this.sidebar_scroll;
                        let y = (handle.offset().y + dy).clamp(-handle.max_offset().y, px(0.0));
                        handle.set_offset(gpui::point(px(0.0), y));
                    }
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .child(if sessions {
                crate::scrollbar::vertical_list(&self.sidebar_sessions_list, "sidebar-scrollbar")
            } else {
                crate::scrollbar::vertical_with_track(&self.sidebar_scroll, "sidebar-scrollbar")
            })
            .into_any_element()
    }

    /// Replace the set of sessions the daemon is running. Retains the existing
    /// mark of a session that is still running so its animation continues.
    pub(super) fn set_daemon_running(&mut self, running: HashSet<String>, cx: &mut Context<Self>) {
        if running.len() == self.daemon_running.len()
            && running
                .iter()
                .all(|id| self.daemon_running.contains_key(id))
        {
            return;
        }
        self.daemon_running.retain(|id, _| running.contains(id));
        for id in running {
            self.daemon_running
                .entry(id)
                .or_insert_with(|| Panel::daemon_sidebar_mark(cx));
        }
        cx.notify();
    }

    /// Sidebar activity for a session without an open panel.
    pub(super) fn daemon_running_mark(&self, session_id: &str) -> Option<gpui::AnyView> {
        self.daemon_running.get(session_id).cloned()
    }

    pub(super) fn render_sidebar(
        &mut self,
        fullscreen: bool,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        // Start packaged release checks even while Settings is closed.
        updates::ensure_release_check();
        let fit = self.sidebar_row_fit.at_width(if self.compact_sidebar_open {
            SIDEBAR_WIDTH
        } else {
            self.sidebar_custom_width
        });
        let sidebar_panels = self
            .sidebar_panel_metadata
            .as_ref()
            .expect("sidebar metadata prepared before render")
            .read(cx);
        let active_id = self
            .slots
            .get(self.active)
            .map(|slot| sidebar_panels[&slot.panel.entity_id()].session_id.clone());
        let open_marks = self
            .slots
            .iter()
            .filter(|slot| !slot.closing)
            .map(|slot| {
                let panel = &sidebar_panels[&slot.panel.entity_id()];
                (panel.session_id.clone(), panel.sidebar_activity())
            })
            .collect::<HashMap<_, _>>();
        let open_todos = self
            .slots
            .iter()
            .map(|slot| {
                let panel = &sidebar_panels[&slot.panel.entity_id()];
                (panel.session_id.clone(), panel.latest_todo_progress())
            })
            .collect::<HashMap<_, _>>();
        let open_routes = sidebar_panels
            .values()
            .map(|panel| (panel.session_id.clone(), panel.route.clone()))
            .collect::<HashMap<_, _>>();
        let open_caches = self
            .slots
            .iter()
            .filter(|slot| !slot.closing && sidebar_panels[&slot.panel.entity_id()].has_cache)
            .filter_map(|slot| {
                let panel = slot.panel.chat()?;
                Some((
                    sidebar_panels[&panel.entity_id()].session_id.clone(),
                    panel.clone(),
                ))
            })
            .collect::<HashMap<_, _>>();
        let now_ms = swarm_now_ms();
        let working = open_marks
            .iter()
            .filter(|(_, mark)| mark.is_some())
            .map(|(id, _)| id.clone())
            .chain(
                self.daemon_running
                    .keys()
                    .filter(|id| !open_marks.contains_key(*id))
                    .cloned(),
            )
            .collect::<HashSet<_>>();
        self.sidebar_title_pulses.retain(|id| working.contains(id));
        let open_titles = self
            .slots
            .iter()
            .map(|slot| {
                let panel = &sidebar_panels[&slot.panel.entity_id()];
                (panel.session_id.clone(), panel.title.to_string())
            })
            .collect::<HashMap<_, _>>();
        // Live panels are authoritative, including sessions still waiting for
        // creation/catalog acknowledgement. Never wait for a server refresh to
        // make a newly opened neighbor reachable in the sidebar.
        let mut catalog = self.sessions.clone();
        let mut known = catalog
            .iter()
            .map(|session| session.session_id.clone())
            .collect::<HashSet<_>>();
        for slot in self.slots.iter().filter(|slot| !slot.closing) {
            let panel = &sidebar_panels[&slot.panel.entity_id()];
            if (panel.supports_voice() || harness::is_remote_session(&panel.session_id))
                && panel.listable
                && known.insert(panel.session_id.clone())
            {
                catalog.push(jcode_sdk::SessionInfo {
                    user_connected: false,
                    session_id: panel.session_id.clone(),
                    working_dir: panel.working_dir.clone(),
                    title: Some(panel.title.to_string()),
                    status: "active".into(),
                    transcript_bytes: None,
                    saved: false,
                    updated_at_ms: None,
                    last_active_at_ms: None,
                    archived: false,
                    archived_at_ms: None,
                    save_label: None,
                    parent_session_id: None,
                    agent_label: None,
                    swarm_status: None,
                    spawn_grant: None,
                    edit_stats: None,
                    context: None,
                });
            }
        }
        // Only this window's explicitly closed sessions belong in Past. Keep
        // the full runtime catalog elsewhere for search and session recovery.
        let mut kept = catalog
            .iter()
            .filter(|session| {
                open_marks.contains_key(&session.session_id)
                    || session.user_connected
                    || self.sidebar_closed_sessions.contains(&session.session_id)
            })
            .map(|session| session.session_id.clone())
            .collect::<HashSet<_>>();
        let live_swarms = sidebar_swarm::live_swarm_roots(&catalog, &self.worker_meta, now_ms);
        kept.extend(live_swarms.iter().cloned());
        kept.extend(self.machine_sidebar_sessions());
        kept.extend(
            catalog
                .iter()
                .filter(|session| {
                    session.is_agent_started() && working.contains(&session.session_id)
                })
                .map(|session| session.session_id.clone()),
        );

        // Resolve ownership before filtering by window, checkout or connection.
        // An open worker keeps its catalog root even if the root has no panel.
        let swarm = sidebar_swarm::groups_by(&catalog, |a, b| {
            crate::swarm_view::spawn_order(&a.session_id)
                .cmp(&crate::swarm_view::spawn_order(&b.session_id))
        });
        let mut attention = self
            .slots
            .iter()
            .filter(|slot| !slot.closing)
            .map(|slot| &sidebar_panels[&slot.panel.entity_id()])
            .filter(|panel| panel.tab_ring.is_some_and(|ring| ring.needs_owner()))
            .map(|panel| panel.session_id.clone())
            .collect::<HashSet<_>>();
        let by_project = self.sidebar_grouping == crate::config::SidebarGrouping::ByProject;
        let mut agents = HashMap::new();
        let mut nested_workers = HashMap::new();
        let mut descendant_activity = HashMap::new();
        let mut roots_of_kept_workers = HashSet::new();
        for (root, children) in &swarm.children {
            if children
                .iter()
                .any(|child| kept.contains(&child.session.session_id))
            {
                roots_of_kept_workers.insert(root.clone());
                kept.insert(root.clone());
            }
            if !kept.contains(root) {
                continue;
            }

            let mut running = 0;
            let mut latest = 0;
            let mut workers = Vec::with_capacity(children.len());
            for child in children {
                let id = &child.session.session_id;
                let mut worker = crate::swarm_view::Worker::from_session(
                    &child.session,
                    self.worker_meta.get(id),
                    now_ms,
                );
                if attention.contains(id) {
                    attention.insert(root.clone());
                    worker.mark_waiting_on_user();
                }
                running += usize::from(worker.is_running());
                latest = latest.max(sidebar_activity_ms(&child.session)).max(
                    self.worker_meta
                        .get(id)
                        .and_then(|meta| meta.last_activity_ms)
                        .unwrap_or_default(),
                );
                workers.push((child.depth, worker));
            }
            agents.insert(root.clone(), (workers.len(), running));
            descendant_activity.insert(root.clone(), latest);
            nested_workers.insert(root.clone(), workers);
        }
        let positions = self
            .slots
            .iter()
            .enumerate()
            .map(|(index, slot)| {
                (
                    sidebar_panels[&slot.panel.entity_id()].session_id.as_str(),
                    (slot.row, index),
                )
            })
            .collect::<HashMap<_, _>>();
        catalog.sort_by_key(|session| {
            let id = &session.session_id;
            let latest = sidebar_activity_ms(session)
                .max(descendant_activity.get(id).copied().unwrap_or_default());
            (
                std::cmp::Reverse(latest),
                positions
                    .get(id.as_str())
                    .copied()
                    .unwrap_or((usize::MAX, usize::MAX)),
            )
        });
        // Long-running coordinators own dozens of workers. Show the live ones
        // and the latest few finished, fold the rest into "+N finished".
        let mut folded_workers: HashMap<String, usize> = HashMap::new();
        for (root, workers) in nested_workers.iter_mut() {
            let (shown, hidden) = sidebar_swarm::visible(workers);
            if !self
                .expanded_lines
                .contains(&sidebar_swarm::finished_key(root))
            {
                *workers = shown;
            }
            if hidden > 0 {
                folded_workers.insert(root.clone(), hidden);
            }
        }
        // Fading local panels stay mounted, but must not reappear as history
        // or stale globally connected rows before their close completes.
        let closing_sessions = self
            .slots
            .iter()
            .filter(|slot| slot.closing)
            .map(|slot| sidebar_panels[&slot.panel.entity_id()].session_id.clone())
            .collect::<HashSet<_>>();
        let mut grouped = catalog
            .into_iter()
            .filter(|session| {
                let id = &session.session_id;
                kept.contains(id)
                    && !swarm.nested.contains(id)
                    && (!closing_sessions.contains(id) || roots_of_kept_workers.contains(id))
            })
            .collect::<Vec<_>>();
        // Activity order survives within each connection. Owner questions
        // form a single group across all connections.
        grouped.sort_by_key(|session| {
            if attention.contains(&session.session_id) {
                (false, 0)
            } else {
                (true, self.session_machine(session))
            }
        });
        let waiting_on_me = self.sidebar_waiting_on_me;
        let waiting_count = grouped
            .iter()
            .filter(|session| attention.contains(&session.session_id))
            .count();
        if waiting_on_me {
            grouped.retain(|session| attention.contains(&session.session_id));
        }
        let mut groups: Vec<(sidebar_projects::Project, usize, usize)> = Vec::new();
        let mut group_indices = HashMap::<(bool, usize, String), usize>::new();
        let mut members: Vec<Vec<SidebarRow>> = Vec::new();
        let mut project_checkouts: Vec<Vec<sidebar_projects::Checkout>> = Vec::new();
        for session in grouped {
            let open = open_marks.contains_key(&session.session_id);
            let live = open
                || session.user_connected
                || live_swarms.contains(&session.session_id)
                || roots_of_kept_workers.contains(&session.session_id);
            let needs_owner = attention.contains(&session.session_id);
            let project_grouping = by_project && !needs_owner;
            let collection = project_grouping
                .then(|| self.collections.collection_of(&session.session_id))
                .flatten()
                .map(|c| (c.id.clone(), c.name.clone()));
            let (project, subdirectory) = match collection {
                // Inside a collection, the session's folder is a detail line.
                Some((id, name)) => (
                    sidebar_projects::Project {
                        key: sidebar_collections::key(&id),
                        label: name,
                        location: None,
                        git: false,
                    },
                    sidebar_session_directory(&session),
                ),
                None if project_grouping => self.sidebar_projects.project(&session),
                None => (
                    sidebar_projects::Project {
                        key: sidebar_projects::OTHER.into(),
                        label: String::new(),
                        location: None,
                        git: false,
                    },
                    None,
                ),
            };
            let checkout = (project_grouping
                && sidebar_collections::id_from_key(&project.key).is_none())
            .then(|| self.sidebar_projects.checkout(&session))
            .flatten();
            let machine = if needs_owner {
                0
            } else {
                self.session_machine(&session)
            };
            let key = (needs_owner, machine, project.key.clone());
            let index = match group_indices.get(&key).copied() {
                Some(index) => index,
                None => {
                    group_indices.insert(key, groups.len());
                    groups.push((project, 0, 0));
                    members.push(Vec::new());
                    project_checkouts.push(Vec::new());
                    groups.len() - 1
                }
            };
            if let Some(checkout) = &checkout
                && !project_checkouts[index]
                    .iter()
                    .any(|c| c.path == checkout.path)
            {
                project_checkouts[index].push(checkout.clone());
            }
            // Inside a linked worktree the path relative to the main checkout
            // is noise. The checkout header already names the branch.
            let subdirectory = match &checkout {
                Some(checkout) if checkout.linked => session
                    .working_dir
                    .as_deref()
                    .and_then(|dir| Path::new(dir).strip_prefix(&checkout.path).ok())
                    .filter(|relative| !relative.as_os_str().is_empty())
                    .map(|relative| relative.to_string_lossy().into_owned()),
                _ => subdirectory,
            };
            groups[index].1 += usize::from(live);
            groups[index].2 += 1;
            let agents = agents.get(&session.session_id).copied().unwrap_or_default();
            members[index].push(SidebarRow {
                open,
                live,
                session,
                project: index,
                subdirectory,
                machine_header: None,
                header: false,
                collapsed: false,
                checkout,
                checkout_header: false,
                section: (needs_owner && !waiting_on_me).then_some("Needs attention"),
                agents,
            });
        }
        for (index, rows) in members.iter_mut().enumerate() {
            let rank = |row: &SidebarRow| {
                row.checkout
                    .as_ref()
                    .and_then(|c| {
                        project_checkouts[index]
                            .iter()
                            .position(|p| p.path == c.path)
                    })
                    .unwrap_or(usize::MAX)
            };
            rows.sort_by_key(rank);
        }
        // Branch rows appear once a project spans several checkouts. A single
        // checkout shows its branch on the project header instead.
        let checkout_rows = project_checkouts
            .iter()
            .map(|checkouts| checkouts.len() > 1 || checkouts.iter().any(|c| c.linked))
            .collect::<Vec<_>>();
        let project_branches = project_checkouts
            .iter()
            .zip(&checkout_rows)
            .map(|(checkouts, rows)| {
                (!rows)
                    .then(|| checkouts.first().map(|c| c.branch.clone()))
                    .flatten()
            })
            .collect::<Vec<_>>();
        let active_project = active_id.as_deref().and_then(|id| {
            members
                .iter()
                .position(|rows| rows.iter().any(|row| row.session.session_id == id))
        });
        self.sidebar_projects.sync_focus(
            active_id.as_deref(),
            active_project.map(|index| groups[index].0.key.as_str()),
        );
        let headers = |index: usize| {
            by_project
                && !waiting_on_me
                && members[index][0].section.is_none()
                && (groups[index].0.key != sidebar_projects::OTHER || groups.len() > 1)
        };
        let any_live = groups.iter().any(|(_, live, _)| *live > 0);
        let collapsed_projects = groups
            .iter()
            .zip(&members)
            .enumerate()
            .map(|(index, ((project, live, _), rows))| {
                // A collection the user built stays open unless they fold it, and so does
                // a paired machine's work: its sessions are the reason its heading is there.
                let default = sidebar_collections::id_from_key(&project.key).is_none()
                    && any_live
                    && *live == 0
                    && rows
                        .first()
                        .is_none_or(|row| self.session_machine(&row.session) == 0);
                headers(index) && self.sidebar_projects.collapsed(&project.key, default)
            })
            .collect::<Vec<_>>();
        let machines_shown = self.machines_shown();
        let mut machines_listed = std::collections::BTreeSet::new();
        let mut ordered_sessions = Vec::new();
        let project_headers = (0..groups.len()).map(headers).collect::<Vec<_>>();
        for (index, rows) in members.into_iter().enumerate() {
            let collapsed = collapsed_projects[index];
            let machine = rows
                .first()
                .map_or(0, |row| self.session_machine(&row.session));
            let mut previous_checkout: Option<Option<String>> = None;
            for (position, mut row) in rows.into_iter().enumerate() {
                if collapsed && position > 0 {
                    // One representative keeps the header a real list row.
                    break;
                }
                if position == 0
                    && row.section.is_none()
                    && machines_shown
                    && !waiting_on_me
                    && machines_listed.insert(machine)
                {
                    row.machine_header = Some(machine);
                }
                row.header = project_headers[index] && position == 0;
                if position != 0 {
                    row.section = None;
                }
                row.collapsed = collapsed;
                let checkout = row.checkout.as_ref().map(|c| c.path.clone());
                if previous_checkout.as_ref() != Some(&checkout) {
                    row.checkout_header = checkout_rows[index] && !collapsed;
                }
                previous_checkout = Some(checkout);
                ordered_sessions.push(row);
            }
        }
        // A machine with nothing listed still needs its workspaces reachable.
        // Those ahead of the first listed machine lead the list; the rest trail it.
        let first_listed = machines_listed.iter().next().copied();
        let (machines_above, machines_below): (Vec<usize>, Vec<usize>) =
            (0..=self.space_hosts.len())
                .filter(|machine| {
                    !waiting_on_me && machines_shown && !machines_listed.contains(machine)
                })
                .partition(|machine| {
                    attention.is_empty() && first_listed.is_none_or(|first| *machine < first)
                });
        let selection_order = std::rc::Rc::new(
            ordered_sessions
                .iter()
                .filter(|row| row.open && !row.collapsed)
                .map(|row| row.session.session_id.clone())
                .collect::<Vec<_>>(),
        );
        self.sidebar_selection.retain(&selection_order);
        // Keep only visible rows (plus a small overscan) in GPUI's layout and
        // text-shaping work. Hover invalidates this view, so eagerly building
        // all history rows here makes pointer latency scale with history size.
        let layout = ordered_sessions
            .iter()
            .map(|row| {
                let session = &row.session;
                let selected = active_id.as_ref().is_some_and(|id| {
                    id == &session.session_id
                        || swarm
                            .children
                            .get(&session.session_id)
                            .is_some_and(|children| {
                                children.iter().any(|child| &child.session.session_id == id)
                            })
                });
                SidebarSessionLayout {
                    session_id: session.session_id.clone(),
                    open: row.open,
                    project: row.project,
                    machine_header: row.machine_header,
                    header: row.header,
                    checkout_header: row.checkout_header,
                    section: row.section,
                    collapsed: row.collapsed,
                    selected,
                    saved: session.saved,
                    details: open_caches.contains_key(&session.session_id)
                        || session
                            .context
                            .as_ref()
                            .is_some_and(|context| context.cache_expires_at_ms.is_some())
                        || open_todos
                            .get(&session.session_id)
                            .is_some_and(Option::is_some)
                        || self.sidebar_todo_progress.contains_key(&session.session_id)
                        || sidebar_activity_ms(session) > 0
                        || session.transcript_bytes.is_some_and(|bytes| bytes > 0),
                    menu: self.collection_menu.is_open_for(&session.session_id),
                    workers: (!row.collapsed)
                        .then(|| nested_workers.get(&session.session_id))
                        .flatten()
                        .map(|workers| {
                            sidebar_swarm::layout_key(
                                workers,
                                folded_workers
                                    .get(&session.session_id)
                                    .copied()
                                    .unwrap_or(0),
                            )
                        })
                        .unwrap_or_default(),
                }
            })
            .collect::<Vec<_>>();
        let newly_opened_active = layout.iter().position(|row| {
            row.open
                && row.selected
                && !self
                    .sidebar_session_layout
                    .iter()
                    .any(|old| old.open && old.session_id == row.session_id)
        });
        sync_sidebar_session_layout(
            &self.sidebar_sessions_list,
            &mut self.sidebar_session_layout,
            layout,
        );
        if let Some(index) = newly_opened_active {
            self.sidebar_sessions_list.scroll_to_reveal_item(index);
        }
        // Render read cached Git state only. Probe what it lacked off-thread.
        self.sidebar_projects
            .probe_in_background(cx, |workspace: &mut Self| &mut workspace.sidebar_projects);
        let folders = self.layout_mode == crate::config::LayoutMode::FolderTabs;
        let folder_frame = self.folder_frame.clone();
        let workspace = cx.entity();
        let mut list = div()
            .id("sidebar-session-list")
            .debug_selector(|| "sidebar-session-list".into())
            .flex_1()
            .min_h_0()
            .overflow_hidden();
        list = list.flex().flex_col();
        if let Some(applets) = self.sidebar_applets.take() {
            list = list.child(applets);
        }
        if let Some(form) = self.render_worktree_form(cx) {
            list = list.child(form);
        }
        if let Some(form) = self.render_collection_form(cx) {
            list = list.child(form);
        }
        // Collections with no chats yet have no row to carry a header.
        let empty_collections = self
            .collections
            .all()
            .into_iter()
            .filter(|c| {
                !groups
                    .iter()
                    .any(|(p, _, _)| p.key == sidebar_collections::key(&c.id))
            })
            .collect::<Vec<_>>();
        let mut trailing_empty_collections = None;
        if by_project
            && !waiting_on_me
            && let Some(empty) = self.render_empty_collections(&empty_collections, cx)
        {
            if attention.is_empty() {
                list = list.child(empty);
            } else {
                trailing_empty_collections = Some(empty);
            }
        }
        for machine in machines_above {
            list = list.child(self.render_machine_header(machine, true, cx));
        }
        if !self.sidebar_selection.is_empty() {
            let selected = self.sidebar_selection.ordered(&selection_order);
            let all_pinned = selected.iter().all(|id| {
                self.sessions
                    .iter()
                    .any(|session| &session.session_id == id && session.saved)
            });
            let all_selected = selected.len() == selection_order.len();
            let button = |id: &'static str, icon: &'static [u8], hint: &'static str| {
                div()
                    .id(id)
                    .debug_selector(move || id.into())
                    .aria_label(hint)
                    .size(px(26.0))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_md()
                    .bg(Theme::global().ACCENT_DIM)
                    .cursor_pointer()
                    .hover(|el| el.bg(Theme::global().TOOL_BG))
                    .tooltip(crate::components::Tooltip::text(hint).builder())
                    .child(
                        gpui::svg()
                            .data(icon)
                            .size(px(15.0))
                            .text_color(Theme::global().TEXT),
                    )
            };
            let owner = cx.weak_entity();
            let act =
                move |f: fn(&mut Workspace, Vec<String>, &mut Window, &mut Context<Workspace>)| {
                    let owner = owner.clone();
                    let selected = selected.clone();
                    move |window: &mut Window, cx: &mut gpui::App| {
                        window.prevent_default();
                        cx.stop_propagation();
                        let selected = selected.clone();
                        let _ = owner.update(cx, |this, cx| f(this, selected, window, cx));
                    }
                };
            let order = selection_order.clone();
            let owner = cx.weak_entity();
            let select_all = move |window: &mut Window, cx: &mut gpui::App| {
                window.prevent_default();
                cx.stop_propagation();
                let _ = owner.update(cx, |this, cx| {
                    this.sidebar_selection.select_all(&order);
                    cx.notify();
                });
            };
            list = list.child(
                div()
                    .id("sidebar-selection-bar")
                    .debug_selector(|| "sidebar-selection-bar".into())
                    .flex_none()
                    .px_3()
                    .py_2()
                    .flex()
                    .items_center()
                    .gap_1()
                    .text_size(px(11.0))
                    .child(
                        div()
                            .id("sidebar-selection-count")
                            .debug_selector(|| "sidebar-selection-count".into())
                            .mr_1()
                            .child(format!("{}", self.sidebar_selection.len()))
                            .tooltip(crate::components::Tooltip::text("Selected sessions").builder()),
                    )
                    .child(crate::keyboard::press_button(
                        button(
                            "sidebar-move-selected",
                            include_bytes!("../../../../../../assets/icons/arrow-right-to-line.svg"),
                            "Move selected sessions to this workspace",
                        ),
                        act(|this, ids, window, cx| {
                            let row = this.active_row;
                            this.move_sidebar_sessions_to_row(&ids, row, window, cx);
                        }),
                    ))
                    .child(crate::keyboard::press_button(
                        if all_pinned {
                            button(
                                "sidebar-pin-selected",
                                include_bytes!("../../../../../../assets/icons/pin.svg"),
                                "Remove selected sessions from bookmarks",
                            )
                        } else {
                            button(
                                "sidebar-pin-selected",
                                include_bytes!("../../../../../../assets/icons/pin.svg"),
                                "Bookmark selected sessions",
                            )
                        },
                        if all_pinned {
                            act(|this, ids, _, cx| this.pin_sidebar_sessions(&ids, false, cx))
                        } else {
                            act(|this, ids, _, cx| this.pin_sidebar_sessions(&ids, true, cx))
                        },
                    ))
                    .when(!all_selected, |bar| {
                        bar.child(crate::keyboard::press_button(
                            button(
                                "sidebar-select-all",
                                include_bytes!("../../../../../../assets/icons/todo-check.svg"),
                                "Select every open session",
                            ),
                            select_all,
                        ))
                    })
                    .child(crate::keyboard::press_button(
                        button(
                            "sidebar-clear-selection",
                            br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><rect x="4" y="4" width="16" height="16" rx="2" fill="none" stroke="currentColor" stroke-width="2"/><path d="M8 16L16 8" fill="none" stroke="currentColor" stroke-width="2"/></svg>"#,
                            "Clear selection",
                        ),
                        act(|this, _, _, cx| {
                            this.sidebar_selection.clear();
                            cx.notify();
                        }),
                    ))
                    .child(crate::keyboard::press_button(
                        button(
                            "sidebar-close-selected",
                            include_bytes!("../../../../../../assets/icons/close.svg"),
                            "Close selected panels; sessions stay in history",
                        ),
                        act(|this, ids, window, cx| this.close_sidebar_sessions(ids, window, cx)),
                    )),
            );
        }
        if !ordered_sessions.is_empty() {
            list = list.child(div().relative().w_full().flex_1().min_h_0().child(
                gpui::list(
                    self.sidebar_sessions_list.clone(),
                    move |sidebar_index, window, cx| {
                        let row = &ordered_sessions[sidebar_index];
                        let is_open = row.open;
                        let live = row.live;
                        let needs_owner = attention.contains(&row.session.session_id);
                        let session = &row.session;
                        workspace.update(cx, |this, cx| {
                            let mut list = div()
                                .w_full()
                                .flex()
                                .flex_col()
                                .relative()
                                .when(sidebar_index == 0, |el| el.pt(px(density::LIST_EDGE)))
                                .when(sidebar_index + 1 == ordered_sessions.len(), |el| el.pb(px(density::LIST_EDGE)))
                                .when(!needs_owner && this.machine_offline(this.session_machine(session)), |el| el.opacity(0.55));
                            if let Some(machine) = row.machine_header {
                                list = list.child(this.render_machine_header(machine, false, cx));
                            }
                            if row.header {
                                let (project, _, count) = &groups[row.project];
                                let header = if sidebar_collections::id_from_key(&project.key).is_some() {
                                    this.render_collection_header(row.project, project, *count, collapsed_projects[row.project], cx)
                                } else {
                                    this.render_project_header(row.project, project, *count, collapsed_projects[row.project], project_branches[row.project].clone(), cx)
                                };
                                list = list
                                    .when(sidebar_index > 0, |el| el.pt(px(density::GROUP_GAP)))
                                    .child(header);
                            }
                            if row.checkout_header {
                                list = list.child(this.render_checkout_header(sidebar_index, row.checkout.as_ref(), cx));
                            }
                            if row.collapsed {
                                return list.into_any_element();
                            }
                            if let Some(section) = row.section {
                                list = list.child(
                                    div()
                                        .debug_selector(|| "sidebar-needs-attention".into())
                                        .ml(px(if checkout_rows[row.project] { 30.0 } else { 20.0 }))
                                        .mt(px(2.0))
                                        .mb(px(2.0))
                                        .text_size(px(9.0))
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .text_color(Theme::global().TEXT_FAINT)
                                        .child(section),
                                );
                            }
                            let selected =
                                active_id.as_deref() == Some(session.session_id.as_str());
                            let (icon, title) = sidebar_session_title_with_open_title(
                                session,
                                open_titles.get(&session.session_id).map(String::as_str),
                            );
                            #[cfg(test)]
                            tests::SIDEBAR_TITLE_RENDERS.with(|count| count.set(count.get() + 1));
                            let directory = row.subdirectory.clone();
                            // Todo progress leads the details line: live from an
                            // open panel, otherwise from the persisted snapshot.
                            let todo_progress = open_todos
                                .get(&session.session_id)
                                .copied()
                                .flatten()
                                .or_else(|| this.sidebar_todo_progress.get(&session.session_id).copied());
                            let todo_session = session.clone();
                            let tokens = sidebar_tokens(session);
                            let age = sidebar_age(session, now_ms);
                            let cache_panel = open_caches.get(&session.session_id);
                            let has_cache = cache_panel.is_some() || session.context.as_ref()
                                .is_some_and(|context| context.cache_expires_at_ms.is_some());
                            let route = open_routes.get(&session.session_id).cloned().unwrap_or_default()
                                .with_catalog(session, this.worker_meta.get(&session.session_id));
                            let model = route.model.as_deref().map(crate::swarm_view::compact_model);
                            let effort = route.effort.as_deref()
                                .and_then(|effort| crate::effort_icon::icon(effort, 10.0));
                            let fields = Fields::present([
                                (Field::Todos, todo_progress.is_some()),
                                (Field::Tokens, tokens.is_some()),
                                (Field::Account, route.account.is_some()),
                                (Field::Effort, effort.is_some()),
                                (Field::Cache, has_cache),
                                (Field::Model, model.is_some()),
                                (Field::Provider, route.provider.is_some() || model.is_some()),
                                (Field::Activity, age.is_some()),
                            ]);
                            let visible = fit.visible(fields, checkout_rows[row.project]);
                            let cache = visible.contains(Field::Cache)
                                .then(|| sidebar_cache::render(session, cache_panel, window, cx)).flatten();
                            let provider = visible.contains(Field::Provider).then(|| {
                                crate::provider_mark::render(
                                    route.provider.as_deref(), route.model.as_deref(), 10.0, Theme::global().TEXT_FAINT,
                                )
                            });
                            // An open panel owns its richer live mark. Otherwise
                            // show the daemon's view, so sessions running in the
                            // background (other clients, swarm workers, closed
                            // panels) still spin in the sidebar.
                            let activity = match open_marks.get(&session.session_id) {
                                Some(mark) => mark.clone(),
                                None => this.daemon_running_mark(&session.session_id),
                            };

                            let group_selected = is_open && this.sidebar_selection.contains(&session.session_id);
                            let (_, agent_working) = row.agents;
                            let running_workers = nested_workers.get(&session.session_id).into_iter().flatten()
                                .filter(|(_, worker)| worker.is_running())
                                .map(|(_, worker)| worker.clone()).collect::<Vec<_>>();
                            let under_checkout = checkout_rows[row.project];
                            let close_id = session.session_id.clone();
                            let pin_id = session.session_id.clone();
                            let pinned = session.saved;
                            let release_id = session.session_id.clone();
                            let release_out_id = session.session_id.clone();
                            let context_id = session.session_id.clone();
                            let grant_row_id = session.session_id.clone();
                            let menu_open = this.collection_menu.is_open_for(&session.session_id);
                            let menu_session = session.session_id.clone();
                            let coordinator_grant = session.spawn_grant.clone().map(|grant| super::spawn_grant_editor::GrantTarget {
                                owner: menu_session.clone(),
                                session: menu_session.clone(),
                                name: title.clone(),
                                grant,
                            });
                            let grant_editable = crate::swarm_view::can_edit_spawn_grant(session);
                            let selection_order = selection_order.clone();
                            let hovered = this.sidebar_hovered_session.as_deref() == Some(session.session_id.as_str());
                            let working = activity.is_some();
                            let hover_id = session.session_id.clone();
                            let title_pulse = working.then(|| {
                                this.sidebar_title_pulses.get(
                                    &session.session_id,
                                    crate::pulse_text::Kind::PulseText {
                                        text: title.clone().into(),
                                        period: crate::pulse_text::TOOL_PULSE_PERIOD,
                                        curve: sidebar_title_pulse,
                                    },
                                    cx,
                                )
                            });
                            let session = session.clone();
                            let keyboard_session = session.clone();
                            list = list.child(
                                crate::keyboard::button(div().id(("sidebar-session", sidebar_index)))
                                    .on_click(cx.listener(move |this, event, window, cx| {
                                        if matches!(event, gpui::ClickEvent::Keyboard(_)) {
                                            cx.stop_propagation();
                                            this.activate_session(keyboard_session.clone(), window, cx);
                                        }
                                    }))
                                    .on_hover(cx.listener(move |this, hovering: &bool, _, cx| {
                                        let current = this.sidebar_hovered_session.as_deref() == Some(hover_id.as_str());
                                        if *hovering && !current {
                                            this.sidebar_hovered_session = Some(hover_id.clone());
                                            cx.notify();
                                        } else if !*hovering && current {
                                            this.sidebar_hovered_session = None;
                                            cx.notify();
                                        }
                                    }))
                                    .group("sidebar-session-row")
                                    // Secondary-click target for the "Edit spawn
                                    // grant" menu entry in fixture journeys.
                                    .children(crate::fixture_control_targets::marker(
                                        {
                                            let id = grant_row_id.clone();
                                            move || format!("spawn-grant:session:{id}")
                                        },
                                        || Some(grant_row_id.clone()),
                                    ))
                                    .when_some(directory, |el, directory| el.tooltip(
                                        crate::components::Tooltip::text(directory).builder()
                                    ))
                                    .debug_selector(move || {
                                        format!("sidebar-session-{sidebar_index}")
                                    })
                                    .ml_2()
                                    .when(under_checkout, |el| el.ml(px(18.0)))
                                    .mr_2()
                                    .mb(px(density::ROW_INSET))
                                    .relative()
                                    .px_2()
                                    .py(px(density::ROW_INSET))
                                    .flex()
                                    .flex_col()
                                    .gap(px(density::ROW_INSET))
                                    .rounded_lg()
                                    .cursor_pointer()
                                    .when(selected && folders, |el| el.child(folder_surface::measure(
                                        folder_frame.clone(), folder_surface::Region::SelectedTab,
                                    )))
                                    .when(!folders, |el| el.mr_2().rounded_lg().bg(if selected {
                                        Theme::global().PANEL_BG
                                    } else {
                                        Theme::global().HEADER_BG
                                    }))
                                    .border_l_1()
                                    .border_t_1()
                                    .border_b_1()
                                    .border_color(gpui::rgba(0x00000000))
                                    .when(group_selected, |el| el.bg(Theme::global().ACCENT_DIM).border_color(Theme::global().ACCENT))
                                    .pr(px(crate::scrollbar::GUTTER + 8.0))
                                    .when(!selected, |el| el.hover(move |el| el.bg(Theme::global().PANEL_BG)))
                                    .on_mouse_down(
                                        gpui::MouseButton::Left,
                                        cx.listener(move |this, event: &gpui::MouseDownEvent, window, _cx| {
                                            // Release will explicitly focus the session's composer.
                                            // Otherwise the focusable workspace ancestor handles
                                            // this same press afterward and steals focus back.
                                            window.prevent_default();
                                            this.begin_sidebar_gesture(session.clone(), selection_order.clone(), is_open, event);
                                        }),
                                    )
                                    .on_mouse_up(gpui::MouseButton::Left, cx.listener(move |this, event, window, cx| {
                                        this.finish_sidebar_gesture(&release_id, true, event, window, cx);
                                    }))
                                    .on_mouse_up_out(gpui::MouseButton::Left, cx.listener(move |this, event, window, cx| {
                                        this.finish_sidebar_gesture(&release_out_id, false, event, window, cx);
                                    }))
                                    // Right-click opens the collection menu.
                                    .on_mouse_down(gpui::MouseButton::Right, cx.listener(move |this, _, window, cx| {
                                        window.prevent_default();
                                        cx.stop_propagation();
                                        this.sidebar_gesture = None;
                                        this.collection_menu.show(&context_id);
                                        cx.notify();
                                    }))
                                    .on_scroll(cx.listener(|this, _, _, _| {
                                        this.sidebar_gesture = None;
                                    }))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .h(px(density::TITLE_HEIGHT))
                                            .child(
                                                div()
                                                    .w(px(16.0))
                                                    .flex_none()
                                                    .text_size(px(12.0))
                                                    .child(icon),
                                            )
                                            .child({
                                                let container = div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .max_h(px(density::TITLE_HEIGHT))
                                                    .truncate()
                                                    .debug_selector(move || {
                                                        format!(
                                                            "sidebar-session-title-{sidebar_index}"
                                                        )
                                                    })
                                                    .text_size(px(12.0))
                                                    .line_height(px(density::TITLE_HEIGHT))
                                                    // Past sessions stay listed but read dimmer than live ones.
                                                    .when(!live, |el| el.text_color(Theme::global().TEXT_DIM));
                                                // A working session's title breathes in step
                                                // with running tool rows. The pulse is its own
                                                // view, so a tick redraws only the title instead
                                                // of the whole workspace.
                                                match title_pulse {
                                                    Some(pulse) => container.child(pulse),
                                                    None => container.child(title),
                                                }
                                            })
                                            .when(agent_working > 0, |row| row.child(
                                                div()
                                                    .id(("sidebar-agents", sidebar_index))
                                                    .debug_selector(move || format!("sidebar-agents-{sidebar_index}"))
                                                    .flex_none().h(px(16.0)).px(px(6.0))
                                                    .flex().items_center().gap(px(3.0)).rounded_full()
                                                    .bg(Theme::global().ACCENT_DIM)
                                                    .text_size(px(9.0)).text_color(Theme::global().TEXT_DIM)
                                                    .cursor_pointer()
                                                    .tooltip(move |_, cx| cx.new(|_| sidebar_header::WorkersTooltip(running_workers.clone())).into())
                                                    .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, _, window, cx| {
                                                        window.prevent_default();
                                                        cx.stop_propagation();
                                                        this.sidebar_gesture = None;
                                                        this.sidebar_sessions_list.scroll_to(gpui::ListOffset { item_ix: sidebar_index, offset_in_item: px(0.0) });
                                                        cx.notify();
                                                    }))
                                                    .child(gpui::svg().data(include_bytes!("../../../../../../assets/icons/swarm.svg").as_slice()).size(px(9.0)).text_color(Theme::global().TEXT_DIM))
                                                    .child(div().debug_selector(move || format!("sidebar-agents-count-{sidebar_index}-{agent_working}")).child(agent_working.to_string())),
                                            ))
                                            // Idle rows keep the pin visible when pinned. Hovering
                                            // swaps any spinner for the pin and close actions, so the
                                            // title can use the full width the rest of the time.
                                            .when(hovered || (pinned && !working), |row| row
                                                // Pinning is /save: pinned sessions sort to the top.
                                                .child(
                                                    div()
                                                        .id(("sidebar-pin", sidebar_index))
                                                        .debug_selector(move || format!("sidebar-pin-{sidebar_index}"))
                                                        .flex_none()
                                                        .size(px(density::TITLE_HEIGHT))
                                                        .flex()
                                                        .items_center()
                                                        .justify_center()
                                                        .rounded_full()
                                                        .cursor_pointer()
                                                        .hover(|el| el.bg(Theme::global().TOOL_BG))
                                                        .tooltip(crate::components::Tooltip::text(if pinned { "Unpin session" } else { "Pin session" }).builder())
                                                        .child(
                                                            gpui::svg()
                                                                .data(include_bytes!("../../../../../../assets/icons/pin.svg").as_slice())
                                                                .size(px(11.0))
                                                                .text_color(if pinned {
                                                                    Theme::global().ACCENT
                                                                } else {
                                                                    Theme::global().TEXT_DIM
                                                                }),
                                                        )
                                                        .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, _, window, cx| {
                                                            window.prevent_default();
                                                            cx.stop_propagation();
                                                            this.sidebar_gesture = None;
                                                            this.set_session_pinned(&pin_id, !pinned, cx);
                                                        })),
                                                )
                                                // Last child: the hover close sits at the row's far right.
                                                .when(is_open && hovered, |row| row.child(
                                                    div().id(("sidebar-close", sidebar_index))
                                                        .debug_selector(move || format!("sidebar-close-{sidebar_index}"))
                                                        .flex_none().size(px(density::TITLE_HEIGHT)).flex().items_center().justify_center().cursor_pointer().child("×")
                                                        .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, _, window, cx| {
                                                            window.prevent_default();
                                                            cx.stop_propagation();
                                                            this.sidebar_gesture = None;
                                                            this.close_sidebar_sessions(vec![close_id.clone()], window, cx);
                                                        }))
                                                ))
                                            )
                                            // Last child: the spinner sits at the row's far right.
                                            .when_some(activity.filter(|_| !hovered), |row, spinner| {
                                                row.child(
                                                    div()
                                                        .debug_selector(move || {
                                                            format!("sidebar-session-spinner-{sidebar_index}")
                                                        })
                                                        .flex_none()
                                                        .child(spinner),
                                                )
                                            })
                                    )
                                    .when(!fields.is_empty(), |row| {
                                        row.child(
                                            div()
                                                .debug_selector(move || format!("sidebar-metadata-{sidebar_index}"))
                                                .flex()
                                                .justify_end()
                                                .items_center()
                                                .gap(px(sidebar_row_metadata::GAP))
                                                .h(px(density::DETAILS_HEIGHT))
                                                .line_height(px(density::DETAILS_HEIGHT))
                                                .min_w_0()
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .text_size(px(9.0))
                                                .text_color(Theme::global().TEXT_DIM)
                                                .when_some(todo_progress.filter(|_| visible.contains(Field::Todos)), |line, (done, total)| line.child(
                                                    crate::keyboard::press_button(
                                                        div().id(("sidebar-todos", sidebar_index)),
                                                        {
                                                            let todo_session = todo_session.clone();
                                                            let entity = cx.weak_entity();
                                                            move |window, cx| {
                                                                window.prevent_default();
                                                                cx.stop_propagation();
                                                                let _ = entity.update(cx, |this, cx| {
                                                                    this.sidebar_gesture = None;
                                                                    this.show_orchestration(Some(todo_session.clone()), window, cx);
                                                                });
                                                            }
                                                        },
                                                    )
                                                        .flex_none().flex().items_center().gap(px(2.0))
                                                        .relative()
                                                        .debug_selector(move || format!("sidebar-todos-{sidebar_index}"))
                                                        .children(crate::fixture_control_targets::marker(
                                                            || format!("sidebar-todos:{}", todo_session.session_id),
                                                            || None,
                                                        ))
                                                        .when(done == total, |el| el.text_color(Theme::global().OK))
                                                        .rounded_full().pr(px(2.0)).cursor_pointer()
                                                        .hover(|el| el.bg(Theme::global().TOOL_BG))
                                                        .tooltip(crate::components::Tooltip::text("Open session todos").builder())
                                                        .child(div().debug_selector(move || format!("sidebar-todos-icon-{sidebar_index}")).flex_none().child(
                                                            gpui::svg().data(include_bytes!("../../../../../../assets/icons/todo-check.svg").as_slice()).size(px(9.0)).text_color(if done == total { Theme::global().OK } else { Theme::global().TEXT_DIM })
                                                        ))
                                                        .child(format!("{done}/{total}")),
                                                ))
                                                .child(div().flex_1())
                                                .children(route.account.filter(|_| visible.contains(Field::Account)).map(|account| {
                                                    div().flex_none().text_size(px(10.0))
                                                        .debug_selector(move || format!("sidebar-account-icon-{sidebar_index}"))
                                                        .child(account)
                                                }))
                                                .child(sidebar_row_metadata::route(
                                                    "sidebar",
                                                    &sidebar_index.to_string(),
                                                    provider,
                                                    model.filter(|_| visible.contains(Field::Model)),
                                                    effort.filter(|_| visible.contains(Field::Effort)),
                                                ))
                                                .when_some(tokens.filter(|_| visible.contains(Field::Tokens)), |line, tokens| {
                                                    let selector = format!("sidebar-tokens-{sidebar_index}:{tokens}");
                                                    line.child(div().flex_none()
                                                        .debug_selector(move || selector.clone())
                                                        .child(tokens))
                                                })
                                                .children(cache)
                                                .when_some(age, |line, age| {
                                                    let selector = format!("sidebar-activity-{sidebar_index}:{age}");
                                                    line.child(div().flex_none()
                                                        .debug_selector(move || selector.clone())
                                                        .child(age))
                                                }),
                                        )
                                    }),
                            );
                            if let Some(workers) = nested_workers.get(&menu_session) {
                                let folded = folded_workers.get(&menu_session).copied().unwrap_or(0);
                                let expanded_lines = this.expanded_lines.clone();
                                list = list.child(sidebar_swarm::render_workers(
                                    sidebar_swarm::WorkerRowsLayout {
                                        sidebar_index,
                                        session_id: &menu_session,
                                        under_checkout,
                                        width: if this.compact_sidebar_open { SIDEBAR_WIDTH } else { this.sidebar_custom_width },
                                    },
                                    workers,
                                    folded,
                                    &mut this.swarm_marks,
                                    &expanded_lines,
                                    cx,
                                    |this, id, window, cx| {
                                        this.open_swarm_worker(id, cx);
                                        this.focus_active(window, cx);
                                    },
                                    |this, key, _| { crate::panel::expandable::Regions::flip(&mut this.expanded_lines, key); },
                                    Self::open_spawn_grant,
                                ));
                            }
                            if menu_open {
                                let menu = this.render_collection_menu(
                                    &menu_session,
                                    coordinator_grant,
                                    grant_editable,
                                    cx,
                                );
                                list = list.child(div().ml(px(28.0)).mr(px(crate::scrollbar::GUTTER + 8.0)).mb_1().child(menu));
                            }
                            list.into_any_element()
                        })
                    },
                )
                .size_full(),
            ));
        }
        if let Some(empty) = trailing_empty_collections {
            list = list.child(empty);
        }
        for machine in machines_below {
            list = list.child(self.render_machine_header(machine, true, cx));
        }

        if self.sidebar_session_layout.is_empty() {
            list = list.child(
                div()
                    .p_4()
                    .text_size(px(11.0))
                    .text_color(Theme::global().TEXT_DIM)
                    .debug_selector(move || {
                        if waiting_on_me {
                            "sidebar-waiting-empty".into()
                        } else {
                            "sidebar-history-empty".into()
                        }
                    })
                    .child(if waiting_on_me {
                        "Nothing is waiting on you"
                    } else if self.connected {
                        "no previous sessions"
                    } else {
                        "loading sessions..."
                    }),
            );
        }

        div()
            .w(px(if self.compact_sidebar_open {
                SIDEBAR_WIDTH
            } else {
                self.sidebar_custom_width
            }))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .debug_selector(|| "sidebar".into())
            .on_mouse_move(cx.listener(|this, event, _, _| this.move_sidebar_gesture(event)))
            .relative()
            .when(!folders, |el| el.bg(Theme::global().HEADER_BG))
            .child(self.render_sidebar_roller(fullscreen, waiting_count, cx))
            .children(self.render_connection_notices())
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .relative()
                    .debug_selector(|| "sidebar-tab-body".into())
                    .when(self.sidebar_view == SidebarView::Files, |el| {
                        el.pr(px(crate::scrollbar::GUTTER))
                    })
                    .child(match self.sidebar_view {
                        SidebarView::Sessions => list.into_any_element(),
                        SidebarView::Learn => self.render_tutorial_guides(cx),
                        SidebarView::Files => self.render_files_sidebar(cx),
                        SidebarView::Theme => self.render_theme_settings(cx),
                        SidebarView::Settings => self.render_settings(cx),
                        SidebarView::Accounts => self.render_accounts(cx).unwrap_or_else(|| {
                            div()
                                .debug_selector(|| "accounts-empty".into())
                                .p_4()
                                .text_size(px(11.0))
                                .text_color(Theme::global().TEXT_DIM)
                                .child("No connected accounts")
                                .into_any_element()
                        }),
                    })
                    .when(
                        matches!(
                            self.sidebar_view,
                            SidebarView::Sessions | SidebarView::Files
                        ),
                        |el| el.child(self.render_sidebar_scrollbar(cx)),
                    ),
            )
            .children(self.render_sidebar_usage(cx))
            .into_any_element()
    }
}
