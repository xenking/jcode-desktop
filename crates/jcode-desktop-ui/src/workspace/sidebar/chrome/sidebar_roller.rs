//! A section menu for the top-left navigation, not the live sessions.
use super::*;
use crate::components::{IconButton, Tooltip};

const COUNT: usize = 13;
const STEP: f32 = 48.0;
const TABS: [(&str, &str, Option<SidebarView>); COUNT] = [
    ("sidebar-sessions-tab", "chat", Some(SidebarView::Sessions)),
    ("sidebar-learn-tab", "learn", Some(SidebarView::Learn)),
    ("sidebar-files-tab", "files", Some(SidebarView::Files)),
    (
        "sidebar-accounts-tab",
        "accounts",
        Some(SidebarView::Accounts),
    ),
    ("sidebar-theme-tab", "theme", Some(SidebarView::Theme)),
    (
        "sidebar-settings-tab",
        "settings",
        Some(SidebarView::Settings),
    ),
    ("sidebar-orchestration", "orchestration", None),
    ("sidebar-unfinished-work", "todos", None),
    ("open-todoist", "todoist", None),
    ("open-gmail", "email", None),
    ("sidebar-openrig", "OpenRig", None),
    ("sidebar-open-folder", "folder", None),
    ("sidebar-new-session", "+", None),
];

fn distance(index: usize, center: f32) -> f32 {
    (index as f32 - center + COUNT as f32 / 2.0).rem_euclid(COUNT as f32) - COUNT as f32 / 2.0
}

// Retain the internal name so workspace state wiring stays compatible.
#[derive(Default)]
pub(super) struct Roller {
    target: f32,
    remainder: f32,
    view: Option<SidebarView>,
    expanded: bool,
    trigger_focus: Option<gpui::FocusHandle>,
    menu_focus: Option<gpui::FocusHandle>,
    rows: Vec<gpui::FocusHandle>,
    blur: Option<gpui::Subscription>,
}

impl Roller {
    fn move_to(&mut self, target: f32) {
        self.target = target;
    }

    fn scroll(&mut self, delta: f32) {
        self.remainder -= delta;
        let steps = (self.remainder / STEP).trunc();
        self.remainder -= steps * STEP;
        if steps != 0.0 {
            self.move_to(self.target + steps.clamp(-(COUNT as f32), COUNT as f32));
        }
    }
}

impl Workspace {
    fn focus_sidebar_roller_row(
        &mut self,
        forward: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match crate::keyboard::row_peer(&self.sidebar_roller.rows, forward, window, cx) {
            Some(next) => window.focus(&next, cx),
            None => cx.propagate(),
        }
    }

    fn hover_sidebar_roller(
        &mut self,
        event: &gpui::MouseMoveEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A pointer move, not a repaint during startup/reload or a drag.
        if event.pressed_button.is_none() && !self.sidebar_roller.expanded {
            self.sidebar_roller.expanded = true;
            self.sidebar_roller.remainder = 0.0;
            cx.notify();
        }
    }

    fn scroll_sidebar_roller(
        &mut self,
        event: &gpui::ScrollEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // One wheel notch is one option. Precise touchpads accumulate smaller
        // movements instead of racing through the choices on every event.
        let delta = match event.delta {
            gpui::ScrollDelta::Lines(delta) => {
                let delta = if delta.x.abs() > delta.y.abs() {
                    delta.x
                } else {
                    delta.y
                };
                delta.signum() * STEP
            }
            gpui::ScrollDelta::Pixels(delta) => f32::from(if delta.x.abs() > delta.y.abs() {
                delta.x
            } else {
                delta.y
            }),
        };
        let previous = self.sidebar_roller.target;
        self.sidebar_roller.scroll(delta);
        if self.sidebar_roller.target != previous {
            self.preview_roller_tab();
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn preview_roller_tab(&mut self) {
        let index = self.sidebar_roller.target.rem_euclid(COUNT as f32) as usize;
        // Browsing pages is live, but passing an action must never launch it.
        if let Some(view) = TABS[index].2 {
            self.sidebar_view = view;
            self.sidebar_roller.view = Some(view);
        }
    }

    fn activate_roller_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.sidebar_roller.remainder = 0.0;
        self.sidebar_roller
            .move_to(self.sidebar_roller.target + distance(index, self.sidebar_roller.target));
        if let Some(view) = TABS[index].2 {
            self.sidebar_view = view;
            self.sidebar_roller.view = Some(view);
        } else {
            match index {
                6 => self.open_orchestration(&OpenOrchestration, window, cx),
                7 => self.new_unfinished_work(&NewUnfinishedWork, window, cx),
                8 => self.open_todoist(&OpenTodoist, window, cx),
                9 => self.open_gmail(&OpenGmail, window, cx),
                10 => self.open_openrig(&OpenOpenrig, window, cx),
                11 => self.open_folder(&OpenFolder, window, cx),
                12 => {
                    self.missed("new_panel", cx);
                    self.open_new_session(cx);
                }
                _ => unreachable!(),
            }
        }
        cx.notify();
    }

    pub(super) fn render_sidebar_roller(
        &mut self,
        fullscreen: bool,
        waiting_count: usize,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let trigger_focus = self
            .sidebar_roller
            .trigger_focus
            .get_or_insert_with(|| cx.focus_handle())
            .clone();
        self.sidebar_roller
            .menu_focus
            .get_or_insert_with(|| cx.focus_handle());
        if self.sidebar_roller.rows.is_empty() {
            self.sidebar_roller.rows = (0..COUNT).map(|_| cx.focus_handle()).collect();
        }
        // Restore from the existing sidebar view, including after a hot reload.
        // Scrolling previews pages live, but never launches an action.
        if self.sidebar_roller.view != Some(self.sidebar_view) {
            let index = TABS
                .iter()
                .position(|tab| tab.2 == Some(self.sidebar_view))
                .unwrap_or(0);
            let target = self.sidebar_roller.target + distance(index, self.sidebar_roller.target);
            self.sidebar_roller.move_to(target);
            self.sidebar_roller.view = Some(self.sidebar_view);
        }
        // Keep the existing scroll selection semantics, without projecting tabs
        // around a cylinder. The current page stays legible while browsing actions.
        let (id, label, _) = TABS
            .iter()
            .copied()
            .find(|tab| tab.2 == Some(self.sidebar_view))
            .unwrap_or(TABS[0]);
        let trigger =
            crate::keyboard::tracked_button(div().id("sidebar-section-trigger"), &trigger_focus)
                .debug_selector(|| "sidebar-section-trigger".into())
                .role(gpui::Role::Button)
                .aria_label(format!("Sidebar sections: {label}"))
                .relative()
                .children(crate::fixture_control_targets::marker(
                    || "sidebar-section-trigger".into(),
                    || None,
                ))
                .flex_none()
                .size(px(28.0))
                .rounded_full()
                .when(self.sidebar_roller.expanded, |el| {
                    el.bg(Theme::global().TOOL_BG)
                })
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                // Only this button owns section hover and wheel navigation.
                .occlude()
                .on_mouse_move(cx.listener(Self::hover_sidebar_roller))
                .on_scroll(cx.listener(Self::scroll_sidebar_roller))
                .hover(|el| el.bg(Theme::global().TOOL_BG))
                .tooltip(
                    Tooltip::text(format!(
                        "Sidebar sections · {label}. Click to open or scroll to switch sections."
                    ))
                    .builder(),
                )
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        window.prevent_default();
                        cx.stop_propagation();
                        this.sidebar_roller.expanded = true;
                        cx.notify();
                    }),
                )
                .on_click(cx.listener(|this, event, window, cx| {
                    if matches!(event, gpui::ClickEvent::Keyboard(_)) {
                        this.sidebar_roller.expanded = true;
                        let scope = this.sidebar_roller.menu_focus.as_ref().unwrap();
                        this.sidebar_roller.blur =
                            Some(cx.on_focus_out(scope, window, |this, _, _, cx| {
                                this.sidebar_roller.blur = None;
                                if this.sidebar_roller.expanded {
                                    this.sidebar_roller.expanded = false;
                                    cx.notify();
                                }
                            }));
                        let index = TABS
                            .iter()
                            .position(|tab| tab.2 == Some(this.sidebar_view))
                            .unwrap_or(0);
                        window.focus(&this.sidebar_roller.rows[index], cx);
                        cx.stop_propagation();
                        cx.notify();
                    }
                }))
                .child(
                    div().debug_selector(move || id.into()).child(
                        gpui::svg()
                            .data(
                                include_bytes!("../../../../../../assets/icons/sections.svg")
                                    .as_slice(),
                            )
                            .size(px(16.0))
                            .text_color(Theme::global().TEXT_DIM),
                    ),
                );
        let (grouping_icon, grouping_label, next) = match self.sidebar_grouping {
            crate::config::SidebarGrouping::ByProject => (
                super::sidebar_atoms::FOLDER_ICON,
                "Grouped by project. Switch to one list",
                crate::config::SidebarGrouping::OneList,
            ),
            crate::config::SidebarGrouping::OneList => (
                include_bytes!("../../../../../../assets/icons/list.svg").as_slice(),
                "One list. Group by project",
                crate::config::SidebarGrouping::ByProject,
            ),
        };
        let grouping = IconButton::new("sidebar-grouping", grouping_label)
            .icon(grouping_icon, 16.0)
            .tooltip(Tooltip::text(grouping_label))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.sidebar_grouping = next;
                if let Err(error) = crate::config::persist_sidebar_grouping(next) {
                    eprintln!("failed to persist sidebar grouping: {error}");
                }
                cx.notify();
            }));
        let waiting = self.sidebar_waiting_on_me;
        let waiting_label = if waiting {
            "Show all sessions"
        } else {
            "Show sessions waiting on you"
        };
        let waiting_button = IconButton::new("sidebar-waiting-on-me", waiting_label)
            .relative()
            .tooltip(Tooltip::text(waiting_label))
            .children(crate::fixture_control_targets::marker(
                || "sidebar-waiting-on-me".into(), || None,
            ))
            .child(gpui::svg()
                .data(br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M4 5h16l-6.5 8v4.5l-3 1.5v-6z" fill="none" stroke="black" stroke-width="1.7" stroke-linejoin="round"/></svg>"#.as_slice())
                .size(px(16.0))
                .text_color(if waiting { Theme::global().ACCENT } else { Theme::global().TEXT_DIM }))
            .when(waiting, |el| el.bg(Theme::global().ACCENT_DIM))
            .when(!waiting && waiting_count > 0, |el| el.child(
                div().absolute().right(px(-1.0)).top(px(-1.0)).px_0p5().rounded_full()
                    .bg(Theme::global().PANEL_BG).text_color(Theme::global().TEXT)
                    .text_size(px(8.0)).line_height(px(10.0))
                    .child(if waiting_count >= 10 { "9+".into() } else { waiting_count.to_string() }),
            ))
            .on_click(cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                this.sidebar_waiting_on_me = !this.sidebar_waiting_on_me;
                if !cfg!(test)
                    && let Err(error) = crate::config::persist_sidebar_waiting_on_me(this.sidebar_waiting_on_me)
                {
                    eprintln!("failed to persist sidebar attention filter: {error}");
                }
                cx.notify();
            }));
        let toggle = IconButton::new("workspace-sidebar-toggle", "Hide sidebar")
            .icon(super::sidebar_atoms::HIDE_SIDEBAR_ICON, 16.0)
            .tooltip(Tooltip::text("Hide sidebar").key_hint("Ctrl+B"))
            .on_click(cx.listener(|this, _, window, cx| {
                cx.stop_propagation();
                this.sidebar_roller.expanded = false;
                if this.compact_sidebar_open {
                    this.compact_sidebar_open = false;
                    this.focus_pending = true;
                    cx.notify();
                } else {
                    this.toggle_sidebar(&ToggleSidebar, window, cx);
                }
            }));
        div()
            .relative()
            .flex_none()
            .when(self.compact_sidebar_open, |el| {
                el.pt(px(sidebar_traffic_light_inset(fullscreen)))
            })
            .child(
                div()
                    .debug_selector(|| "sidebar-navigation-tabs".into())
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_3()
                    .py_0p5()
                    .child(grouping.mr_auto().relative().children(
                        crate::fixture_control_targets::marker(
                            || "sidebar-grouping".into(),
                            || None,
                        ),
                    ))
                    .child(self.render_sidebar_search_icon(cx))
                    .child(trigger)
                    .child(waiting_button)
                    .child(toggle),
            )
            .when(self.sidebar_roller.expanded, |el| {
                // Deferred paint keeps the pop-out above the sidebar body
                // without moving it or changing the workspace's geometry.
                el.child(gpui::deferred(self.render_roller_popout(fullscreen, cx)))
            })
            .into_any_element()
    }

    fn render_roller_popout(&self, _fullscreen: bool, cx: &mut Context<Self>) -> gpui::AnyElement {
        let mut pages = div().flex().flex_col().gap_1();
        for pair in (0..6).collect::<Vec<_>>().chunks(2) {
            let mut row = div().flex().gap_1();
            for &index in pair {
                let (id, label, view) = TABS[index];
                let selected = view == Some(self.sidebar_view);
                row = row.child(
                    crate::keyboard::tracked_button(
                        div().id(format!("{id}-expanded")),
                        &self.sidebar_roller.rows[index],
                    )
                    .debug_selector(move || format!("{id}-expanded"))
                    .relative()
                    .children(crate::fixture_control_targets::marker(
                        || format!("{id}-expanded"),
                        || None,
                    ))
                    .flex_1()
                    .min_w_0()
                    .h(px(32.0))
                    .px_2()
                    .rounded_full()
                    .flex()
                    .items_center()
                    .gap_2()
                    .cursor_pointer()
                    .bg(if selected {
                        Theme::global().ACCENT_DIM
                    } else {
                        Theme::global().PANEL_BG
                    })
                    .text_color(if selected {
                        Theme::global().TEXT
                    } else {
                        Theme::global().TEXT_DIM
                    })
                    .hover(|el| {
                        el.bg(Theme::global().HEADER_BG)
                            .text_color(Theme::global().TEXT)
                    })
                    .child(label)
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(move |this, _, window, cx| {
                            window.prevent_default();
                            cx.stop_propagation();
                            this.activate_roller_tab(index, window, cx);
                        }),
                    )
                    .on_click(cx.listener(move |this, event, window, cx| {
                        if matches!(event, gpui::ClickEvent::Keyboard(_)) {
                            this.activate_roller_tab(index, window, cx);
                            this.sidebar_roller.expanded = false;
                            window.focus(this.sidebar_roller.trigger_focus.as_ref().unwrap(), cx);
                            cx.stop_propagation();
                            cx.notify();
                        }
                    })),
                );
            }
            pages = pages.child(row);
        }
        let target = self.sidebar_roller.target.rem_euclid(COUNT as f32) as usize;
        let mut actions = div().flex().flex_wrap().gap_1();
        for (index, &(id, label, _)) in TABS.iter().enumerate().skip(6) {
            actions = actions.child(
                crate::keyboard::tracked_button(
                    div().id(format!("{id}-expanded")),
                    &self.sidebar_roller.rows[index],
                )
                .debug_selector(move || format!("{id}-expanded"))
                .px_2()
                .py_1()
                .rounded_full()
                .cursor_pointer()
                .text_color(Theme::global().TEXT_DIM)
                .when(index == target, |el| el.bg(Theme::global().ACCENT_DIM))
                .hover(|el| {
                    el.bg(Theme::global().HEADER_BG)
                        .text_color(Theme::global().TEXT)
                })
                .child(if label == "+" { "new chat" } else { label })
                // Fire on click, not mouse-down: the pop-out sits over the
                // canvas, and closing it mid-press would hand the mouse-up
                // to the panel underneath, refocusing it.
                .on_mouse_down(gpui::MouseButton::Left, |_, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.sidebar_roller.expanded = false;
                    this.activate_roller_tab(index, window, cx);
                })),
            );
        }
        div()
            .id("sidebar-roller-popout")
            .debug_selector(|| "sidebar-roller-popout".into())
            .absolute()
            .top_0()
            .left_0()
            .w(px(SIDEBAR_WIDTH * 2.0))
            // Open beside the sidebar, not over it, so scrolling through pages
            // previews each one live in the sidebar itself. The hover area
            // spans the header column too, so crossing from the control to an
            // option never dismisses the pop-out. That strip is transparent, so
            // the sidebar stays visible while the menu is open.
            .pl(px(if self.compact_sidebar_open {
                SIDEBAR_WIDTH
            } else {
                self.sidebar_custom_width
            } + 4.0))
            .pt(px(6.0))
            .pr_2()
            .pb_2()
            // The transparent bridge must not occlude the sidebar controls below it.
            .on_hover(cx.listener(|this, hovered: &bool, window, cx| {
                if !*hovered
                    && this.sidebar_roller.expanded
                    && !this
                        .sidebar_roller
                        .menu_focus
                        .as_ref()
                        .unwrap()
                        .contains_focused(window, cx)
                {
                    this.sidebar_roller.expanded = false;
                    this.sidebar_roller.remainder = 0.0;
                    cx.notify();
                }
            }))
            .on_scroll(cx.listener(Self::scroll_sidebar_roller))
            .child(
                div()
                    .debug_selector(|| "sidebar-section-menu".into())
                    .track_focus(self.sidebar_roller.menu_focus.as_ref().unwrap())
                    .key_context(crate::menu::CONTEXT)
                    .on_action(cx.listener(|this, _: &crate::menu::Cancel, window, cx| {
                        this.sidebar_roller.expanded = false;
                        window.focus(this.sidebar_roller.trigger_focus.as_ref().unwrap(), cx);
                        cx.notify();
                    }))
                    .on_action(
                        cx.listener(|this, _: &crate::menu::SelectNext, window, cx| {
                            this.focus_sidebar_roller_row(true, window, cx);
                        }),
                    )
                    .on_action(
                        cx.listener(|this, _: &crate::menu::SelectPrevious, window, cx| {
                            this.focus_sidebar_roller_row(false, window, cx);
                        }),
                    )
                    .on_mouse_down(gpui::MouseButton::Left, |_, window, cx| {
                        window.prevent_default();
                        cx.stop_propagation();
                    })
                    .on_mouse_up(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .p_2()
                    .rounded_xl()
                    .border_1()
                    .border_color(Theme::global().PANEL_BORDER)
                    .shadow_lg()
                    .bg(Theme::global().popover_background())
                    .text_color(Theme::global().TEXT)
                    .text_size(px(12.0))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .h(px(28.0))
                            .flex()
                            .items_center()
                            .justify_between()
                            .child("Sidebar")
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .text_color(Theme::global().TEXT_DIM)
                                    .child("Scroll to switch"),
                            ),
                    )
                    .child(pages)
                    .child(
                        div()
                            .border_t_1()
                            .border_color(Theme::global().PANEL_BORDER)
                            .pt_2()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_size(px(9.0))
                                    .text_color(Theme::global().TEXT_FAINT)
                                    .child("Actions · click to open"),
                            )
                            .child(actions),
                    ),
            )
            .into_any_element()
    }
}

/// macOS traffic lights float over the top of the sidebar unless fullscreen.
pub(super) fn sidebar_traffic_light_inset(fullscreen: bool) -> f32 {
    if cfg!(target_os = "macos") && !fullscreen {
        28.0
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn keyboard_opens_sections_and_escape_returns_to_trigger(cx: &mut gpui::TestAppContext) {
        cx.update(crate::bind_workspace_keys);
        let (workspace, vcx) =
            cx.add_window_view(|_, cx| Workspace::for_test(learning::Coach::new(), cx));
        vcx.run_until_parked();
        let trigger =
            workspace.read_with(vcx, |w, _| w.sidebar_roller.trigger_focus.clone().unwrap());
        vcx.update(|window, cx| {
            let root = workspace.read(cx).focus_handle.clone();
            window.focus(&root, cx);
        });
        let tab_to_trigger = |vcx: &mut gpui::VisualTestContext| {
            (0..40).any(|_| {
                vcx.simulate_keystrokes("tab");
                vcx.update(|window, _| trigger.is_focused(window))
            })
        };
        assert!(
            tab_to_trigger(vcx),
            "Tab reaches the sidebar section trigger"
        );
        let keystroke = gpui::Keystroke::parse("space").unwrap();
        vcx.simulate_event(gpui::KeyDownEvent {
            keystroke: keystroke.clone(),
            is_held: false,
            prefer_character_input: false,
        });
        vcx.simulate_event(gpui::KeyUpEvent { keystroke });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("sidebar-section-menu").is_some());
        vcx.simulate_keystrokes("down");
        let next = workspace.read_with(vcx, |w, _| w.sidebar_roller.rows[1].clone());
        assert!(vcx.update(|window, _| next.is_focused(window)));
        vcx.simulate_keystrokes("escape");
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("sidebar-section-menu").is_none());
        assert!(vcx.update(|window, _| trigger.is_focused(window)));
    }

    #[gpui::test]
    fn hide_button_only_toggles_sidebar(cx: &mut gpui::TestAppContext) {
        let (workspace, vcx) =
            cx.add_window_view(|_, cx| Workspace::for_test(learning::Coach::new(), cx));
        vcx.run_until_parked();
        let toggle = vcx.debug_bounds("workspace-sidebar-toggle").unwrap();
        let menu = vcx.debug_bounds("sidebar-section-trigger").unwrap();
        let row = vcx.debug_bounds("sidebar-navigation-tabs").unwrap();
        let grouping = vcx.debug_bounds("sidebar-grouping").unwrap();
        let search = vcx.debug_bounds("sidebar-search-icon").unwrap();
        let waiting = vcx.debug_bounds("sidebar-waiting-on-me").unwrap();
        assert!(grouping.right() <= search.left());
        assert!(search.right() <= menu.left());
        assert!(menu.right() <= waiting.left());
        assert!(waiting.right() <= toggle.left(), "hide sits rightmost");
        for button in [grouping, search, menu, waiting, toggle] {
            assert_eq!(button.center().y, row.center().y);
        }
        assert!(vcx.debug_bounds("default-directory-button").is_none());
        vcx.update(|window, cx| window.simulate_mouse_move(toggle.center(), cx));
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("sidebar-roller-popout").is_none());
        vcx.simulate_click(toggle.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        assert!(!workspace.read_with(vcx, |w, _| w.show_sidebar));
        assert!(vcx.debug_bounds("sidebar-roller-popout").is_none());
        let reopen = vcx.debug_bounds("compact-sidebar-toggle").unwrap();
        let workspace_one = vcx.debug_bounds("workspace-tab-group-label-0").unwrap();
        assert!(reopen.right() <= workspace_one.left());
        assert_eq!(reopen.center().y, workspace_one.center().y);
        vcx.simulate_click(reopen.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("workspace-sidebar-toggle").is_some());
        assert!(vcx.debug_bounds("sidebar-roller-popout").is_none());
    }

    #[gpui::test]
    fn roller_popout_scrolls_live_and_leaves_layout_focus_and_actions_alone(
        cx: &mut gpui::TestAppContext,
    ) {
        let (bridge, commands) = harness::spawn_recording();
        let (workspace, vcx) = cx.add_window_view(move |_, cx| {
            let mut w = Workspace::for_test(learning::Coach::new(), cx);
            w.bridge = bridge;
            w.push_test_panel("Keep this chat", cx);
            w
        });
        vcx.run_until_parked();
        let canvas = vcx.debug_bounds("workspace-canvas").unwrap();
        let body = vcx.debug_bounds("sidebar-tab-body").unwrap();
        let bar = vcx.debug_bounds("sidebar-navigation-tabs").unwrap();
        assert_eq!(bar.bottom(), body.top());
        let header = vcx.debug_bounds("sidebar-section-trigger").unwrap();
        vcx.update(|window, cx| window.simulate_mouse_move(header.center(), cx));
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("sidebar-roller-popout").is_some());
        let option = vcx.debug_bounds("sidebar-files-tab-expanded").unwrap();
        vcx.update(|window, cx| window.simulate_mouse_move(option.center(), cx));
        vcx.run_until_parked();
        assert!(
            vcx.debug_bounds("sidebar-roller-popout").is_some(),
            "no gap when entering options"
        );
        let pages = [
            SidebarView::Learn,
            SidebarView::Files,
            SidebarView::Accounts,
            SidebarView::Theme,
            SidebarView::Settings,
        ];
        for expected in pages
            .into_iter()
            .chain(std::iter::repeat_n(SidebarView::Settings, 7))
            .chain([SidebarView::Sessions])
        {
            vcx.simulate_event(gpui::ScrollEvent {
                source: gpui::ScrollSource::Pointer,
                position: option.center(),
                delta: gpui::ScrollDelta::Lines(gpui::point(0.0, -1.0)),
                modifiers: gpui::Modifiers::default(),
                touch_phase: gpui::TouchPhase::Moved,
            });
            vcx.run_until_parked();
            workspace.read_with(vcx, |w, _| {
                assert_eq!(w.sidebar_view, expected);
                assert_eq!(w.slots.len(), 1);
                assert_eq!(w.active, 0);
                assert_eq!(w.active_row, 0);
            });
            assert_eq!(vcx.debug_bounds("workspace-canvas").unwrap(), canvas);
            let current_body = vcx.debug_bounds("sidebar-tab-body").unwrap();
            assert_eq!(current_body, body);
            assert_eq!(vcx.debug_bounds("sidebar-navigation-tabs"), Some(bar));
            // One unified sidebar: no Swarm/Worktrees mode switch in any view.
            assert!(vcx.debug_bounds("sidebar-workflow-switch").is_none());
            assert!(
                commands.try_recv().is_err(),
                "wheel must never dispatch an action"
            );
        }
        let theme = vcx.debug_bounds("sidebar-theme-tab-expanded").unwrap();
        vcx.simulate_click(theme.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("theme-settings").is_some());
        vcx.update(|window, cx| window.simulate_mouse_move(canvas.center(), cx));
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("sidebar-roller-popout").is_none());
        assert!(
            vcx.debug_bounds("theme-settings").is_some(),
            "leaving keeps the live selection"
        );
    }

    #[gpui::test]
    fn section_trigger_stays_visible_above_menu_and_hover_reveals_all_options(
        cx: &mut gpui::TestAppContext,
    ) {
        let (_, vcx) = cx.add_window_view(|_, cx| Workspace::for_test(learning::Coach::new(), cx));
        vcx.run_until_parked();
        let trigger = vcx.debug_bounds("sidebar-section-trigger").unwrap();
        let label = vcx.debug_bounds("sidebar-sessions-tab").unwrap();
        let header = vcx.debug_bounds("sidebar-navigation-tabs").unwrap();
        assert_eq!(trigger.size.width, px(28.0));
        assert_eq!(trigger.size.height, px(28.0));
        assert!(trigger.size.width < header.size.width / 2.0);
        assert!(label.left() >= trigger.left());
        assert_eq!(
            label.center().x,
            trigger.center().x,
            "menu icon is centered in its compact trigger"
        );
        assert!(label.right() <= trigger.right());
        assert!(vcx.debug_bounds("sidebar-section-chevron").is_none());
        assert!(vcx.debug_bounds("sidebar-learn-tab").is_none());
        assert!(vcx.debug_bounds("sidebar-roller-previous").is_none());
        assert!(vcx.debug_bounds("sidebar-roller-next").is_none());
        vcx.update(|window, cx| window.simulate_mouse_move(trigger.center(), cx));
        vcx.run_until_parked();
        assert_eq!(
            vcx.debug_bounds("sidebar-section-trigger").unwrap(),
            trigger
        );
        assert_eq!(
            vcx.debug_bounds("sidebar-sessions-tab").unwrap().center().x,
            trigger.center().x
        );
        let menu = vcx.debug_bounds("sidebar-section-menu").unwrap();
        let sidebar = vcx.debug_bounds("sidebar").unwrap();
        assert!(
            menu.left() >= trigger.right() && menu.left() >= sidebar.right(),
            "menu opens beside the sidebar instead of covering it"
        );
        for (id, _, _) in TABS {
            assert!(
                vcx.debug_bounds(Box::leak(format!("{id}-expanded").into_boxed_str()))
                    .is_some()
            );
        }
    }

    #[gpui::test]
    fn section_menu_restores_selected_page_without_scheduling_motion(
        cx: &mut gpui::TestAppContext,
    ) {
        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            let mut w = Workspace::for_test(learning::Coach::new(), cx);
            w.sidebar_view = SidebarView::Settings;
            w
        });
        vcx.run_until_parked();
        let snapshot = workspace.update_in(vcx, |w, window, cx| {
            w.sidebar_roller.move_to(6.0);
            assert!(!w.animation_active());
            w.show_sidebar = false;
            assert!(!w.animation_active());
            w.show_sidebar = true;
            w.layout_mode = crate::config::LayoutMode::Normal;
            assert!(!w.animation_active());
            w.layout_mode = crate::config::LayoutMode::FolderTabs;
            w.snapshot(window, cx).unwrap()
        });
        workspace.update(vcx, |w, cx| {
            w.sidebar_roller = Roller::default();
            w.apply_snapshot(snapshot, cx);
            cx.notify();
        });
        vcx.run_until_parked();
        let restored = vcx.debug_bounds("sidebar-settings-tab").unwrap();
        let trigger = vcx.debug_bounds("sidebar-section-trigger").unwrap();
        assert!(restored.left() >= trigger.left() && restored.right() <= trigger.right());
        workspace.read_with(vcx, |w, _| {
            assert_eq!(w.sidebar_view, SidebarView::Settings);
            assert_eq!(w.sidebar_roller.target, 5.0);
        });
    }

    #[gpui::test]
    fn roller_scrolls_pages_live_without_launching_actions_and_clicks_each_page(
        cx: &mut gpui::TestAppContext,
    ) {
        let (workspace, vcx) =
            cx.add_window_view(|_, cx| Workspace::for_test(learning::Coach::new(), cx));
        vcx.run_until_parked();
        let tabs = vcx.debug_bounds("sidebar-section-trigger").unwrap();
        for (dx, dy, expected) in [
            (-48.0, 0.0, SidebarView::Learn),
            (0.0, -96.0, SidebarView::Accounts),
            (-480.0, -1.0, SidebarView::Sessions),
            (48.0, 1.0, SidebarView::Sessions),
            (0.0, 576.0, SidebarView::Sessions),
        ] {
            vcx.simulate_event(gpui::ScrollEvent {
                source: gpui::ScrollSource::Pointer,
                position: tabs.center(),
                delta: gpui::ScrollDelta::Pixels(gpui::point(px(dx), px(dy))),
                modifiers: gpui::Modifiers::default(),
                touch_phase: gpui::TouchPhase::Moved,
            });
            workspace.update(vcx, |w, cx| {
                assert_eq!(w.sidebar_view, expected);
                assert!(
                    w.slots.is_empty(),
                    "rolling over actions must not open a panel"
                );
                cx.notify();
            });
            vcx.run_until_parked();
        }
        vcx.update(|window, cx| window.simulate_mouse_move(tabs.center(), cx));
        vcx.run_until_parked();
        for (selector, _, view) in TABS.iter().take(6) {
            let selector = Box::leak(format!("{selector}-expanded").into_boxed_str());
            let tab = vcx.debug_bounds(selector).unwrap();
            vcx.simulate_click(tab.center(), gpui::Modifiers::default());
            vcx.run_until_parked();
            workspace.read_with(vcx, |w, _| assert_eq!(Some(w.sidebar_view), *view));
        }
    }

    #[gpui::test]
    fn roller_folder_and_new_session_clicks_preserve_their_action_contracts(
        cx: &mut gpui::TestAppContext,
    ) {
        let (bridge, commands) = harness::spawn_recording();
        let (workspace, vcx) = cx.add_window_view(move |_, cx| {
            let mut w = Workspace::for_test(learning::Coach::new(), cx);
            w.bridge = bridge;
            w
        });
        vcx.run_until_parked();
        let header = vcx.debug_bounds("sidebar-section-trigger").unwrap();
        vcx.update(|window, cx| window.simulate_mouse_move(header.center(), cx));
        vcx.run_until_parked();
        assert!(
            commands.try_recv().is_err(),
            "browsing must not create a session"
        );
        let folder = vcx.debug_bounds("sidebar-open-folder-expanded").unwrap();
        vcx.simulate_click(folder.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("folder-picker-overlay").is_some());
        assert!(
            !vcx.did_prompt_for_paths(),
            "folder action stays in the app"
        );
        let cancel = vcx.debug_bounds("folder-picker-cancel").unwrap();
        vcx.simulate_click(cancel.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("folder-picker-overlay").is_none());
        assert!(commands.try_recv().is_err());
        vcx.update(|window, cx| window.simulate_mouse_move(header.center(), cx));
        vcx.run_until_parked();
        let new = vcx.debug_bounds("sidebar-new-session-expanded").unwrap();
        vcx.simulate_click(new.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        assert!(
            commands.try_recv().is_err(),
            "a new panel creates nothing yet"
        );
        workspace.update(vcx, |w, cx| w.request_deferred_sessions(cx));
        let Ok(Command::CreateSession {
            request_id: Some(request_id),
            ..
        }) = commands.try_recv()
        else {
            panic!("new local sessions must correlate their immediately opened draft");
        };
        assert!(crate::panel::Panel::is_pending_session_id(&request_id));
        assert!(workspace.read_with(vcx, |w, cx| {
            w.test_panel(0)
                .is_some_and(|panel| panel.read(cx).session_id == request_id)
        }));
        assert!(
            commands.try_recv().is_err(),
            "one click emits exactly one command"
        );
    }

    #[test]
    fn roller_wraps_and_accumulates_small_scrolls_without_activating() {
        let mut roller = Roller::default();
        roller.scroll(-20.0);
        roller.scroll(-20.0);
        assert_eq!(roller.target, 0.0);
        roller.scroll(-8.0);
        assert_eq!(roller.target, 1.0);
        roller.scroll(96.0);
        assert_eq!(roller.target, -1.0);
        assert_eq!(distance(COUNT - 1, roller.target), 0.0);
        assert_eq!(distance(0, (COUNT - 1) as f32), 1.0);
        assert_eq!(roller.view, None);
    }
}
