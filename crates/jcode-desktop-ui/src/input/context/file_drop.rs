//! Files selected in the native picker or dragged in from the file manager.
//! Images and videos attach inline. Other files are inserted as path references.
use super::*;
pub(crate) use jcode_desktop_model::prompt_media::image_media_type;
use jcode_desktop_model::prompt_media::{self, PromptFile};
use std::path::PathBuf;

/// Prompt text for referenced paths. Paths with spaces are quoted.
pub(crate) fn path_text(paths: &[PathBuf]) -> String {
    paths
        .iter()
        .map(|path| {
            let text = path.to_string_lossy();
            if text.chars().any(char::is_whitespace) {
                format!("\"{text}\"")
            } else {
                text.into_owned()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

impl PromptInput {
    /// Name files in the prompt without reading them. The agent opens a path
    /// with its own tools, so size, type and directories do not matter here.
    pub(super) fn reference_paths(
        &mut self,
        paths: &[PathBuf],
        announce: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if paths.is_empty() {
            return;
        }
        let mut text = path_text(paths);
        let before = self.content[..self.sel.cursor()].chars().next_back();
        if before.is_some_and(|c| !c.is_whitespace()) {
            text.insert(0, ' ');
        }
        text.push(' ');
        self.replace_text_in_range(None, &text, window, cx);
        if announce {
            self.attachment_notice = Some(match paths.len() {
                1 => "file path added".into(),
                count => format!("{count} file paths added").into(),
            });
        }
    }

    pub(crate) fn choose_files(&self, window: &mut Window, cx: &mut Context<Self>) {
        let selection = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Attach files".into()),
        });
        cx.spawn_in(window, async move |input, cx| {
            let result = selection.await;
            let _ = input.update_in(cx, |input, window, cx| match result {
                Ok(Ok(Some(paths))) => input.drop_files(&paths, window, cx),
                Ok(Ok(None)) => {}
                _ => {
                    input.attachment_notice =
                        Some("File picker unavailable. Drag files here instead.".into());
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Handle a native selection or a platform drop on the prompt or panel.
    pub fn drop_files(&mut self, paths: &[PathBuf], window: &mut Window, cx: &mut Context<Self>) {
        if self.model_menu_draft.is_some() {
            self.close_model_menu(cx);
        }
        let mut referenced = Vec::new();
        let mut error = None;
        let mut media_types = Vec::new();
        for path in paths {
            match prompt_media::load(path) {
                PromptFile::Video {
                    media_type,
                    encoded,
                } => {
                    self.attach_media(
                        AttachmentPayload::Video {
                            media_type: media_type.into(),
                            encoded: encoded.into(),
                        },
                        cx,
                    );
                    media_types.push(media_type);
                }
                PromptFile::RejectedVideo(reason) => error = Some(reason),
                PromptFile::Image { media_type, bytes } => {
                    match crate::clipboard_image::from_bytes(media_type.into(), bytes) {
                        Ok(image) => {
                            self.attach_image(image, cx);
                            media_types.push(media_type);
                        }
                        Err(_) => referenced.push(path.clone()),
                    }
                }
                PromptFile::Path => referenced.push(path.clone()),
            }
        }
        self.reference_paths(&referenced, media_types.is_empty(), window, cx);
        if let Some(reason) = error {
            self.attachment_notice = Some(reason.into());
        } else if let Some(count) = prompt_media::attachment_count(media_types.into_iter()) {
            self.attachment_notice = Some(format!("{count} attached").into());
        }
        window.focus(&self.focus_handle.clone(), cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn oversized_video_is_not_sent_as_a_path_and_existing_video_can_be_removed(
        cx: &mut gpui::TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let good = dir.path().join("short.mp4");
        std::fs::write(&good, b"clip").unwrap();
        let large = dir.path().join("long.mp4");
        std::fs::File::create(&large)
            .unwrap()
            .set_len(prompt_media::MAX_VIDEO_BYTES + 1)
            .unwrap();
        let (input, vcx) = cx.add_window_view(|_, cx| {
            PromptInput::new(cx, "test", |_, _, _, _| panic!("no prompt expected"))
        });
        input.update_in(vcx, |input, window, cx| {
            input.set_content("keep this draft".into(), cx);
            input.drop_files(&[large, good], window, cx);
            assert_eq!(input.content.as_ref(), "keep this draft[#image 1]");
            assert_eq!(input.attachments.len(), 1);
            assert!(matches!(
                &input.attachments[0].payload,
                AttachmentPayload::Video { media_type, .. } if media_type == "video/mp4"
            ));
            assert!(
                input
                    .attachment_notice
                    .as_deref()
                    .unwrap()
                    .contains("16 MiB")
            );
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("video-attachment").is_some());
        input.update(vcx, |input, cx| input.remove_attachment(0, cx));
        input.read_with(vcx, |input, _| {
            assert!(input.attachments.is_empty());
            assert!(input.attachment_notice.is_none());
            assert_eq!(input.content.as_ref(), "keep this draft");
        });
    }

    #[test]
    fn paths_with_spaces_are_quoted() {
        assert_eq!(
            path_text(&[PathBuf::from("/a/b.rs"), PathBuf::from("/my docs/c d.txt")]),
            "/a/b.rs \"/my docs/c d.txt\""
        );
    }
}
