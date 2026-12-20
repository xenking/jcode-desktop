use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui::{App, Window};
use jcode_desktop_model::markdown_file::{self, LinkTarget};
use jcode_desktop_model::probe_cache::ProbeCache;
use jcode_sdk::api::{FileReferenceKind, FileReferenceResolution, MAX_FILE_REFERENCES};

use crate::harness::Bridge;
use crate::ui_actions::{FileReferenceView, OpenDocumentFile, RemoteFileSource};

use super::parse::{Inline, InlineDestination, inline_file_mentions, link_style};

type Answer = Result<FileReferenceResolution, String>;

#[derive(Default)]
pub(crate) struct TranscriptReferenceCache(RefCell<Option<Rc<Queue>>>);

impl TranscriptReferenceCache {
    pub(crate) fn retry_failed_on_reconnect(&self) {
        if let Some(queue) = self.0.borrow().as_ref() {
            queue
                .connection_epoch
                .set(queue.connection_epoch.get().wrapping_add(1));
            queue.answers.borrow_mut().retain_answers(Result::is_ok);
        }
    }
}

struct Queue {
    session_id: String,
    base: PathBuf,
    answers: RefCell<ProbeCache<String, Answer>>,
    flushing: Cell<bool>,
    connection_epoch: Cell<u64>,
}

#[derive(Default)]
pub(super) struct ProjectedLinks {
    pub(super) links: Vec<(Range<usize>, InlineDestination)>,
    pub(super) unavailable: Vec<(Range<usize>, String)>,
}

impl ProjectedLinks {
    fn add(&mut self, range: Range<usize>, answer: Option<Answer>, fragment: Option<String>) {
        let message = match answer {
            Some(Ok(FileReferenceResolution::Found { path, kind, line })) => {
                self.links.push((range, InlineDestination::Reference { path, kind, line, fragment }));
                return;
            }
            Some(Ok(FileReferenceResolution::Missing)) => "File or folder not found on the session host. Ask the agent to check it and give its full path.".into(),
            Some(Ok(FileReferenceResolution::Ambiguous)) => "More than one file or folder matches. Ask the agent for the full path.".into(),
            Some(Err(message)) => message,
            None => return,
        };
        self.unavailable.push((range, message));
    }
}

pub(super) struct TranscriptFileLinks {
    session_id: String,
    bridge: Bridge,
    base: PathBuf,
    queue: Rc<Queue>,
}

fn local_file(reference: &str) -> Option<FileReferenceResolution> {
    let (path, line) = markdown_file::split_line(reference);
    let file = Path::new(path);
    if !file.is_absolute() || !jcode_desktop_model::fs_probe::is_file(file) {
        return None;
    }
    let kind = if jcode_desktop_model::prompt_media::image_media_type(file).is_some() {
        FileReferenceKind::Image
    } else {
        FileReferenceKind::Text
    };
    Some(FileReferenceResolution::Found {
        path: path.to_owned(),
        kind,
        line,
    })
}

impl Queue {
    async fn resolve_local_files(&self, pending: Vec<String>, cx: &gpui::AsyncApp) -> Vec<String> {
        if crate::harness::is_remote_session(&self.session_id)
            || !pending.iter().any(|key| Path::new(key).is_absolute())
        {
            return pending;
        }
        let (local, rest) = cx
            .background_executor()
            .spawn(async move {
                jcode_desktop_model::fs_probe::off_main(|| {
                    let mut local = Vec::new();
                    let mut rest = Vec::new();
                    for key in pending {
                        if let Some(answer) = local_file(&key) {
                            local.push((key, answer));
                        } else {
                            rest.push(key);
                        }
                    }
                    (local, rest)
                })
            })
            .await;
        if !local.is_empty() {
            for (key, answer) in local {
                self.answers.borrow_mut().fill(key, Ok(answer));
            }
            cx.update(App::refresh_windows);
        }
        rest
    }
}

impl TranscriptFileLinks {
    pub(super) fn new(
        session_id: String,
        bridge: Bridge,
        base: PathBuf,
        cache: &TranscriptReferenceCache,
    ) -> Self {
        let mut saved = cache.0.borrow_mut();
        if saved
            .as_ref()
            .is_none_or(|queue| queue.session_id != session_id || queue.base != base)
        {
            *saved = Some(Rc::new(Queue {
                session_id: session_id.clone(),
                base: base.clone(),
                answers: RefCell::new(ProbeCache::once_per_key()),
                flushing: Cell::new(false),
                connection_epoch: Cell::new(0),
            }));
        }
        let queue = saved.as_ref().expect("queue initialized").clone();
        Self {
            session_id,
            bridge,
            base,
            queue,
        }
    }

    fn lookup(&self, reference: &str, cx: &App) -> Option<Answer> {
        if reference.len() > 4096
            || self.base.as_os_str().is_empty() && !Path::new(reference).is_absolute()
        {
            return None;
        }
        let answer = self.queue.answers.borrow_mut().get(reference).cloned();
        if self.queue.answers.borrow().has_queued() && !self.queue.flushing.replace(true) {
            let queue = self.queue.clone();
            let session_id = self.session_id.clone();
            let bridge = self.bridge.clone();
            cx.spawn(async move |cx| {
                loop {
                    let pending = queue.answers.borrow_mut().take_queued();
                    if pending.is_empty() {
                        queue.flushing.set(false);
                        break;
                    }
                    let pending = queue.resolve_local_files(pending, cx).await;
                    let mut changed = false;
                    for batch in pending.chunks(MAX_FILE_REFERENCES) {
                        let epoch = queue.connection_epoch.get();
                        let replies = bridge
                            .resolve_file_references(session_id.clone(), batch.to_vec())
                            .await;
                        let mut answers = queue.answers.borrow_mut();
                        match replies {
                            Ok(replies) => {
                                for (reference, answer) in batch.iter().zip(replies) {
                                    changed |= answers.fill(reference.clone(), Ok(answer));
                                }
                            }
                            Err(error) if epoch == queue.connection_epoch.get() => {
                                for reference in batch {
                                    changed |= answers.fill(reference.clone(), Err(error.clone()));
                                }
                            }
                            Err(_) => {
                                for reference in batch {
                                    answers.cancel(reference);
                                }
                                changed = true;
                            }
                        }
                    }
                    if changed {
                        cx.update(App::refresh_windows);
                    }
                }
            })
            .detach();
        }
        answer
    }

    pub(super) fn project(&self, inline: &mut Inline, infer: bool, cx: &App) -> ProjectedLinks {
        let mut result = ProjectedLinks::default();
        let style = link_style();
        for (range, url) in &inline.links {
            let url = url
                .strip_prefix('<')
                .and_then(|url| url.strip_suffix('>'))
                .unwrap_or(url);
            if let Some(LinkTarget::Local { path, fragment }) =
                markdown_file::resolve(Path::new(""), url)
            {
                inline.highlights.retain(|(highlight_range, highlight)| {
                    highlight_range != range || highlight != &style
                });
                result.add(
                    range.clone(),
                    self.lookup(&path.to_string_lossy(), cx),
                    fragment,
                );
            } else {
                result
                    .links
                    .push((range.clone(), InlineDestination::Markdown(url.to_owned())));
            }
        }
        if infer {
            for (range, reference) in inline_file_mentions(inline) {
                result.add(range, self.lookup(reference, cx), None);
            }
        }
        result
    }

    pub(super) fn open(
        &self,
        path: &str,
        kind: FileReferenceKind,
        line: Option<usize>,
        fragment: Option<String>,
        window: &mut Window,
        cx: &mut App,
    ) {
        // A local session opens its own files in the native panel, which can edit
        // them. Only a remote host, or a kind the viewer cannot read, goes through
        // the host preview.
        let on_host = crate::harness::is_remote_session(&self.session_id)
            || kind == FileReferenceKind::Directory;
        window.dispatch_action(
            Box::new(OpenDocumentFile {
                path: PathBuf::from(path),
                fragment,
                remote: on_host.then(|| RemoteFileSource {
                    session_id: self.session_id.clone(),
                    root: self.base.clone(),
                    reference: Some(FileReferenceView { line }),
                }),
            }),
            cx,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, div};

    struct Transcript {
        links: Rc<super::super::FileLinkHandler>,
        selection: Entity<crate::text_selection::TextSelection>,
    }

    #[test]
    fn an_idle_transcript_does_not_queue_resolved_references_again() {
        let links = TranscriptFileLinks::new(
            "session_fixture".into(),
            crate::harness::spawn_inert(),
            PathBuf::from("/workspace"),
            &TranscriptReferenceCache::default(),
        );
        let mut answers = links.queue.answers.borrow_mut();
        assert_eq!(answers.get("note.md"), None);
        assert_eq!(answers.take_queued(), ["note.md"]);
        answers.fill("note.md".into(), Ok(FileReferenceResolution::Missing));

        jcode_desktop_model::fs_probe::advance_clock(std::time::Duration::from_secs(60));
        assert_eq!(
            answers.get("note.md"),
            Some(&Ok(FileReferenceResolution::Missing))
        );
        assert!(answers.take_queued().is_empty());
        assert_eq!(answers.get("new.md"), None);
        assert_eq!(answers.take_queued(), ["new.md"]);
    }

    #[test]
    fn reconnect_retries_transport_errors_but_keeps_resolved_references() {
        let cache = TranscriptReferenceCache::default();
        let links = TranscriptFileLinks::new(
            "session_fixture".into(),
            crate::harness::spawn_inert(),
            PathBuf::from("/workspace"),
            &cache,
        );
        {
            let mut answers = links.queue.answers.borrow_mut();
            answers.fill("retry.md".into(), Err("disconnected".into()));
            answers.fill("missing.md".into(), Ok(FileReferenceResolution::Missing));
            jcode_desktop_model::fs_probe::advance_clock(std::time::Duration::from_secs(60));
            assert!(matches!(answers.get("retry.md"), Some(Err(_))));
            assert!(answers.take_queued().is_empty());
        }
        cache.retry_failed_on_reconnect();
        let mut answers = links.queue.answers.borrow_mut();
        assert_eq!(answers.get("retry.md"), None);
        assert_eq!(
            answers.get("missing.md"),
            Some(&Ok(FileReferenceResolution::Missing))
        );
        assert_eq!(answers.take_queued(), ["retry.md"]);
    }

    impl Render for Transcript {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            super::super::with_file_link_handler(self.links.clone(), true, || {
                div().children(
                    [
                        "`note.md`",
                        "`missing.md`",
                        "[ambiguous](duplicate.md)",
                        "[Diagram](diagram.png)",
                        "`outside/`",
                        "[Second line](note.md:2)",
                    ]
                    .into_iter()
                    .map(|line| {
                        super::super::styled_line_layout(
                            line,
                            &self.selection,
                            line.into(),
                            window,
                            cx,
                            false,
                        )
                        .0
                    }),
                )
            })
        }
    }

    #[gpui::test]
    fn transcript_renderer_never_offers_a_dead_file_link(cx: &mut gpui::TestAppContext) {
        let links = super::super::FileLinkHandler::for_transcript(
            PathBuf::from("/workspace"),
            "session_fixture".into(),
            crate::harness::spawn_inert(),
            &TranscriptReferenceCache::default(),
        );
        let host = links.transcript.as_ref().unwrap();
        {
            let mut answers = host.queue.answers.borrow_mut();
            for (reference, kind, line) in [
                ("note.md", FileReferenceKind::Text, None),
                ("diagram.png", FileReferenceKind::Image, None),
                ("outside/", FileReferenceKind::Directory, None),
                ("note.md:2", FileReferenceKind::Text, Some(2)),
            ] {
                answers.fill(
                    reference.into(),
                    Ok(FileReferenceResolution::Found {
                        path: format!("/outside/{reference}"),
                        kind,
                        line,
                    }),
                );
            }
            answers.fill("missing.md".into(), Ok(FileReferenceResolution::Missing));
            answers.fill(
                "duplicate.md".into(),
                Ok(FileReferenceResolution::Ambiguous),
            );
        }
        let (_, window) = cx.add_window_view(|_, cx| Transcript {
            links,
            selection: cx.new(crate::text_selection::TextSelection::new),
        });
        window.run_until_parked();
        for selector in [
            "markdown-link:note.md",
            "markdown-link:Diagram",
            "markdown-link:outside/",
            "markdown-link:Second line",
        ] {
            assert!(window.debug_bounds(selector).is_some(), "{selector}");
        }
        for selector in ["markdown-link:missing.md", "markdown-link:ambiguous"] {
            assert!(window.debug_bounds(selector).is_none(), "{selector}");
        }
    }
}
