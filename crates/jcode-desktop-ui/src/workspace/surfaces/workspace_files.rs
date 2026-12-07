use super::*;
use crate::components::{GradientFade, IconButton, Tooltip};
use gpui::{AnyElement, Div, SharedString, Task, UniformListScrollHandle, svg};
use jcode_desktop_model::context_files::FileIndex;
use jcode_desktop_model::files_tree::{FileIcon, Listing, compact_chain};
use std::collections::HashSet;
use std::sync::Arc;
use std::time::SystemTime;

#[path = "workspace_files_tree.rs"]
mod tree;

const DEFAULT_WIDTH: f32 = 280.0;
/// Left padding of a depth-0 row.
const ROW_INSET: f32 = 8.0;
/// Horizontal step per nesting level; indent guides sit on this grid.
const INDENT: f32 = 14.0;
/// Width of the chevron column, whose center each indent guide lines up with.
const CHEVRON: f32 = 12.0;
const SEARCH_ICON: &[u8] = include_bytes!("../../../../../assets/icons/files/search.svg");

gpui::actions!(workspace, [ToggleFiles]);

#[derive(Clone)]
struct VisibleFile {
    path: PathBuf,
    label: SharedString,
    folder: Option<bool>,
    depth: usize,
}

pub(super) struct FilesPane {
    pub(super) open: bool,
    width: f32,
    pub(super) resizing: bool,
    root: Option<PathBuf>,
    remote_session: Option<String>,
    rows: Arc<[VisibleFile]>,
    rows_revision: Option<u64>,
    scroll: UniformListScrollHandle,
    search: Option<Entity<PromptInput>>,
    search_open: bool,
    query: String,
    index: Option<Arc<FileIndex>>,
    index_task: Option<Task<()>>,
    results: Arc<[VisibleFile]>,
    search_task: Option<Task<()>>,
    watched: Vec<PathBuf>,
    watch: Option<Task<()>>,
    /// Folders the user just expanded: once one turns out to hold a single
    /// folder, that folder expands too, so a compact chain opens in one click.
    unfolding: HashSet<PathBuf>,
}

/// One pass over the expanded tree, plus the expansions it discovered.
#[derive(Default)]
struct CollectedFiles {
    rows: Vec<VisibleFile>,
    watched: Vec<PathBuf>,
    expand: Vec<PathBuf>,
    settled: Vec<PathBuf>,
}

impl Default for FilesPane {
    fn default() -> Self {
        Self {
            open: false,
            width: DEFAULT_WIDTH,
            resizing: false,
            root: None,
            remote_session: None,
            rows: Arc::default(),
            rows_revision: None,
            scroll: UniformListScrollHandle::new(),
            search: None,
            search_open: false,
            query: String::new(),
            index: None,
            index_task: None,
            results: Arc::default(),
            search_task: None,
            watched: Vec::new(),
            watch: None,
            unfolding: HashSet::new(),
        }
    }
}

fn clamped_width(width: f32, window_width: f32) -> f32 {
    let max = (window_width / 2.0).clamp(0.0, 720.0);
    width.clamp(200.0_f32.min(max), max)
}

fn directory_stamps(paths: &[PathBuf]) -> Vec<Option<SystemTime>> {
    paths
        .iter()
        .map(|path| path.metadata().and_then(|m| m.modified()).ok())
        .collect()
}

impl Workspace {
    pub(super) fn pending_remote_files(&self, cx: &App) -> bool {
        self.slots
            .get(self.active)
            .is_some_and(|slot| pending::remote_draft_host(slot.panel.session_id(cx)).is_some())
    }
    pub(super) fn remote_files_source(
        &self,
        cx: &App,
    ) -> Option<crate::ui_actions::RemoteFileSource> {
        let panel = &self.slots.get(self.active)?.panel;
        let session_id = panel.session_id(cx);
        if let Some((_, source)) = FilePanel::parse_remote_id(session_id) {
            return Some(source);
        }
        if !harness::is_remote_session(session_id) {
            return None;
        }
        Some(crate::ui_actions::RemoteFileSource {
            session_id: session_id.to_owned(),
            root: PathBuf::from(panel.profile().working_dir(cx)?),
            reference: None,
        })
    }
    pub(super) fn files_width(&self, viewport: f32) -> f32 {
        if self.files_pane.open {
            clamped_width(self.files_pane.width, viewport)
        } else {
            0.0
        }
    }

    pub(super) fn toggle_files(
        &mut self,
        _: &ToggleFiles,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.files_pane.open = !self.files_pane.open;
        if self.files_pane.open {
            self.compact_sidebar_open = false;
            let mut tree = self.file_tree.borrow_mut();
            let cached = tree.rows.keys().cloned().collect::<Vec<_>>();
            tree.dirty.extend(cached);
            drop(tree);
            self.files_pane.index = None;
            self.start_files_search(cx);
        } else {
            let pane = &mut self.files_pane;
            pane.watched.clear();
            pane.watch = None;
            pane.index_task = None;
            pane.search_task = None;
            pane.resizing = false;
            if pane
                .search
                .as_ref()
                .is_some_and(|input| input.read(cx).is_focused(window))
            {
                self.focus_active(window, cx);
            }
        }
        cx.stop_propagation();
        cx.notify();
    }

    pub(super) fn open_files_root(&self, cx: &App) -> Option<PathBuf> {
        self.files_pane.open.then(|| self.files_root(cx)).flatten()
    }

    pub(super) fn files_root(&self, cx: &App) -> Option<PathBuf> {
        if self.pending_remote_files(cx) {
            return None;
        }
        let slot = self.slots.get(self.active).filter(|slot| !slot.closing)?;
        let panel = &slot.panel;
        if let Some(source) = self.remote_files_source(cx) {
            return Some(source.root);
        }
        if harness::is_remote_session(panel.session_id(cx)) {
            return None;
        }
        if panel.session_id(cx).starts_with("file://") {
            return self
                .files_pane
                .root
                .clone()
                .or_else(|| panel.profile().working_dir(cx).map(PathBuf::from));
        }
        panel.profile().working_dir(cx).map(PathBuf::from)
    }

    fn update_file_watch(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let pane = &mut self.files_pane;
        if pane.watched == paths {
            return;
        }
        pane.watched = paths.clone();
        pane.watch = if paths.is_empty() {
            None
        } else {
            Some(cx.spawn(async move |workspace, cx| {
                // Poll directory metadata, not directory entries. Only paths in the
                // expanded tree are watched, and the task is dropped with the pane.
                let executor = cx.background_executor().clone();
                let mut previous = None;
                loop {
                    let paths_for_stat = paths.clone();
                    let stamps = executor
                        .spawn(async move { directory_stamps(&paths_for_stat) })
                        .await;
                    if let Some(previous) = previous.replace(stamps.clone()) {
                        let changed: Vec<_> = paths
                            .iter()
                            .zip(stamps.iter().zip(&previous))
                            .filter_map(|(path, (new, old))| (new != old).then_some(path.clone()))
                            .collect();
                        if !changed.is_empty()
                            && workspace
                                .update(cx, |workspace, cx| {
                                    workspace.file_tree.borrow_mut().dirty.extend(changed);
                                    workspace.files_pane.index = None;
                                    workspace.files_pane.index_task = None;
                                    if workspace.files_pane.query.trim().is_empty() {
                                        cx.notify();
                                    } else {
                                        workspace.start_files_search(cx);
                                    }
                                })
                                .is_err()
                        {
                            break;
                        }
                    }
                    executor.timer(Duration::from_secs(1)).await;
                }
            }))
        };
    }

    fn collect_visible_files(
        &self,
        directory: &Path,
        depth: usize,
        out: &mut CollectedFiles,
        cx: &mut Context<Self>,
    ) {
        out.watched.push(directory.to_path_buf());
        for row in self.file_entries(directory, cx).iter() {
            if !row.is_dir {
                out.rows.push(VisibleFile {
                    path: row.path.clone(),
                    label: row.label.clone(),
                    folder: None,
                    depth,
                });
                continue;
            }
            let chain = compact_chain(&row.path, &row.label, |path| {
                self.directory_listing(path, cx)
            });
            let (leaf, folded) = chain
                .members
                .split_last()
                .expect("a compact chain starts with its own directory");
            out.watched.extend(folded.iter().cloned());
            out.settled.extend(
                folded
                    .iter()
                    .filter(|path| self.files_pane.unfolding.contains(*path))
                    .cloned(),
            );
            let expanded = self.expanded_directories.contains(leaf);
            if !expanded
                && folded
                    .last()
                    .is_some_and(|parent| self.files_pane.unfolding.contains(parent))
            {
                out.expand.push(leaf.clone());
            } else if expanded
                && self.files_pane.unfolding.contains(leaf)
                && self.file_tree.borrow().rows.contains_key(leaf)
            {
                out.settled.push(leaf.clone());
            }
            out.rows.push(VisibleFile {
                path: leaf.clone(),
                label: chain.label.clone().into(),
                folder: Some(expanded),
                depth,
            });
            if expanded {
                self.collect_visible_files(leaf, depth + 1, out, cx);
            }
        }
    }

    /// Whether `directory` folds into its parent's row. Only expanded folders
    /// whose listing has loaded can fold, so nothing is read ahead.
    fn directory_listing(&self, directory: &Path, cx: &mut Context<Self>) -> Listing {
        if !self.expanded_directories.contains(directory) {
            return Listing::Unknown;
        }
        let entries = self.file_entries(directory, cx);
        if !self.file_tree.borrow().rows.contains_key(directory) {
            return Listing::Unknown;
        }
        match &*entries {
            [only] if only.is_dir => Listing::OnlyDirectory {
                path: only.path.clone(),
                label: only.label.to_string(),
            },
            _ => Listing::Mixed,
        }
    }

    /// Toggles the folder a Files row stands for, unfolding a newly opened
    /// compact chain as its listings load.
    fn toggle_files_folder(&mut self, path: &Path) {
        self.toggle_file_directory(path);
        let unfolding = &mut self.files_pane.unfolding;
        if self.expanded_directories.contains(path) {
            unfolding.insert(path.to_path_buf());
        } else {
            unfolding.retain(|directory| !directory.starts_with(path));
        }
    }

    fn collapse_all_files(&mut self) {
        self.expanded_directories.clear();
        self.files_pane.unfolding.clear();
        let mut tree = self.file_tree.borrow_mut();
        let root = tree.root.clone();
        tree.rows.retain(|path, _| Some(path) == root.as_ref());
        tree.dirty.retain(|path| Some(path) == root.as_ref());
        tree.revision += 1;
    }

    fn refresh_files(&mut self, cx: &mut Context<Self>) {
        let mut tree = self.file_tree.borrow_mut();
        if tree.remote_session.is_some() {
            let cached = tree.rows.keys().cloned().collect::<Vec<_>>();
            tree.dirty.extend(cached);
        } else {
            tree.dirty.extend(self.files_pane.watched.iter().cloned());
        }
        drop(tree);
        self.files_pane.index = None;
        self.files_pane.index_task = None;
        self.start_files_search(cx);
    }

    fn start_files_search(&mut self, cx: &mut Context<Self>) {
        if self.remote_files_source(cx).is_some() || self.pending_remote_files(cx) {
            self.files_pane.search_task = None;
            self.files_pane.results = Arc::default();
            cx.notify();
            return;
        }
        let pane = &mut self.files_pane;
        pane.search_task = None;
        let query = pane.query.trim().to_owned();
        let Some(root) = pane.root.clone().filter(|_| !query.is_empty()) else {
            pane.results = Arc::default();
            cx.notify();
            return;
        };
        let Some(index) = pane.index.clone() else {
            if pane.index_task.is_none() {
                pane.index_task = Some(cx.spawn(async move |workspace, cx| {
                    let index = cx
                        .background_executor()
                        .spawn(async move { Arc::new(FileIndex::scan_for_explorer(&root)) })
                        .await;
                    let _ = workspace.update(cx, |workspace, cx| {
                        workspace.files_pane.index = Some(index);
                        workspace.files_pane.index_task = None;
                        workspace.start_files_search(cx);
                    });
                }));
            }
            cx.notify();
            return;
        };
        pane.search_task = Some(cx.spawn(async move |workspace, cx| {
            let results: Arc<[VisibleFile]> = cx
                .background_executor()
                .spawn(async move {
                    index
                        .search_terms(&query, 2000)
                        .into_iter()
                        .map(|path| {
                            let label = path.to_string_lossy().into_owned().into();
                            VisibleFile {
                                path: root.join(path),
                                label,
                                folder: None,
                                depth: 0,
                            }
                        })
                        .collect()
                })
                .await;
            let _ = workspace.update(cx, |workspace, cx| {
                workspace.files_pane.results = results;
                workspace.files_pane.search_task = None;
                workspace.files_pane.scroll = UniformListScrollHandle::new();
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn search_field(&mut self, cx: &mut Context<Self>) -> Entity<PromptInput> {
        self.files_pane
            .search
            .get_or_insert_with(|| {
                let owner = cx.weak_entity();
                cx.new(|cx| {
                    PromptInput::embedded_editor(cx, "Find file…")
                        .text_only()
                        .with_on_change(move |query, app| {
                            let _ = owner.update(app, |workspace, cx| {
                                if workspace.files_pane.query != query {
                                    workspace.files_pane.query = query.to_owned();
                                    workspace.files_pane.results = Arc::default();
                                    workspace.start_files_search(cx);
                                }
                            });
                        })
                })
            })
            .clone()
    }

    pub(super) fn render_files_pane(&mut self, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let remote_session = self.remote_files_source(cx).map(|source| source.session_id);
        let remote = remote_session.is_some();
        let root = self.files_root(cx);
        if root != self.files_pane.root || remote_session != self.files_pane.remote_session {
            let pane = &mut self.files_pane;
            pane.root = root.clone();
            pane.remote_session = remote_session;
            pane.index = None;
            pane.index_task = None;
            pane.results = Arc::default();
            pane.scroll = UniformListScrollHandle::new();
            self.start_files_search(cx);
        }
        if let Some(root) = &root {
            self.set_file_tree_root(root, cx);
            let tree = self.file_tree.borrow();
            let revision = tree.revision;
            let dirty = !tree.dirty.is_empty();
            drop(tree);
            if self.files_pane.rows_revision != Some(revision)
                || dirty
                || self.files_pane.watch.is_none()
            {
                let mut collected = CollectedFiles::default();
                self.collect_visible_files(root, 0, &mut collected, cx);
                let CollectedFiles {
                    rows,
                    watched,
                    expand,
                    settled,
                } = collected;
                self.files_pane.rows = rows.into();
                self.files_pane.rows_revision = Some(revision);
                self.update_file_watch(if remote { Vec::new() } else { watched }, cx);
                for path in settled {
                    self.files_pane.unfolding.remove(&path);
                }
                if !expand.is_empty() {
                    for path in expand {
                        self.expanded_directories.insert(path.clone());
                        self.files_pane.unfolding.insert(path);
                    }
                    self.file_tree.borrow_mut().revision += 1;
                    // A notify issued mid-render is dropped; redraw after it.
                    cx.spawn(async move |workspace, cx| {
                        let _ = workspace.update(cx, |_, cx| cx.notify());
                    })
                    .detach();
                }
            }
        } else {
            self.files_pane.rows = Arc::default();
            self.files_pane.rows_revision = None;
            self.update_file_watch(Vec::new(), cx);
        }
        let searching = !remote && !self.files_pane.query.trim().is_empty();
        let row_count = if searching {
            self.files_pane.results.len()
        } else {
            self.files_pane.rows.len()
        };
        let scroll = self.files_pane.scroll.clone();
        let name = root.as_ref().map(|root| {
            root.file_name()
                .unwrap_or(root.as_os_str())
                .to_string_lossy()
                .into_owned()
        });
        let input = root
            .as_ref()
            .filter(|_| !remote)
            .map(|_| self.search_field(cx));
        let root_tooltip: SharedString = root
            .as_ref()
            .map(|path| path.display().to_string())
            .unwrap_or_default()
            .into();
        let tree_error = self.file_tree.borrow().error.clone();
        let resize = div()
            .id("workspace-files-resize")
            .absolute()
            .left_0()
            .top_0()
            .bottom_0()
            .w(px(5.0))
            .cursor(gpui::CursorStyle::ResizeLeftRight)
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|workspace, event: &gpui::MouseDownEvent, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                    if event.click_count == 2 {
                        workspace.files_pane.width = DEFAULT_WIDTH;
                    } else {
                        workspace.files_pane.resizing = true;
                    }
                    cx.notify();
                }),
            );
        div()
            .id("workspace-files-panel")
            .debug_selector(|| "workspace-files-panel".into())
            .w(px(width))
            .h_full()
            .flex_none()
            .min_h_0()
            .relative()
            .flex()
            .flex_col()
            .overflow_hidden()
            .occlude()
            .bg(Theme::global().HEADER_BG)
            .border_l_1()
            .border_color(Theme::global().PANEL_BORDER)
            .capture_action(
                cx.listener(|workspace, _: &crate::input::Clear, window, cx| {
                    let pane = &workspace.files_pane;
                    if !pane.query.is_empty()
                        && let Some(input) = pane.search.clone()
                    {
                        input.update(cx, |input, cx| input.set_content(String::new(), cx));
                        workspace.files_pane.query.clear();
                        workspace.start_files_search(cx);
                        cx.stop_propagation();
                    } else if pane.search_open
                        && pane
                            .search
                            .as_ref()
                            .is_some_and(|input| input.read(cx).is_focused(window))
                    {
                        workspace.close_files_search(window, cx);
                        cx.stop_propagation();
                    }
                }),
            )
            .capture_action(
                cx.listener(|workspace, _: &crate::input::Submit, window, cx| {
                    cx.stop_propagation();
                    let pane = &workspace.files_pane;
                    if pane.index_task.is_none()
                        && pane.search_task.is_none()
                        && let Some(path) = pane.results.first().map(|row| row.path.clone())
                    {
                        workspace.open_code_file(path, window, cx);
                    }
                }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_0p5()
                    .pl_3()
                    .pr_1()
                    .h(px(32.0))
                    .flex_none()
                    .border_b_1()
                    .border_color(Theme::global().PANEL_BORDER)
                    .child(
                        div()
                            .id("workspace-files-root")
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(12.0))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .tooltip(Tooltip::text(root_tooltip.clone()).builder())
                            .child(name.unwrap_or_else(|| "Files".into())),
                    )
                    .when(input.is_some(), |header| {
                        header.child(
                            self.files_toolbar_button(
                                "workspace-files-search-toggle",
                                "Find file",
                                SEARCH_ICON,
                                |workspace, window, cx| workspace.toggle_files_search(window, cx),
                                cx,
                            )
                            .selected(self.files_pane.search_open),
                        )
                    })
                    .when(root.is_some(), |header| {
                        header
                            .child(self.files_toolbar_button(
                                "workspace-files-refresh",
                                "Refresh files",
                                include_bytes!("../../../../../assets/icons/files/refresh.svg"),
                                |workspace, _, cx| workspace.refresh_files(cx),
                                cx,
                            ))
                            .child(self.files_toolbar_button(
                                "workspace-files-collapse",
                                "Collapse folders",
                                include_bytes!("../../../../../assets/icons/files/collapse.svg"),
                                |workspace, _, cx| {
                                    workspace.collapse_all_files();
                                    cx.notify();
                                },
                                cx,
                            ))
                    })
                    .child(self.files_toolbar_button(
                        "workspace-files-close",
                        "Hide Files",
                        include_bytes!("../../../../../assets/icons/close.svg"),
                        |workspace, window, cx| workspace.toggle_files(&ToggleFiles, window, cx),
                        cx,
                    )),
            )
            .when_some(
                input.filter(|_| self.files_pane.search_open),
                |pane, input| {
                    pane.child(
                        div().flex_none().px_2().pt_1p5().pb_1().child(
                            div()
                                .debug_selector(|| "workspace-files-search".into())
                                .h(px(26.0))
                                .rounded_md()
                                .bg(Theme::global().PANEL_BG)
                                .border_1()
                                .border_color(Theme::global().PANEL_BORDER)
                                .pl_2()
                                .pr_1()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .overflow_hidden()
                                .child(
                                    svg()
                                        .data(SEARCH_ICON)
                                        .size(px(12.0))
                                        .flex_none()
                                        .text_color(Theme::global().TEXT_DIM),
                                )
                                .child(div().flex_1().min_w_0().text_size(px(12.0)).child(input)),
                        ),
                    )
                },
            )
            .when(row_count > 0, |pane| {
                pane.child(
                    gpui::uniform_list(
                        "workspace-files-list",
                        row_count,
                        cx.processor(move |workspace, range: std::ops::Range<usize>, _, cx| {
                            let rows = if searching {
                                &workspace.files_pane.results
                            } else {
                                &workspace.files_pane.rows
                            };
                            range
                                .filter_map(|index| rows.get(index))
                                .map(|row| workspace.render_visible_file(row, cx))
                                .collect()
                        }),
                    )
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .track_scroll(&scroll),
                )
            })
            .when_some(tree_error, |pane, error| {
                pane.child(
                    div()
                        .px_3()
                        .py_2()
                        .text_size(px(11.0))
                        .text_color(Theme::global().TEXT_DIM)
                        .child(error),
                )
            })
            .when(row_count == 0, |pane| {
                pane.child(
                    div()
                        .px_3()
                        .py_2()
                        .text_size(px(12.0))
                        .text_color(Theme::global().TEXT_DIM)
                        .child(if root.is_none() {
                            "No local working directory"
                        } else if searching
                            && (self.files_pane.index_task.is_some()
                                || self.files_pane.search_task.is_some())
                        {
                            "Searching…"
                        } else if searching {
                            "No matching files"
                        } else {
                            "No files to show"
                        }),
                )
            })
            .child(resize)
            .into_any_element()
    }

    fn render_visible_file(
        &self,
        row: &VisibleFile,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let theme = Theme::global();
        let selector = format!("right-file-tree-{}", row.label);
        let icon = match row.folder {
            Some(open) => FileIcon::Folder { open },
            None => FileIcon::for_file(
                &row.path
                    .file_name()
                    .map(|name| name.to_string_lossy())
                    .unwrap_or_else(|| row.label.as_ref().into()),
            ),
        };
        let icon_color = tree::icon_color(icon, &theme);
        let chevron = row.folder.map(|open| {
            if open {
                include_bytes!("../../../../../assets/icons/files/chevron-down.svg").as_slice()
            } else {
                include_bytes!("../../../../../assets/icons/files/chevron-right.svg").as_slice()
            }
        });
        let depth = row.depth.min(20);
        let guide = theme.wash(crate::theme::Ink::Text, 0.08);
        let group: SharedString = "workspace-files-row".into();
        let path = row.path.clone();
        let folder = row.folder.is_some();
        div()
            .id(SharedString::from(format!(
                "right-file-tree:{}",
                row.path.display()
            )))
            .group(group.clone())
            .relative()
            .children(crate::fixture_control_targets::marker(
                {
                    let selector = selector.clone();
                    move || selector
                },
                || None,
            ))
            .debug_selector(move || selector.clone())
            .h(px(24.0))
            .w_full()
            .pl(px(ROW_INSET + INDENT * depth as f32))
            .pr_2()
            .rounded_full()
            .flex()
            .items_center()
            .gap_1()
            .cursor_pointer()
            .text_size(px(12.0))
            .hover(|el| el.bg(theme.PANEL_BG))
            .on_click(cx.listener(move |workspace, _, window, cx| {
                if folder {
                    workspace.toggle_files_folder(&path);
                    cx.notify();
                } else {
                    workspace.open_code_file(path.clone(), window, cx);
                }
            }))
            .children((0..depth).map(|level| {
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(px(ROW_INSET + INDENT * level as f32 + CHEVRON / 2.0))
                    .w(px(1.0))
                    .bg(guide)
            }))
            .child(
                div()
                    .w(px(CHEVRON))
                    .flex_none()
                    .flex()
                    .justify_center()
                    .children(chevron.map(|chevron| {
                        svg()
                            .data(chevron)
                            .size(px(10.0))
                            .text_color(theme.TEXT_DIM)
                    })),
            )
            .child(
                svg()
                    .data(tree::icon_svg(icon))
                    .size(px(14.0))
                    .flex_none()
                    .text_color(icon_color),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .ml_0p5()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(row.label.clone())
                    .child(GradientFade::new(theme.HEADER_BG).width(px(20.0)))
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .opacity(0.0)
                            .group_hover(group, |el| el.opacity(1.0))
                            .child(GradientFade::new(theme.PANEL_BG).width(px(20.0))),
                    ),
            )
    }

    /// A compact toolbar control for the Files header.
    fn files_toolbar_button(
        &self,
        id: &'static str,
        title: &'static str,
        icon: &'static [u8],
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> IconButton {
        let owner = cx.weak_entity();
        IconButton::new(id, title)
            .size(px(24.0))
            .icon(icon, 14.0)
            .tooltip(Tooltip::text(title))
            .children(crate::fixture_control_targets::marker(
                move || id.into(),
                || None,
            ))
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                let _ = owner.update(cx, |workspace, cx| action(workspace, window, cx));
            })
    }

    fn toggle_files_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.files_pane.search_open {
            self.close_files_search(window, cx);
        } else {
            self.files_pane.search_open = true;
            let focus = self.search_field(cx).focus_handle(cx);
            window.focus(&focus, cx);
        }
        cx.notify();
    }

    /// Hides the search row, dropping its query and handing focus back.
    fn close_files_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.files_pane.search_open = false;
        if let Some(input) = self.files_pane.search.clone() {
            let focused = input.read(cx).is_focused(window);
            if !self.files_pane.query.is_empty() {
                input.update(cx, |input, cx| input.set_content(String::new(), cx));
            }
            if focused {
                self.focus_active(window, cx);
            }
        }
        if !self.files_pane.query.is_empty() {
            self.files_pane.query.clear();
            self.start_files_search(cx);
        }
        cx.notify();
    }

    pub(super) fn files_button(
        &self,
        id: &'static str,
        title: &'static str,
        label: &'static str,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + Clone + 'static,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let owner = cx.weak_entity();
        crate::keyboard::press_button(div().id(id), move |window, cx| {
            cx.stop_propagation();
            window.prevent_default();
            let _ = owner.update(cx, |workspace, cx| action(workspace, window, cx));
        })
        .debug_selector(move || id.into())
        .children(crate::fixture_control_targets::marker(
            move || id.into(),
            || None,
        ))
        .size(px(27.0))
        .flex_none()
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .occlude()
        .text_color(Theme::global().TEXT_DIM)
        .hover(|el| {
            el.bg(Theme::global().wash(crate::theme::Ink::Text, 0.10))
                .text_color(Theme::global().TEXT)
        })
        .tooltip(Tooltip::text(title).builder())
        .child(label)
    }

    pub(super) fn render_files_resize_overlay(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id("workspace-files-resize-overlay")
            .absolute()
            .inset_0()
            .occlude()
            .cursor(gpui::CursorStyle::ResizeLeftRight)
            .on_mouse_move(
                cx.listener(|workspace, event: &gpui::MouseMoveEvent, window, cx| {
                    if event.dragging() {
                        let width = f32::from(window.viewport_size().width);
                        workspace.files_pane.width =
                            clamped_width(width - f32::from(event.position.x), width);
                    } else {
                        workspace.files_pane.resizing = false;
                    }
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .on_mouse_up(
                gpui::MouseButton::Left,
                cx.listener(|workspace, _, _, cx| {
                    workspace.files_pane.resizing = false;
                    cx.notify();
                }),
            )
            .on_mouse_up_out(
                gpui::MouseButton::Left,
                cx.listener(|workspace, _, _, cx| {
                    workspace.files_pane.resizing = false;
                    cx.notify();
                }),
            )
            .into_any_element()
    }
}

impl Workspace {
    pub(super) fn file_browser_root(&self, cx: &App) -> PathBuf {
        if let Some(source) = self.remote_files_source(cx) {
            return source.root;
        }
        if let Some(root) = self.open_files_root(cx) {
            return root;
        }
        self.slots
            .get(self.active)
            .and_then(|slot| slot.panel.profile().working_dir(cx).map(PathBuf::from))
            .unwrap_or_else(|| self.file_tree.borrow().fallback.clone())
    }

    pub(super) fn file_entries(
        &self,
        directory: &Path,
        cx: &mut Context<Self>,
    ) -> std::sync::Arc<[FileRow]> {
        let mut tree = self.file_tree.borrow_mut();
        let cached = tree.rows.get(directory);
        let rows = cached.map(|(_, rows)| rows.clone()).unwrap_or_default();
        if !tree.dirty.contains(directory)
            && cached.is_some_and(|(loaded, _)| {
                self.files_pane.open || loaded.elapsed() < Duration::from_secs(2)
            })
        {
            return rows;
        }
        if let Some(reading) = &tree.reading {
            tree.needs_frame |= reading != directory;
            return rows;
        }
        let root = tree.root.clone();
        let remote = self.remote_files_source(cx);
        let remote_session = remote.as_ref().map(|source| source.session_id.clone());
        let directory = directory.to_path_buf();
        tree.dirty.remove(&directory);
        tree.reading = Some(directory.clone());
        drop(tree);
        let bridge = self.bridge.clone();
        let read = cx.background_spawn({
            let directory = directory.clone();
            async move {
                if let Some(source) = remote {
                    let relative = directory
                        .strip_prefix(&source.root)
                        .ok()
                        .and_then(|path| path.to_str())
                        .ok_or_else(|| "Directory is outside the remote session root".to_owned())?
                        .to_owned();
                    match bridge
                        .list_directory(
                            source.session_id,
                            source.root.to_string_lossy().into_owned(),
                            relative,
                        )
                        .await
                    {
                        Ok(entries) => Ok(entries
                            .into_iter()
                            .filter_map(|entry| {
                                let path = source.root.join(entry.path);
                                let name = path.file_name()?;
                                if jcode_desktop_model::context_files::hidden_explorer_entry(name) {
                                    return None;
                                }
                                Some(FileRow {
                                    label: name.to_string_lossy().into_owned().into(),
                                    path: path.clone(),
                                    is_dir: entry.is_dir,
                                })
                            })
                            .collect()),
                        Err(error) => Err(error),
                    }
                } else {
                    Ok(read_file_rows(&directory))
                }
            }
        });
        cx.spawn(async move |workspace, cx| {
            let result = read.await;
            let _ = workspace.update(cx, |workspace, cx| {
                let mut tree = workspace.file_tree.borrow_mut();
                tree.reading = None;
                let mut redraw = std::mem::take(&mut tree.needs_frame);
                if tree.root == root
                    && tree.remote_session == remote_session
                    && (root.as_ref() == Some(&directory)
                        || workspace.expanded_directories.contains(&directory))
                {
                    let (rows, error) = match result {
                        Ok(rows) => (rows, None),
                        Err(error) => (Default::default(), Some(error)),
                    };
                    if tree.error != error {
                        tree.error = error;
                        redraw = true;
                    }
                    if tree
                        .rows
                        .get(&directory)
                        .is_none_or(|(_, old)| old != &rows)
                    {
                        tree.revision += 1;
                        redraw = true;
                    }
                    tree.rows.insert(directory, (Instant::now(), rows));
                } else {
                    redraw = true;
                }
                if redraw {
                    cx.notify();
                }
            });
        })
        .detach();
        rows
    }

    pub(super) fn set_file_tree_root(&self, root: &Path, cx: &App) {
        let remote_session = self.remote_files_source(cx).map(|source| source.session_id);
        let mut tree = self.file_tree.borrow_mut();
        if tree.root.as_deref() != Some(root) || tree.remote_session != remote_session {
            tree.rows.clear();
            tree.dirty.clear();
            tree.root = Some(root.to_path_buf());
            tree.remote_session = remote_session;
            tree.error = None;
            tree.revision += 1;
        }
    }

    pub(super) fn toggle_file_directory(&mut self, path: &Path) {
        let mut tree = self.file_tree.borrow_mut();
        tree.revision += 1;
        if !self.expanded_directories.remove(path) {
            self.expanded_directories.insert(path.to_path_buf());
        } else {
            tree.rows
                .retain(|directory, _| !directory.starts_with(path));
            tree.dirty.retain(|directory| !directory.starts_with(path));
        }
    }

    pub(super) fn render_file_entries(
        &self,
        directory: &Path,
        depth: usize,
        cx: &mut Context<Self>,
    ) -> Vec<gpui::AnyElement> {
        let entries = self.file_entries(directory, cx);
        let mut rows = Vec::new();
        for FileRow {
            path,
            label,
            is_dir,
        } in entries.iter().take(500)
        {
            let is_dir = *is_dir;
            let expanded = is_dir && self.expanded_directories.contains(path);
            let row_path = path.clone();
            let selector = label.clone();
            rows.push(
                div()
                    .id(gpui::SharedString::from(format!(
                        "file-tree-row:{}",
                        path.display()
                    )))
                    .debug_selector(move || format!("file-tree-{selector}"))
                    .pl(px(10.0 + depth as f32 * 14.0))
                    .pr_2()
                    .py_1()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .cursor_pointer()
                    .text_size(px(11.0))
                    .hover(|el| el.bg(Theme::global().HEADER_BG))
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(move |this, _event, window, cx| {
                            if is_dir {
                                this.toggle_file_directory(&row_path);
                                cx.notify();
                            } else {
                                this.open_code_file(row_path.clone(), window, cx);
                            }
                        }),
                    )
                    .child(
                        div()
                            .w(px(12.0))
                            .flex_none()
                            .text_color(Theme::global().TEXT_DIM)
                            .child(if is_dir {
                                if expanded { "▾" } else { "▸" }
                            } else {
                                "·"
                            }),
                    )
                    .child(
                        div()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(label.clone()),
                    )
                    .into_any_element(),
            );
            if expanded {
                rows.extend(self.render_file_entries(path, depth + 1, cx));
            }
        }
        rows
    }
}
