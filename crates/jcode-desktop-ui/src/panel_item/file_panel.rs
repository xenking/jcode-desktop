//! A source or Markdown file open as its own panel kind: an editor with an
//! optional rendered preview. It has no session, composer or transcript.
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use base64::Engine;
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, StyledImage as _, Task, Window, div,
    prelude::FluentBuilder as _, px,
};
use jcode_desktop_model::markdown_file::{self, LinkTarget};
use jcode_sdk::api::FileReferencePreview;

use crate::code_editor::CodeEditor;
use crate::markdown;
use crate::panel::PanelSnapshot;
use crate::text_selection::{self, TextSelection};
use crate::theme::{Ink, Theme};

const MAX_MARKDOWN_PREVIEW_BYTES: usize = 2 * 1024 * 1024;

struct MarkdownFilePreview {
    visible: bool,
    scroll: ScrollHandle,
    document: markdown::FileDocument,
    revision: u64,
}

enum HostPreview {
    Document(markdown::FileDocument, Option<String>),
    Image(Arc<gpui::Image>),
}

fn code_preview(source: &mut String, text: &str) {
    for line in text.split_inclusive('\n') {
        source.push_str("    ");
        source.push_str(line);
    }
}

fn host_preview(
    preview: Result<FileReferencePreview, String>,
    markdown: bool,
    line: Option<usize>,
) -> HostPreview {
    let mut heading = None;
    let source = match preview {
        Ok(FileReferencePreview::Text { content }) if markdown && line.is_none() => content,
        Ok(FileReferencePreview::Text { content }) => {
            let mut source = String::new();
            if let Some(line) = line.filter(|&line| line > 0) {
                let offset = if line == 1 {
                    Some(0)
                } else {
                    content
                        .match_indices('\n')
                        .nth(line - 2)
                        .map(|(index, _)| index + 1)
                };
                if let Some(offset) = offset {
                    code_preview(&mut source, &content[..offset]);
                    let label = format!("Line {line}");
                    source.push_str(&format!("\n\n## {label}\n\n"));
                    code_preview(&mut source, &content[offset..]);
                    heading = Some(label);
                } else {
                    source.push_str(&format!("Line {line} is not present in this file.\n\n"));
                    code_preview(&mut source, &content);
                }
            } else {
                code_preview(&mut source, &content);
            }
            source
        }
        Ok(FileReferencePreview::Directory { entries, truncated }) => {
            let mut source = if entries.is_empty() {
                "No entries to display.\n".to_owned()
            } else {
                String::new()
            };
            for entry in entries {
                source.push_str("    ");
                source.extend(entry.path.chars().filter(|ch| !ch.is_control()));
                if entry.is_dir {
                    source.push('/');
                }
                source.push('\n');
            }
            if truncated {
                source.push_str("\nThis folder has more entries.\n");
            }
            source
        }
        Ok(FileReferencePreview::Image { media_type, data }) => {
            if let Some(format) = gpui::ImageFormat::from_mime_type(&media_type)
                && let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(data)
            {
                return HostPreview::Image(crate::image_cache::encoded(format, bytes));
            }
            "This image could not be decoded. Copy its path to open it on the session host."
                .to_owned()
        }
        Err(message) => message,
    };
    HostPreview::Document(markdown::FileDocument::parse(&source), heading)
}

pub(crate) struct FilePanel {
    path: PathBuf,
    remote: Option<crate::ui_actions::RemoteFileSource>,
    remote_bridge: Option<crate::harness::Bridge>,
    session_id: String,
    title: SharedString,
    working_dir: Option<String>,
    editor: Entity<CodeEditor>,
    loaded: bool,
    markdown: Option<MarkdownFilePreview>,
    image: Option<Arc<gpui::Image>>,
    pending_heading: Option<String>,
    preview_task: Option<Task<()>>,
    badge: Option<&'static str>,
    focus_handle: FocusHandle,
    selection: Entity<TextSelection>,
    surface_focused: bool,
}

impl FilePanel {
    pub(crate) fn normalize_remote_path(root: &Path, path: &Path) -> Option<PathBuf> {
        let mut relative = PathBuf::new();
        for component in path.strip_prefix(root).ok()?.components() {
            match component {
                std::path::Component::Normal(name) => relative.push(name),
                std::path::Component::CurDir => {}
                std::path::Component::ParentDir if relative.pop() => {}
                _ => return None,
            }
        }
        Some(root.join(relative))
    }
    pub(crate) fn session_id_for(path: &Path) -> String {
        format!("file://{}", path.display())
    }

    pub(crate) fn new(path: PathBuf, cx: &mut Context<Self>) -> Self {
        Self::new_inner(path, None, cx)
    }

    pub(crate) fn remote_id(path: &Path, remote: &crate::ui_actions::RemoteFileSource) -> String {
        format!("remote-file://{}", serde_json::json!([remote, path]))
    }

    pub(crate) fn parse_remote_id(
        id: &str,
    ) -> Option<(PathBuf, crate::ui_actions::RemoteFileSource)> {
        let (remote, path): (crate::ui_actions::RemoteFileSource, PathBuf) =
            serde_json::from_str(id.strip_prefix("remote-file://")?).ok()?;
        Some((path, remote))
    }

    pub(crate) fn new_remote(
        path: PathBuf,
        remote: crate::ui_actions::RemoteFileSource,
        bridge: crate::harness::Bridge,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new_inner(path, Some((remote, bridge)), cx)
    }

    fn new_inner(
        path: PathBuf,
        remote: Option<(crate::ui_actions::RemoteFileSource, crate::harness::Bridge)>,
        cx: &mut Context<Self>,
    ) -> Self {
        let title: SharedString = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string())
            .into();
        let working_dir = path.parent().map(|parent| parent.display().to_string());
        let is_markdown = markdown_file::is_markdown(&path);
        let supports_preview = is_markdown
            || path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("txt"));
        let editor = cx.new(|cx| CodeEditor::new(path.clone(), cx));
        cx.observe(&editor, |file: &mut Self, editor, cx| {
            let badge = editor.read(cx).badge();
            if file.badge != badge {
                file.badge = badge;
                cx.notify();
            }
        })
        .detach();
        let selection = cx.new(TextSelection::new_scoped);
        cx.observe(&selection, |_, _, cx| cx.notify()).detach();
        let requested = path.clone();
        if let Some((source, bridge)) = remote.clone() {
            let relative = requested
                .strip_prefix(&source.root)
                .ok()
                .and_then(|path| path.to_str())
                .map(str::to_owned);
            cx.spawn(async move |file, cx| {
                let line = source
                    .reference
                    .as_ref()
                    .and_then(|reference| reference.line);
                let content = if source.reference.is_some() {
                    bridge
                        .open_file_reference(
                            source.session_id,
                            requested.to_string_lossy().into_owned(),
                        )
                        .await
                } else {
                    match relative {
                        Some(path) => bridge
                            .read_file(
                                source.session_id,
                                source.root.to_string_lossy().into_owned(),
                                path,
                            )
                            .await
                            .map(|content| FileReferencePreview::Text { content })
                            .map_err(|error| format!("Could not open remote file: {error}")),
                        None => Err("File is outside the session working directory".to_owned()),
                    }
                };
                let preview = cx
                    .background_executor()
                    .spawn(async move { host_preview(content, is_markdown, line) })
                    .await;
                let _ = file.update(cx, |file, cx| {
                    file.loaded = true;
                    match preview {
                        HostPreview::Image(image) => file.image = Some(image),
                        HostPreview::Document(document, line_heading) => {
                            file.markdown = Some(MarkdownFilePreview {
                                visible: true,
                                scroll: ScrollHandle::new(),
                                document,
                                revision: 0,
                            });
                            if let Some(fragment) =
                                line_heading.or_else(|| file.pending_heading.take())
                            {
                                file.show_heading(&fragment, cx);
                            }
                        }
                    }
                    cx.notify();
                });
            })
            .detach();
        } else {
            cx.spawn(async move |file, cx| {
                let image_path = requested.clone();
                let image = cx
                    .background_executor()
                    .spawn(async move { local_image(&image_path) })
                    .await;
                if let Some(image) = image {
                    let _ = file.update(cx, |file, cx| {
                        file.image = Some(image);
                        file.loaded = true;
                        cx.notify();
                    });
                    return;
                }
                let (loaded, document) =
                    cx.background_executor()
                        .spawn(async move {
                            let loaded = jcode_desktop_model::text_buffer::load(&requested);
                            let document = loaded
                                .as_ref()
                                .ok()
                                .filter(|_| supports_preview)
                                .and_then(|file| {
                                    let snapshot = file.buffer.snapshot();
                                    (snapshot.byte_len() <= MAX_MARKDOWN_PREVIEW_BYTES)
                                        .then(|| markdown::FileDocument::parse(&snapshot.text()))
                                });
                            (loaded, document)
                        })
                        .await;
                let _ = file.update(cx, |file, cx| {
                    file.editor
                        .update(cx, |editor, cx| editor.set_loaded(loaded, cx));
                    file.loaded = true;
                    file.markdown = document.map(|document| MarkdownFilePreview {
                        visible: is_markdown,
                        scroll: ScrollHandle::new(),
                        document,
                        revision: 0,
                    });
                    if let Some(fragment) = file.pending_heading.take() {
                        file.show_heading(&fragment, cx);
                    }
                    cx.notify();
                });
            })
            .detach();
        }
        Self {
            session_id: remote
                .as_ref()
                .map(|(source, _)| Self::remote_id(&path, source))
                .unwrap_or_else(|| Self::session_id_for(&path)),
            remote_bridge: remote.as_ref().map(|(_, bridge)| bridge.clone()),
            remote: remote.map(|(source, _)| source),
            path,
            title,
            working_dir,
            editor,
            loaded: false,
            markdown: None,
            image: None,
            pending_heading: None,
            preview_task: None,
            badge: None,
            focus_handle: cx.focus_handle(),
            selection,
            surface_focused: false,
        }
    }

    pub(crate) fn session_id(&self) -> &str {
        &self.session_id
    }

    pub(crate) fn remote_bridge(&self) -> Option<crate::harness::Bridge> {
        self.remote_bridge.clone()
    }

    pub(crate) fn title(&self) -> &SharedString {
        &self.title
    }

    /// What a reload keeps of this panel: where it points, never its text.
    pub(crate) fn snapshot(&self) -> PanelSnapshot {
        PanelSnapshot::bare(&self.session_id, &self.title, self.working_dir.as_deref())
    }

    pub(crate) fn working_dir(&self) -> Option<&str> {
        self.working_dir.as_deref()
    }

    pub(crate) fn surface_focused(&self) -> bool {
        self.surface_focused
    }

    pub(crate) fn set_surface_focused(&mut self, focused: bool, cx: &mut Context<Self>) {
        if self.surface_focused != focused {
            self.surface_focused = focused;
            cx.notify();
        }
    }

    pub(crate) fn selection_focus_handle(&self, cx: &App) -> FocusHandle {
        self.selection.read(cx).focus_handle().clone()
    }

    pub(crate) fn panel_focus_handle(&self) -> &FocusHandle {
        &self.focus_handle
    }

    /// Where keys typed into this panel go: the editor while the source shows,
    /// the panel itself while the rendered preview does.
    pub(crate) fn input_focus_handle(&self, cx: &App) -> FocusHandle {
        if self.remote.is_some()
            || self
                .markdown
                .as_ref()
                .is_some_and(|preview| preview.visible)
        {
            self.focus_handle.clone()
        } else {
            self.editor.read(cx).focus_handle.clone()
        }
    }

    pub(crate) fn show_heading(&mut self, fragment: &str, cx: &mut Context<Self>) {
        if !self.loaded {
            self.pending_heading = Some(fragment.to_owned());
            return;
        }
        let Some(preview) = &mut self.markdown else {
            return;
        };
        let Some(index) = preview.document.heading_index(fragment) else {
            return;
        };
        preview.visible = true;
        preview.scroll.scroll_to_top_of_item(index);
        self.refresh_preview(cx);
        cx.notify();
    }

    /// Unsaved edits may veto closing.
    pub(crate) fn confirm_close(&self, cx: &mut App) -> bool {
        if self.remote.is_some() {
            return true;
        }
        self.editor
            .update(cx, |editor, cx| editor.confirm_close(cx))
    }

    fn render_markdown(
        &self,
        preview: &MarkdownFilePreview,
        window: &Window,
        cx: &Context<Self>,
    ) -> AnyElement {
        let base = self.path.parent().unwrap_or(Path::new("/")).to_path_buf();
        let selection = self.selection.clone();
        let owner = cx.entity().downgrade();
        let on_link = markdown::FileLinkHandler::for_document(
            base.clone(),
            self.path.clone(),
            self.remote.clone(),
            move |heading, cx| {
                let _ = owner.update(cx, |panel, cx| panel.show_heading(heading, cx));
            },
        );
        let remote = self.remote.is_some();
        let resolve_image = Rc::new(move |destination: &str| {
            if remote {
                return None;
            }
            let LinkTarget::Local { path, .. } = markdown_file::resolve(&base, destination)? else {
                return None;
            };
            Some(path)
        });
        div()
            .id("markdown-file")
            .relative()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .on_mouse_up(gpui::MouseButton::Left, {
                let selection = selection.clone();
                move |_, _, cx| {
                    selection.update(cx, |selection, cx| {
                        selection.finish();
                        cx.notify();
                    })
                }
            })
            .child(markdown::render_file(
                &preview.document,
                &selection,
                window,
                cx,
                markdown::FileRenderOptions {
                    scroll: preview.scroll.clone(),
                    on_link,
                    resolve_image,
                },
            ))
            .child(crate::scrollbar::vertical(
                &preview.scroll,
                "markdown-file-scrollbar",
            ))
            .into_any_element()
    }

    fn toggle_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(preview) = &mut self.markdown else {
            return;
        };
        if preview.visible {
            preview.visible = false;
            let focus = self.editor.read(cx).focus_handle.clone();
            window.focus(&focus, cx);
        } else {
            preview.visible = true;
            window.focus(&self.focus_handle, cx);
            self.refresh_preview(cx);
        }
        cx.notify();
    }

    fn refresh_preview(&mut self, cx: &mut Context<Self>) {
        let (Some(preview), Some((revision, snapshot))) =
            (&self.markdown, self.editor.read(cx).preview_snapshot())
        else {
            return;
        };
        if preview.revision == revision || self.preview_task.is_some() {
            return;
        }
        self.preview_task = Some(cx.spawn(async move |file, cx| {
            let document = cx
                .background_executor()
                .spawn(async move {
                    if snapshot.byte_len() > MAX_MARKDOWN_PREVIEW_BYTES {
                        markdown::FileDocument::parse(
                            "Preview unavailable for files larger than 2 MB.",
                        )
                    } else {
                        markdown::FileDocument::parse(&snapshot.text())
                    }
                })
                .await;
            let _ = file.update(cx, |file, cx| {
                file.preview_task = None;
                if let Some(preview) = &mut file.markdown {
                    preview.document = document;
                    preview.revision = revision;
                }
                if file
                    .markdown
                    .as_ref()
                    .is_some_and(|preview| preview.visible)
                {
                    file.refresh_preview(cx);
                }
                cx.notify();
            });
        }));
    }
}

impl Focusable for FilePanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

/// A local image file is shown, as one read from a session host is. The text
/// editor refuses it as binary.
fn local_image(path: &Path) -> Option<Arc<gpui::Image>> {
    let media_type = crate::input::file_drop::image_media_type(path)?;
    let format = gpui::ImageFormat::from_mime_type(media_type)?;
    Some(crate::image_cache::encoded(
        format,
        std::fs::read(path).ok()?,
    ))
}

impl Render for FilePanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _render_scope = crate::render_stats::scope("FilePanel");
        let path = self.path.display().to_string();
        let preview = self.markdown.as_ref().filter(|preview| preview.visible);
        let body = if let Some(image) = &self.image {
            div()
                .debug_selector(|| "file-image".into())
                .flex_1()
                .min_h_0()
                .p_3()
                .child(
                    gpui::img(crate::image_cache::source(image.clone()))
                        .size_full()
                        .object_fit(gpui::ObjectFit::Contain),
                )
                .into_any_element()
        } else if let Some(preview) = preview {
            self.render_markdown(preview, window, cx)
        } else if self.remote.is_some() {
            div()
                .flex_1()
                .child("Loading file from the session host…")
                .into_any_element()
        } else {
            div()
                .id("code-file-contents")
                .debug_selector(|| "code-file-contents".into())
                .flex_1()
                .min_h_0()
                .child(self.editor.clone())
                .into_any_element()
        };
        let contents = div()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .border_b_1()
                    .border_color(Theme::global().CODE_BORDER)
                    .bg(Theme::global().CODE_HEADER_BG)
                    .font_family(Theme::global().FONT_MONO)
                    .text_size(px(11.0))
                    .text_color(Theme::global().TEXT_DIM)
                    .overflow_hidden()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(text_selection::plain(
                                self.selection.clone(),
                                "code-file-path",
                                path,
                                window,
                                cx,
                            )),
                    )
                    .when_some(self.badge, |header, badge| {
                        header.child(
                            div()
                                .id("code-file-badge")
                                .debug_selector(|| "code-file-badge".into())
                                .flex_none()
                                .text_color(Theme::global().ACCENT)
                                .child(badge),
                        )
                    })
                    .when(
                        self.remote.as_ref().is_none_or(|source| {
                            !crate::harness::is_remote_session(&source.session_id)
                        }),
                        |header| {
                            header.child(crate::components::IconButton::reveal_file(&self.path))
                        },
                    )
                    .when(self.markdown.is_some() && self.remote.is_none(), |header| {
                        header.child(
                            div()
                                .id("toggle-file-preview")
                                .debug_selector(|| "toggle-file-preview".into())
                                .flex_none()
                                .rounded_full()
                                .px_3()
                                .py_1()
                                .font_family(Theme::global().FONT_UI)
                                .text_color(Theme::global().TEXT)
                                .bg(Theme::global().CODE_BG)
                                .hover(|style| style.bg(Theme::global().wash(Ink::Accent, 0.15)))
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.toggle_preview(window, cx)
                                }))
                                .child(if preview.is_some() {
                                    "Source"
                                } else {
                                    "Preview"
                                }),
                        )
                    }),
            )
            .child(body);
        div()
            .size_full()
            .track_focus(&self.focus_handle)
            .key_context("FileDocument")
            .on_action(cx.listener(|panel, _: &crate::code_editor::Save, _, cx| {
                if panel.remote.is_some() {
                    cx.stop_propagation();
                    return;
                }
                panel
                    .editor
                    .update(cx, |editor, cx| editor.save_to_disk(cx));
                cx.stop_propagation();
            }))
            .child(TextSelection::focus_scope(contents, &self.selection, cx))
            .into_any_element()
    }
}

#[cfg(test)]
mod remote_tests {
    use super::*;

    #[test]
    fn remote_identity_round_trips_and_paths_stay_under_root() {
        let source = crate::ui_actions::RemoteFileSource {
            session_id: "ssh://work/session%2Fone".into(),
            root: PathBuf::from("/work/project"),
            reference: None,
        };
        let path = PathBuf::from("/work/project/docs/note.md");
        let (restored_path, restored_source) =
            FilePanel::parse_remote_id(&FilePanel::remote_id(&path, &source)).unwrap();
        assert!(restored_source == source);
        assert_eq!(restored_path, path);
        assert_eq!(
            FilePanel::normalize_remote_path(
                &source.root,
                Path::new("/work/project/docs/../note.md")
            ),
            Some(PathBuf::from("/work/project/note.md"))
        );
        assert!(
            FilePanel::normalize_remote_path(
                &source.root,
                Path::new("/work/project/../outside.md")
            )
            .is_none()
        );
    }
}
