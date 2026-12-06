//! Project and git branch popover anchored to the composer's bottom-left button.
//!
//! Fetches the working directory's current branch and HEAD commit summary off
//! the UI thread, caches it per `working_dir`, and offers quick actions:
//! `View Files`, `Copy path`, `Copy branch`, and `Switch folder`.

use std::process::Stdio;

use gpui::{Anchor, Context, FocusHandle, KeyDownEvent, Window, div, px, svg};

use super::*;
use crate::components::styles::{IconSize, TextSize};
use crate::components::{
    Divider, KeybindingBadge, ListHeader, ListItem, Popover, anchored_popover,
};

pub(super) const FOLDER_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M3 7V5a1 1 0 0 1 1-1h5l2 3h9a1 1 0 0 1 1 1v11a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1V7Zm0 3h18" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round"/></svg>"#;
pub(super) const BRANCH_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><g fill="none" stroke="currentColor" stroke-width="1.7"><circle cx="6" cy="5" r="2.5"/><circle cx="18" cy="5" r="2.5"/><circle cx="6" cy="19" r="2.5"/><path d="M6 7.5v9M18 7.5c0 6-12 2-12 8"/></g></svg>"#;
const FILES_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M14 3H7a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8Zm0 0v5h5" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round" stroke-linecap="round"/></svg>"#;
const COPY_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><rect x="9" y="9" width="11" height="11" rx="2" fill="none" stroke="currentColor" stroke-width="1.7"/><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round"/></svg>"#;

/// Summary of the working directory's git `HEAD`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct GitHeadInfo {
    pub branch: Option<String>,
    pub short_sha: Option<String>,
    pub author: Option<String>,
    pub relative_time: Option<String>,
}

impl GitHeadInfo {
    /// Compact metadata line: `<sha> · <author> · <relative_time>`.
    pub(super) fn commit_summary(&self) -> Option<String> {
        let mut parts = Vec::with_capacity(3);
        if let Some(sha) = self.short_sha.as_deref().filter(|s| !s.is_empty()) {
            parts.push(sha);
        }
        if let Some(author) = self.author.as_deref().filter(|s| !s.is_empty()) {
            parts.push(author);
        }
        if let Some(rel) = self.relative_time.as_deref().filter(|s| !s.is_empty()) {
            parts.push(rel);
        }
        (!parts.is_empty()).then(|| parts.join(" · "))
    }
}

/// Per-panel state for the Project/Branch popover and cached git metadata.
pub(super) struct BranchPopoverState {
    pub open: bool,
    pub focus_handle: FocusHandle,
    pub trigger_focus: FocusHandle,
    loaded_dir: Option<String>,
    pub head: Option<GitHeadInfo>,
    refresh_task: Option<gpui::Task<()>>,
}

impl BranchPopoverState {
    pub(super) fn new(cx: &mut Context<Panel>) -> Self {
        Self {
            open: false,
            focus_handle: cx.focus_handle(),
            trigger_focus: cx.focus_handle().tab_stop(true),
            loaded_dir: None,
            head: None,
            refresh_task: None,
        }
    }
}

/// Parse the outputs of `git rev-parse --abbrev-ref HEAD` and
/// `git log -1 --format=%h%x1f%an%x1f%ar`.
pub(super) fn parse_git_head_output(branch_out: &str, log_out: &str) -> Option<GitHeadInfo> {
    let raw_branch = branch_out.trim();
    let mut log_fields = log_out.trim().split('\x1f');
    let short_sha = log_fields
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let author = log_fields
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let relative_time = log_fields
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    let branch = if raw_branch.is_empty() {
        None
    } else if raw_branch == "HEAD" {
        // Detached HEAD: show short SHA when available, else "HEAD".
        short_sha.clone().or_else(|| Some("HEAD".to_owned()))
    } else {
        Some(raw_branch.to_owned())
    };

    if branch.is_none() && short_sha.is_none() {
        return None;
    }

    Some(GitHeadInfo {
        branch,
        short_sha,
        author,
        relative_time,
    })
}

fn fetch_git_head_info(dir: &str) -> Option<GitHeadInfo> {
    let branch_out = std::process::Command::new("git")
        .args(["-C", dir, "rev-parse", "--abbrev-ref", "HEAD"])
        .stdin(Stdio::null())
        .output()
        .ok()
        .filter(|out| out.status.success())
        .map(|out| String::from_utf8_lossy(&out.stdout).into_owned())
        .unwrap_or_default();

    let log_out = std::process::Command::new("git")
        .args(["-C", dir, "log", "-1", "--format=%h%x1f%an%x1f%ar"])
        .stdin(Stdio::null())
        .output()
        .ok()
        .filter(|out| out.status.success())
        .map(|out| String::from_utf8_lossy(&out.stdout).into_owned())
        .unwrap_or_default();

    parse_git_head_output(&branch_out, &log_out)
}

impl Panel {
    /// Current git branch label for the composer's bottom-left project button.
    pub(super) fn composer_git_branch(&self) -> Option<&str> {
        self.branch_popover
            .head
            .as_ref()
            .and_then(|head| head.branch.as_deref())
    }

    /// Ensure cached git HEAD metadata matches `self.working_dir`. Never runs
    /// blocking I/O on the UI thread.
    pub(super) fn ensure_branch_info(&mut self, cx: &mut Context<Self>) {
        let dir = self
            .working_dir
            .as_deref()
            .filter(|dir| {
                !dir.is_empty()
                    && self.preview_state.is_none()
                    && !crate::harness::is_remote_session(&self.session_id)
                    && !crate::config::display().screenshot_mode
            })
            .map(str::to_owned);
        if self.branch_popover.loaded_dir == dir {
            return;
        }
        self.branch_popover.loaded_dir = dir.clone();
        self.branch_popover.head = None;
        self.branch_popover.refresh_task = None;
        if let Some(dir) = dir {
            self.spawn_branch_refresh(dir, cx);
        }
    }

    fn spawn_branch_refresh(&mut self, dir: String, cx: &mut Context<Self>) {
        let dir_for_check = dir.clone();
        self.branch_popover.refresh_task = Some(cx.spawn(async move |panel, cx| {
            let info = cx
                .background_executor()
                .spawn(async move { fetch_git_head_info(&dir) })
                .await;
            let _ = panel.update(cx, |panel, cx| {
                if panel.working_dir.as_deref() == Some(dir_for_check.as_str())
                    && panel.branch_popover.head != info
                {
                    panel.branch_popover.head = info;
                    cx.notify();
                }
            });
        }));
    }

    /// Toggle the Project/Branch popover anchored to the composer bottom-left button.
    pub(super) fn toggle_branch_popover(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.branch_popover.open {
            self.close_branch_popover(true, window, cx);
            return;
        }
        self.picker_search = None;
        self.model_picker_open = false;
        self.effort_menu = None;
        self.swarm_list_open = false;
        self.routing_popover = None;
        self.recovery_picker_open = false;
        self.login = None;
        self.branch_popover.open = true;
        self.composer_popover_trigger = Some(self.branch_popover.trigger_focus.clone());

        if let Some(dir) = self
            .working_dir
            .as_deref()
            .filter(|dir| {
                !dir.is_empty()
                    && self.preview_state.is_none()
                    && !crate::harness::is_remote_session(&self.session_id)
                    && !crate::config::display().screenshot_mode
            })
            .map(str::to_owned)
        {
            self.branch_popover.loaded_dir = Some(dir.clone());
            self.spawn_branch_refresh(dir, cx);
        }

        let focus = self.branch_popover.focus_handle.clone();
        window.focus(&focus, cx);
        cx.notify();
    }

    pub(super) fn close_branch_popover(
        &mut self,
        restore_focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.branch_popover.open {
            return;
        }
        self.branch_popover.open = false;
        let trigger = self.composer_popover_trigger.take();
        if restore_focus {
            if let Some(trigger) = trigger {
                window.focus(&trigger, cx);
            } else {
                self.focus_input(window, cx);
            }
        }
        cx.notify();
    }

    /// Render the anchored Project/Branch popover when open.
    pub(super) fn render_branch_popover(
        &self,
        can_switch_location: bool,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        if !self.branch_popover.open {
            return None;
        }
        let theme = Theme::global();
        let working_dir = self
            .working_dir
            .as_deref()
            .filter(|dir| !dir.is_empty())
            .map(str::to_owned);
        let head = self.branch_popover.head.as_ref();
        let branch_name = head.and_then(|h| h.branch.as_deref()).map(str::to_owned);
        let commit_summary = head.and_then(GitHeadInfo::commit_summary);
        let files_shortcut = if cfg!(target_os = "macos") {
            "⌘⇧E"
        } else {
            "Super+Shift+E"
        };

        let mut popover = Popover::new()
            .min_w(px(250.0))
            .max_w(px(340.0))
            .p(px(4.0))
            .gap(px(2.0));

        // Current branch / repository header row
        popover = popover.child(ListHeader::new("Workspace"));
        let mut branch_block = div()
            .debug_selector(|| "branch-popover-head".into())
            .w_full()
            .px(px(8.0))
            .py(px(5.0))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .min_w_0()
                    .child(
                        svg()
                            .data(if branch_name.is_some() {
                                BRANCH_ICON
                            } else {
                                FOLDER_ICON
                            })
                            .size(IconSize::Small.px())
                            .flex_none()
                            .text_color(if branch_name.is_some() {
                                theme.ACCENT
                            } else {
                                theme.TEXT_DIM
                            }),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(TextSize::Default.px())
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(theme.TEXT)
                            .child(
                                branch_name
                                    .clone()
                                    .or_else(|| {
                                        working_dir.as_deref().map(location_label)
                                    })
                                    .unwrap_or_else(|| "No folder selected".to_owned()),
                            ),
                    ),
            );
        if let Some(summary) = commit_summary {
            branch_block = branch_block.child(
                div()
                    .pl(px(20.0))
                    .min_w_0()
                    .truncate()
                    .font_family(theme.FONT_MONO)
                    .text_size(TextSize::XSmall.px())
                    .text_color(theme.TEXT_DIM)
                    .child(summary),
            );
        } else if let Some(dir) = working_dir.as_deref() {
            branch_block = branch_block.child(
                div()
                    .pl(px(20.0))
                    .min_w_0()
                    .truncate()
                    .font_family(theme.FONT_MONO)
                    .text_size(TextSize::XSmall.px())
                    .text_color(theme.TEXT_DIM)
                    .child(dir.to_owned()),
            );
        }
        popover = popover.child(branch_block);
        popover = popover.child(div().py(px(3.0)).child(Divider::horizontal()));

        // View Files action
        popover = popover.child(
            ListItem::new("branch-popover-view-files")
                .start_slot(
                    svg()
                        .data(FILES_ICON)
                        .size(IconSize::Small.px())
                        .flex_none()
                        .text_color(theme.TEXT_DIM),
                )
                .end_slot(KeybindingBadge::new(files_shortcut))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.close_branch_popover(false, window, cx);
                    window.dispatch_action(Box::new(crate::ui_actions::ToggleFilesPanel), cx);
                    cx.stop_propagation();
                }))
                .child(
                    div()
                        .debug_selector(|| "branch-popover-view-files".into())
                        .child("View Files"),
                ),
        );

        // Copy path action
        if let Some(path) = working_dir.clone() {
            popover = popover.child(
                ListItem::new("branch-popover-copy-path")
                    .start_slot(
                        svg()
                            .data(COPY_ICON)
                            .size(IconSize::Small.px())
                            .flex_none()
                            .text_color(theme.TEXT_DIM),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(path.clone()));
                        this.close_branch_popover(false, window, cx);
                        this.focus_input(window, cx);
                        cx.stop_propagation();
                    }))
                    .child(
                        div()
                            .debug_selector(|| "branch-popover-copy-path".into())
                            .child("Copy path"),
                    ),
            );
        }

        // Copy branch action
        if let Some(branch) = branch_name {
            popover = popover.child(
                ListItem::new("branch-popover-copy-branch")
                    .start_slot(
                        svg()
                            .data(BRANCH_ICON)
                            .size(IconSize::Small.px())
                            .flex_none()
                            .text_color(theme.TEXT_DIM),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(branch.clone()));
                        this.close_branch_popover(false, window, cx);
                        this.focus_input(window, cx);
                        cx.stop_propagation();
                    }))
                    .child(
                        div()
                            .debug_selector(|| "branch-popover-copy-branch".into())
                            .child("Copy branch"),
                    ),
            );
        }

        // Switch folder / remote destination action
        if can_switch_location {
            let switch_label = if self.session_deferred() {
                "Choose session destination…"
            } else {
                "Switch folder…"
            };
            popover = popover
                .child(div().py(px(3.0)).child(Divider::horizontal()))
                .child(
                    ListItem::new("branch-popover-switch-folder")
                        .start_slot(
                            svg()
                                .data(FOLDER_ICON)
                                .size(IconSize::Small.px())
                                .flex_none()
                                .text_color(theme.TEXT_DIM),
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.close_branch_popover(false, window, cx);
                            window.dispatch_action(
                                Box::new(crate::ui_actions::SwitchDirectory {
                                    source: cx.entity_id(),
                                }),
                                cx,
                            );
                            cx.stop_propagation();
                        }))
                        .child(
                            div()
                                .debug_selector(|| "branch-popover-switch-folder".into())
                                .child(switch_label),
                        ),
                );
        }

        let overlay = div()
            .debug_selector(|| "composer-branch-popover".into())
            .key_context("menu")
            .track_focus(&self.branch_popover.focus_handle)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    this.close_branch_popover(true, window, cx);
                    cx.stop_propagation();
                }
            }))
            .pb(px(6.0))
            .child(popover);

        Some(anchored_popover(Anchor::BottomLeft, None, overlay).into_any_element())
    }
}

/// Last path component. The full path is kept in the hover card.
pub(super) fn location_label(path: &str) -> String {
    let trimmed = path.trim_end_matches(['/', '\\']);
    if trimmed.is_empty() {
        return "/".into();
    }
    let name = match trimmed.rsplit_once(['/', '\\']) {
        Some((_, name)) => name,
        None => return trimmed.into(),
    };
    name.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_git_head_output_handles_normal_detached_and_empty() {
        let info = parse_git_head_output("main\n", "a1b2c3d\x1fAlice\x1f2 hours ago\n").unwrap();
        assert_eq!(info.branch.as_deref(), Some("main"));
        assert_eq!(info.short_sha.as_deref(), Some("a1b2c3d"));
        assert_eq!(info.author.as_deref(), Some("Alice"));
        assert_eq!(info.relative_time.as_deref(), Some("2 hours ago"));
        assert_eq!(
            info.commit_summary().as_deref(),
            Some("a1b2c3d · Alice · 2 hours ago")
        );

        let detached =
            parse_git_head_output("HEAD\n", "deadbee\x1fBob\x1f5 minutes ago\n").unwrap();
        assert_eq!(detached.branch.as_deref(), Some("deadbee"));
        assert_eq!(detached.short_sha.as_deref(), Some("deadbee"));

        assert!(parse_git_head_output("", "").is_none());
    }

    #[gpui::test]
    fn branch_popover_opens_and_supports_copy_actions(cx: &mut gpui::TestAppContext) {
        let (panel, vcx) = cx.add_window_view(|_, cx| Panel::new_preview(PreviewState::Empty, cx));
        panel.update(vcx, |panel, cx| {
            panel.working_dir = Some("/srv/projects/jcode-desktop".into());
            panel.branch_popover.head = Some(GitHeadInfo {
                branch: Some("feat/delta-bar".into()),
                short_sha: Some("1234abc".into()),
                author: Some("Jane".into()),
                relative_time: Some("10m ago".into()),
            });
            cx.notify();
        });
        vcx.run_until_parked();

        let location = vcx
            .debug_bounds("composer-location")
            .expect("project/branch trigger visible");
        vcx.simulate_click(location.center(), gpui::Modifiers::default());
        vcx.run_until_parked();

        assert!(vcx.debug_bounds("composer-branch-popover").is_some());
        assert!(vcx.debug_bounds("branch-popover-head").is_some());
        assert!(vcx.debug_bounds("branch-popover-view-files").is_some());
        assert!(vcx.debug_bounds("branch-popover-copy-path").is_some());
        assert!(vcx.debug_bounds("branch-popover-copy-branch").is_some());

        // Copy branch writes the branch name to clipboard and closes the popover.
        let copy_branch = vcx.debug_bounds("branch-popover-copy-branch").unwrap();
        vcx.simulate_click(copy_branch.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("composer-branch-popover").is_none());
        let clipboard = vcx.read_from_clipboard().and_then(|item| item.text());
        assert_eq!(clipboard.as_deref(), Some("feat/delta-bar"));

        // Reopen and copy path.
        let location = vcx.debug_bounds("composer-location").unwrap();
        vcx.simulate_click(location.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        let copy_path = vcx.debug_bounds("branch-popover-copy-path").unwrap();
        vcx.simulate_click(copy_path.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("composer-branch-popover").is_none());
        let clipboard = vcx.read_from_clipboard().and_then(|item| item.text());
        assert_eq!(clipboard.as_deref(), Some("/srv/projects/jcode-desktop"));
    }
}
