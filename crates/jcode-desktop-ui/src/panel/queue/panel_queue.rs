//! Prompts explicitly queued by Ctrl+Enter wait for the current turn to finish.
use super::*;

#[path = "panel_auto_poke.rs"]
mod auto_poke;
#[path = "queue_card.rs"]
mod card;
pub(in crate::panel) use auto_poke::{PokeCommand, PokeText};

/// Prompt attachments on the wire and back as submitted files.
pub(super) struct Files;

impl Files {
    pub(super) fn wire(
        files: &[crate::input::SubmittedAttachment],
    ) -> Vec<jcode_sdk::api::Attachment> {
        files
            .iter()
            .map(crate::input::SubmittedAttachment::wire)
            .collect()
    }

    pub(super) fn restorable(
        attachments: &[jcode_sdk::api::Attachment],
    ) -> Option<Vec<crate::input::SubmittedAttachment>> {
        attachments
            .iter()
            .map(|attachment| match attachment {
                jcode_sdk::api::Attachment::File {
                    name,
                    mime,
                    size,
                    data: Some(data),
                    path: None,
                } => Some(crate::input::SubmittedAttachment::File(
                    crate::input::SubmittedFile {
                        name: name.clone(),
                        mime: mime.clone(),
                        size: *size,
                        data: data.clone(),
                    },
                )),
                jcode_sdk::api::Attachment::PastedText {
                    text,
                    anchor: Some(anchor),
                } => Some(crate::input::SubmittedAttachment::Paste {
                    text: text.clone(),
                    anchor: Some(*anchor),
                }),
                _ => None,
            })
            .collect()
    }

    /// Files a local queue entry can hold: every attachment with inline bytes.
    pub(super) fn captured(
        attachments: &[jcode_sdk::api::Attachment],
    ) -> Vec<crate::input::SubmittedAttachment> {
        attachments
            .iter()
            .filter_map(|attachment| match attachment {
                jcode_sdk::api::Attachment::File {
                    name,
                    mime,
                    size,
                    data: Some(data),
                    ..
                } => Some(crate::input::SubmittedAttachment::File(
                    crate::input::SubmittedFile {
                        name: name.clone(),
                        mime: mime.clone(),
                        size: *size,
                        data: data.clone(),
                    },
                )),
                jcode_sdk::api::Attachment::PastedText {
                    text,
                    anchor: Some(anchor),
                } => Some(crate::input::SubmittedAttachment::Paste {
                    text: text.clone(),
                    anchor: Some(*anchor),
                }),
                _ => None,
            })
            .collect()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PromptQueue {
    // Never resume automatic work merely by restoring a window.
    #[serde(skip)]
    auto_poke: auto_poke::AutoPoke,
    prompts: Vec<QueuedPrompt>,
    #[serde(default)]
    pub(super) paused: bool,
    // Retry state must not survive a window restore or a user stop.
    #[serde(skip)]
    resume_after_retry: bool,
    #[serde(default)]
    pub(super) waiting_for_connection: bool,
    /// Prompts sent mid-turn as steering. The runtime holds them until the
    /// model can see them, so they show above the composer, not in the
    /// transcript, until `soft_interrupt_injected` says they were delivered.
    #[serde(default)]
    steered: Vec<QueuedPrompt>,
    /// Injection ids already observed on this connection, for replayed events.
    #[serde(skip)]
    delivered_ids: std::collections::HashSet<String>,
    /// Durable server state plus submissions not yet acknowledged in a snapshot.
    #[serde(skip)]
    remote: Vec<jcode_sdk::api::QueuedPrompt>,
    #[serde(skip)]
    remote_supported: bool,
    #[serde(skip)]
    remote_mutations_supported: bool,
    #[serde(skip)]
    remote_removing: std::collections::HashSet<String>,
    /// Unacknowledged sends the user deleted, kept until the runtime settles
    /// their removal. A late acknowledgement or a reload must not bring them back.
    #[serde(default)]
    remote_cancelled: Vec<jcode_sdk::api::QueuedPrompt>,
    #[serde(skip)]
    queued_edit: Option<QueuedPromptEditState>,
    #[serde(skip)]
    remote_editing_supported: bool,
    #[serde(default)]
    pending_remote: Vec<jcode_sdk::api::QueuedPrompt>,
    /// Previously selected prompts that might already have been consumed.
    /// Missing from a queue snapshot is not a delivery receipt.
    #[serde(default)]
    uncertain_remote: Vec<jcode_sdk::api::QueuedPrompt>,
    #[serde(skip)]
    pub(super) replay_pending_on_connect: bool,
    /// Count matching history rows at submission, for lost-ack reconciliation.
    #[serde(default)]
    pending_remote_history_counts: std::collections::HashMap<String, usize>,
    #[serde(default)]
    remote_failures: std::collections::HashMap<String, String>,
    #[serde(skip)]
    rollout_hold: Option<jcode_sdk::api::RolloutAdmissionHold>,
    /// The user asked for "Send all now" while the session was reconnecting.
    /// The intent survives the outage and runs as soon as the queue is back,
    /// instead of leaving a permanent error on screen.
    #[serde(skip)]
    send_all_on_connect: bool,
    #[serde(skip)]
    send_now_generation: u64,
    /// The latest Send now request that names each prompt. Its escalation
    /// timer owns the prompt; an older timer for the same prompt stands down.
    #[serde(skip)]
    send_now_pending: std::collections::HashMap<String, u64>,
    #[serde(default)]
    default_after_yield: bool,
    #[serde(skip)]
    pub(in crate::panel) card_menu: Option<String>,
    #[serde(skip)]
    card_expanded: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct QueuedPrompt {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    legacy_steer_id: Option<String>,
    content: String,
    images: Vec<(String, String)>,
    #[serde(default)]
    files: Vec<crate::input::SubmittedAttachment>,
    #[serde(default)]
    active_skill: Option<String>,
    #[serde(default = "default_follow_up")]
    after_yield: bool,
    #[serde(default)]
    fifo_queue: bool,
    /// Sent with plain Enter over a visible queue: deliver this prompt now,
    /// as soon as it can reach the runtime, without promoting the others.
    #[serde(default)]
    send_now: bool,
}

const PENDING_ACK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);
const PENDING_ACK_TIMEOUT_REASON: &str =
    "The runtime has not confirmed this message yet. Retry asks again without sending it twice.";

fn new_queued_prompt_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT_ID: AtomicU64 = AtomicU64::new(0);
    format!(
        "desktop-{}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos(),
        NEXT_ID.fetch_add(1, Ordering::Relaxed)
    )
}

fn default_follow_up() -> bool {
    true
}

struct Delivery;

impl Delivery {
    fn mode(after_yield: bool, fifo_queue: bool) -> jcode_sdk::api::QueuedPromptMode {
        if fifo_queue {
            jcode_sdk::api::QueuedPromptMode::Queue
        } else if after_yield {
            jcode_sdk::api::QueuedPromptMode::AfterYield
        } else {
            jcode_sdk::api::QueuedPromptMode::Steer
        }
    }

    fn combine(
        prompts: Vec<QueuedPrompt>,
    ) -> (
        String,
        Vec<(String, String)>,
        Vec<crate::input::SubmittedAttachment>,
    ) {
        let mut content = Vec::new();
        let mut images = Vec::new();
        let mut files = Vec::new();
        for mut prompt in prompts {
            let mut text = prompt.content;
            for n in (1..=prompt.images.len()).rev() {
                text = text.replace(
                    &format!("[#image {n}]"),
                    &format!("[#image {}]", n + images.len()),
                );
                text = text.replace(
                    &format!("[image {n}]"),
                    &format!("[image {}]", n + images.len()),
                );
            }
            for file in &mut prompt.files {
                let crate::input::SubmittedAttachment::Paste {
                    anchor: Some(anchor),
                    ..
                } = file
                else {
                    continue;
                };
                let marker = jcode_session_types::paste_marker(*anchor);
                if content.iter().any(|prior: &String| prior.contains(&marker)) {
                    let next = (1..)
                        .find(|n| {
                            let candidate = jcode_session_types::paste_marker(*n);
                            !text.contains(&candidate)
                                && !content.iter().any(|prior| prior.contains(&candidate))
                        })
                        .expect("an unused paste anchor");
                    text = text.replacen(&marker, &jcode_session_types::paste_marker(next), 1);
                    *anchor = next;
                }
            }
            content.push(text);
            images.extend(prompt.images);
            files.extend(prompt.files);
        }
        (content.join("\n\n"), images, files)
    }
}

#[derive(Clone, Debug, PartialEq)]
enum QueueEditTarget {
    Local(usize),
    Remote(String),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum QueueEditPhase {
    Editing,
    Saving,
    /// The daemon could not take the edit. The text stays in the editor with
    /// this neutral note, so nothing typed is lost.
    Recovered(&'static str),
}

/// One queued message open for editing inside its own queue row.
#[derive(Clone, Debug, PartialEq)]
struct QueuedPromptEditState {
    target: QueueEditTarget,
    input: Entity<PromptInput>,
    phase: QueueEditPhase,
    active_skill: Option<String>,
    after_yield: bool,
    fifo_queue: bool,
}

impl Panel {
    pub(crate) fn set_queue_mutations_supported(
        &mut self,
        supported: bool,
        cx: &mut Context<Self>,
    ) {
        self.prompt_queue.remote_mutations_supported = supported;
        self.retry_cancelled_removals();
        cx.notify();
    }

    pub(crate) fn set_queue_editing_supported(&mut self, supported: bool, cx: &mut Context<Self>) {
        self.prompt_queue.remote_editing_supported = supported;
        cx.notify();
    }

    /// The inline queue editor has keyboard focus.
    pub(super) fn queue_editor_focused(&self, window: &Window, cx: &App) -> bool {
        self.prompt_queue
            .queued_edit
            .as_ref()
            .is_some_and(|edit| edit.input.read(cx).is_focused(window))
    }

    /// Esc in the inline editor first closes an attachment preview it opened.
    pub(super) fn queue_editor_has_preview(&self, cx: &App) -> bool {
        self.prompt_queue
            .queued_edit
            .as_ref()
            .is_some_and(|edit| edit.input.read(cx).has_open_preview())
    }

    /// Up in an empty composer opens the newest queued message for editing in
    /// its own row. The composer keeps focus-free and its draft untouched.
    pub(super) fn queue_recall_prev(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.prompt_queue.queued_edit.is_some()
            || !self.input.read(cx).is_focused(window)
            || !self.input.read(cx).is_blank()
        {
            return false;
        }
        if !self.prompt_queue.prompts.is_empty() {
            self.edit_local_queued_prompt(self.prompt_queue.prompts.len() - 1, window, cx);
        } else if self.prompt_queue.remote_editing_supported && !self.prompt_queue.remote.is_empty()
        {
            self.begin_queued_prompt_edit(self.prompt_queue.remote.len() - 1, window, cx);
        } else {
            return false;
        }
        true
    }

    /// Open a daemon-queued message for editing in its row. The daemon holds
    /// it so it cannot be delivered mid-edit; it keeps its slot and mode.
    pub(super) fn begin_queued_prompt_edit(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(prompt) = self.prompt_queue.remote.get(index).cloned() else {
            return;
        };
        let after_yield = prompt.mode == jcode_sdk::api::QueuedPromptMode::AfterYield;
        self.open_queue_editor(
            QueueEditTarget::Remote(prompt.client_id),
            (prompt.content, prompt.images, prompt.attachments),
            (
                prompt.active_skill,
                after_yield,
                prompt.mode == jcode_sdk::api::QueuedPromptMode::Queue,
            ),
            Some(window),
            cx,
        );
    }

    /// Open a locally held message for editing in its row. It stays in the
    /// queue at the same index; the local queue waits until the edit ends.
    pub(super) fn edit_local_queued_prompt(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(prompt) = self.prompt_queue.prompts.get(index).cloned() else {
            return;
        };
        self.open_queue_editor(
            QueueEditTarget::Local(index),
            (prompt.content, prompt.images, Files::wire(&prompt.files)),
            (prompt.active_skill, prompt.after_yield, prompt.fifo_queue),
            Some(window),
            cx,
        );
    }

    #[allow(clippy::type_complexity)]
    fn open_queue_editor(
        &mut self,
        target: QueueEditTarget,
        (content, images, attachments): (
            String,
            Vec<(String, String)>,
            Vec<jcode_sdk::api::Attachment>,
        ),
        (active_skill, after_yield, fifo_queue): (Option<String>, bool, bool),
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        if self.prompt_queue.queued_edit.is_some() {
            return;
        }
        let input = cx.new(|cx| PromptInput::queued_editor(content, images, attachments, cx));
        if let Some(window) = window {
            window.focus(&input.read(cx).editor_focus(), cx);
            let reveal = self.queue_edit_anchor.clone();
            window.on_next_frame(move |window, cx| reveal.scroll_to(window, cx));
        }
        if let QueueEditTarget::Remote(prompt_id) = &target {
            self.set_queue_edit_hold(prompt_id, true);
        }
        self.prompt_queue.card_menu = None;
        self.prompt_queue.card_expanded = None;
        self.prompt_queue.queued_edit = Some(QueuedPromptEditState {
            target,
            input,
            phase: QueueEditPhase::Editing,
            active_skill,
            after_yield,
            fifo_queue,
        });
        cx.notify();
    }

    /// Enter or Save: replace the message in place, applying its chosen mode.
    pub(super) fn save_queued_prompt_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = self.prompt_queue.queued_edit.as_mut() else {
            return;
        };
        if matches!(edit.phase, QueueEditPhase::Recovered(_)) {
            self.requeue_recovered_edit(window, cx);
            return;
        }
        if edit.phase != QueueEditPhase::Editing {
            return;
        }
        let (content, images, attachments) = edit.input.read(cx).queued_edit_payload();
        if content.trim().is_empty() && images.is_empty() && attachments.is_empty() {
            return;
        }
        let after_yield = edit.after_yield;
        let fifo_queue = edit.fifo_queue;
        match edit.target.clone() {
            QueueEditTarget::Remote(prompt_id) => {
                edit.phase = QueueEditPhase::Saving;
                let mode = if fifo_queue {
                    jcode_sdk::api::QueuedPromptMode::Queue
                } else if after_yield {
                    jcode_sdk::api::QueuedPromptMode::AfterYield
                } else {
                    jcode_sdk::api::QueuedPromptMode::Steer
                };
                if self
                    .prompt_queue
                    .remote
                    .iter()
                    .any(|prompt| prompt.client_id == prompt_id && prompt.mode != mode)
                {
                    self.set_remote_queue_mode(&prompt_id, mode);
                }
                self.bridge.send(Command::EditQueuedPrompt {
                    session_id: self.session_id.clone(),
                    prompt_id,
                    content,
                    images,
                    attachments,
                });
            }
            QueueEditTarget::Local(index) => {
                self.prompt_queue.queued_edit = None;
                if let Some(prompt) = self.prompt_queue.prompts.get_mut(index) {
                    prompt.content = content;
                    prompt.images = images;
                    prompt.after_yield = after_yield;
                    prompt.fifo_queue = fifo_queue;
                    prompt.files = Files::captured(&attachments);
                }
                self.resume_local_queue_after_edit(cx);
            }
        }
        self.focus_input(window, cx);
        cx.notify();
    }

    /// Esc or Cancel: leave the row exactly as it was and release the hold.
    pub(super) fn cancel_queued_prompt_edit(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(edit) = self
            .prompt_queue
            .queued_edit
            .take_if(|edit| edit.phase != QueueEditPhase::Saving)
        else {
            return false;
        };
        match edit.target {
            QueueEditTarget::Remote(id) if edit.phase == QueueEditPhase::Editing => {
                self.set_queue_edit_hold(&id, false)
            }
            QueueEditTarget::Remote(_) => {}
            QueueEditTarget::Local(_) => self.resume_local_queue_after_edit(cx),
        }
        self.focus_input(window, cx);
        cx.notify();
        true
    }

    /// The edited message could not replace the queued one (it was already
    /// delivered, or the save failed). Queue the edited text as a new message.
    fn requeue_recovered_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.queue_connection_ready() || !self.prompt_queue.remote_supported {
            return;
        }
        let Some(edit) = self.prompt_queue.queued_edit.take() else {
            return;
        };
        let (content, images, attachments) = edit.input.read(cx).queued_edit_payload();
        if content.trim().is_empty() && images.is_empty() && attachments.is_empty() {
            self.prompt_queue.queued_edit = Some(edit);
            return;
        }
        self.send_remote_prompt_with_attachments(
            content,
            images,
            attachments,
            Delivery::mode(edit.after_yield, edit.fifo_queue),
            edit.active_skill,
            cx,
        );
        self.focus_input(window, cx);
    }

    fn set_queue_edit_hold(&self, prompt_id: &str, editing: bool) {
        self.bridge.send(Command::SetQueuedPromptEditing {
            session_id: self.session_id.clone(),
            prompt_id: prompt_id.to_owned(),
            editing,
        });
    }

    /// The panel is closing: let the daemon deliver the message again.
    pub(crate) fn release_queue_edit_hold(&mut self) {
        if let Some(edit) = self.prompt_queue.queued_edit.take()
            && let QueueEditTarget::Remote(id) = edit.target
            && edit.phase == QueueEditPhase::Editing
        {
            self.set_queue_edit_hold(&id, false);
        }
    }

    fn resume_local_queue_after_edit(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.prompt_queue.send_all_on_connect) {
            self.interrupt_all_queued_prompts(cx);
        } else {
            self.send_queued_prompts(cx);
        }
    }

    fn local_edit_index(&self) -> Option<usize> {
        match self.prompt_queue.queued_edit.as_ref()?.target {
            QueueEditTarget::Local(index) => Some(index),
            QueueEditTarget::Remote(_) => None,
        }
    }

    /// Keep a local edit pointing at the same message after another local
    /// message left the queue.
    fn local_queue_removed(&mut self, removed: usize) {
        if let Some(QueuedPromptEditState {
            target: QueueEditTarget::Local(index),
            ..
        }) = self.prompt_queue.queued_edit.as_mut()
            && removed < *index
        {
            *index -= 1;
        }
    }

    fn local_queue_swapped(&mut self, a: usize, b: usize) {
        if let Some(QueuedPromptEditState {
            target: QueueEditTarget::Local(index),
            ..
        }) = self.prompt_queue.queued_edit.as_mut()
        {
            if *index == a {
                *index = b;
            } else if *index == b {
                *index = a;
            }
        }
    }

    /// Outcome of saving a daemon row. A rejection keeps the edited text in
    /// the row with a neutral note instead of losing it.
    pub(crate) fn queued_prompt_edited(
        &mut self,
        prompt_id: &str,
        result: Result<jcode_sdk::api::QueuedPromptEditOutcome, String>,
        cx: &mut Context<Self>,
    ) {
        use jcode_sdk::api::QueuedPromptEditOutcome::*;
        let Some(edit) = self.prompt_queue.queued_edit.as_mut().filter(|edit| {
            edit.phase == QueueEditPhase::Saving
                && matches!(&edit.target, QueueEditTarget::Remote(id) if id == prompt_id)
        }) else {
            return;
        };
        match result {
            Ok(Edited) => self.prompt_queue.queued_edit = None,
            Ok(InFlight | AlreadyDelivered) => {
                edit.phase = QueueEditPhase::Recovered(
                    "This message was already sent, so it was not changed. Your edits are still here.",
                )
            }
            Ok(NotFound) => {
                edit.phase = QueueEditPhase::Recovered(
                    "This message is no longer in the queue. Your edits are still here.",
                )
            }
            Err(_) => {
                edit.phase = QueueEditPhase::Recovered(
                    "The change could not be confirmed. Your edits are still here.",
                );
                // The hold may still be in place if the request never landed.
                self.set_queue_edit_hold(prompt_id, false);
            }
        }
        cx.notify();
    }

    /// Keep an open editor consistent with a fresh daemon snapshot: re-take a
    /// hold the daemon dropped with a lost connection, and keep the text with
    /// a note if the message left the queue before the edit was saved.
    fn sync_queued_edit_snapshot(&mut self, cx: &mut Context<Self>) {
        let Some(QueuedPromptEditState {
            target: QueueEditTarget::Remote(id),
            phase,
            ..
        }) = self.prompt_queue.queued_edit.as_mut()
        else {
            return;
        };
        if *phase != QueueEditPhase::Editing {
            return;
        }
        match self
            .prompt_queue
            .remote
            .iter()
            .find(|prompt| &prompt.client_id == id)
        {
            Some(prompt) if !prompt.editing => {
                let id = id.clone();
                self.set_queue_edit_hold(&id, true);
            }
            Some(_) => {}
            None => {
                *phase = QueueEditPhase::Recovered(
                    "This message was sent before your edit. Your edits are still here.",
                );
                cx.notify();
            }
        }
    }

    pub(crate) fn queue_removal_settled(
        &mut self,
        prompt: jcode_sdk::api::QueuedPrompt,
        edit: bool,
        result: Result<jcode_sdk::api::QueuedPromptRemovalOutcome, String>,
        cx: &mut Context<Self>,
    ) {
        self.prompt_queue.remote_removing.remove(&prompt.client_id);
        if result.is_ok()
            && let Some(index) = self
                .prompt_queue
                .remote_cancelled
                .iter()
                .position(|cancelled| cancelled.client_id == prompt.client_id)
        {
            self.prompt_queue.remote_cancelled.remove(index);
            self.prompt_queue
                .remote
                .retain(|p| p.client_id != prompt.client_id);
            cx.notify();
            return;
        }
        let files = if edit {
            match Files::restorable(&prompt.attachments) {
                Some(files) => files,
                None => {
                    self.items.push(Item::error("The queued message contains unsupported attachments and could not be restored. Check the conversation before retrying.".into()));
                    cx.notify();
                    return;
                }
            }
        } else {
            Vec::new()
        };
        match result {
            Ok(jcode_sdk::api::QueuedPromptRemovalOutcome::Removed) => {
                self.prompt_queue
                    .remote
                    .retain(|p| p.client_id != prompt.client_id);
                if edit {
                    self.active_skill = prompt.active_skill.clone();
                    self.input.update(cx, |input, cx| {
                        input.recall_prompt(&prompt.content, prompt.images, cx);
                        input.append_queued_files(files, cx);
                    });
                }
            }
            Ok(outcome) => self.items.push(Item::error(format!(
                "Could not remove queued message: {outcome:?}"
            ))),
            Err(reason) => {
                if edit {
                    self.active_skill = prompt.active_skill.clone();
                    self.input.update(cx, |input, cx| {
                        input.recall_prompt(&prompt.content, prompt.images, cx);
                        input.append_queued_files(files, cx);
                    });
                    self.items.push(Item::error(format!("Queue removal could not be confirmed: {reason}. A copy is in the composer; check whether the original was delivered before sending.")));
                } else {
                    self.items.push(Item::error(format!(
                        "Queue removal could not be confirmed: {reason}"
                    )));
                }
            }
        }
        cx.notify();
    }

    fn remove_remote_card_prompt(
        &mut self,
        prompt: jcode_sdk::api::QueuedPrompt,
        edit: bool,
        cx: &mut Context<Self>,
    ) {
        if edit && Files::restorable(&prompt.attachments).is_none() {
            self.items.push(Item::error("This queued message has attachments that cannot be edited here; it remains queued.".into()));
            cx.notify();
            return;
        }
        if self.prompt_queue.remote_mutations_supported
            && self
                .prompt_queue
                .remote_removing
                .insert(prompt.client_id.clone())
        {
            self.bridge.send(Command::RemoveQueuedPrompt {
                session_id: self.session_id.clone(),
                prompt,
                edit,
            });
            self.prompt_queue.card_menu = None;
            cx.notify();
        }
    }

    /// Delete a send the runtime has not acknowledged. The removal reaches the
    /// session worker after the original send, so an accepted copy is removed.
    fn cancel_pending_remote_prompt(&mut self, client_id: &str, cx: &mut Context<Self>) {
        let queue = &mut self.prompt_queue;
        let Some(index) = queue
            .pending_remote
            .iter()
            .position(|prompt| prompt.client_id == client_id)
        else {
            return;
        };
        let prompt = queue.pending_remote.remove(index);
        queue.remote_failures.remove(client_id);
        queue.pending_remote_history_counts.remove(client_id);
        queue.send_now_pending.remove(client_id);
        queue.remote_cancelled.push(prompt.clone());
        self.remove_remote_card_prompt(prompt, false, cx);
        cx.notify();
    }

    /// Ask again to remove every cancelled send whose removal is not settled.
    /// A send the runtime never received settles as `NotFound`.
    fn retry_cancelled_removals(&mut self) {
        let queue = &mut self.prompt_queue;
        if !queue.remote_mutations_supported {
            return;
        }
        for prompt in &queue.remote_cancelled {
            if queue.remote_removing.insert(prompt.client_id.clone()) {
                self.bridge.send(Command::RemoveQueuedPrompt {
                    session_id: self.session_id.clone(),
                    prompt: prompt.clone(),
                    edit: false,
                });
            }
        }
    }

    /// A send the runtime has not acknowledged in time offers Retry. The
    /// runtime deduplicates by client id, so asking again never sends twice.
    fn watch_pending_ack(&self, client_id: String, cx: &mut Context<Self>) {
        cx.spawn(async move |panel, cx| {
            cx.background_executor().timer(PENDING_ACK_TIMEOUT).await;
            let _ = panel.update(cx, |this, cx| {
                if this
                    .prompt_queue
                    .pending_remote
                    .iter()
                    .any(|prompt| prompt.client_id == client_id)
                {
                    this.prompt_queue
                        .remote_failures
                        .entry(client_id)
                        .or_insert_with(|| PENDING_ACK_TIMEOUT_REASON.into());
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Delivery receipts in stored history settle sends whose acknowledgement
    /// was lost: the history row already shows the prompt.
    pub(in crate::panel) fn settle_history_receipts(
        &mut self,
        messages: &[jcode_sdk::HistoryMessage],
    ) {
        let delivered: HashSet<String> = messages
            .iter()
            .filter_map(|message| message.id.as_deref()?.split_once("queued:"))
            .filter_map(|(_, receipt)| {
                serde_json::Deserializer::from_str(receipt)
                    .into_iter::<Vec<String>>()
                    .next()?
                    .ok()
            })
            .flatten()
            .collect();
        if delivered.is_empty() {
            return;
        }
        let queue = &mut self.prompt_queue;
        let settled: Vec<String> = queue
            .uncertain_remote
            .extract_if(.., |prompt| delivered.contains(&prompt.client_id))
            .chain(
                queue
                    .pending_remote
                    .extract_if(.., |prompt| delivered.contains(&prompt.client_id)),
            )
            .map(|prompt| prompt.client_id)
            .collect();
        for id in settled {
            queue.remote_failures.remove(&id);
            queue.pending_remote_history_counts.remove(&id);
            queue.send_now_pending.remove(&id);
            queue.delivered_ids.insert(id);
        }
    }

    fn reorder_remote_card_prompt(&mut self, index: usize, up: bool) {
        let mut order: Vec<String> = self
            .prompt_queue
            .remote
            .iter()
            .map(|p| p.client_id.clone())
            .collect();
        let other = if up {
            index.checked_sub(1)
        } else {
            (index + 1 < order.len()).then_some(index + 1)
        };
        if self.prompt_queue.remote_mutations_supported
            && let Some(other) = other
        {
            order.swap(index, other);
            self.bridge.send(Command::ReorderQueuedPrompts {
                session_id: self.session_id.clone(),
                order,
            });
        }
    }

    pub(crate) fn queue_prompt_failed(
        &mut self,
        client_id: &str,
        reason: String,
        cx: &mut Context<Self>,
    ) {
        if self
            .prompt_queue
            .pending_remote
            .iter()
            .chain(&self.prompt_queue.remote)
            .any(|prompt| prompt.client_id == client_id)
        {
            self.prompt_queue
                .remote_failures
                .insert(client_id.to_owned(), reason);
            cx.notify();
        }
    }

    pub(crate) fn queue_interrupt_missing(&mut self, ids: &[String], cx: &mut Context<Self>) {
        let queue = &mut self.prompt_queue;
        queue.uncertain_remote.extend(
            queue
                .remote
                .extract_if(.., |prompt| ids.contains(&prompt.client_id)),
        );
        queue.uncertain_remote.extend(
            queue
                .pending_remote
                .extract_if(.., |prompt| ids.contains(&prompt.client_id)),
        );
        for id in ids {
            queue.send_now_pending.remove(id);
            queue.remote_failures.remove(id);
        }
        cx.notify();
    }

    pub(crate) fn default_send_after_yield(&self) -> bool {
        self.prompt_queue.default_after_yield
    }

    pub(crate) fn set_default_send_after_yield(
        &mut self,
        after_yield: bool,
        cx: &mut Context<Self>,
    ) {
        self.prompt_queue.default_after_yield = after_yield;
        cx.notify();
    }

    /// Replace a missing/evicted runtime session in place with a pending draft
    /// while preserving focus, composer text, attachments, and unaccepted sends.
    pub(crate) fn heal_missing_session(
        &mut self,
        request_id: String,
        working_dir: Option<String>,
        unaccepted_files: &mut Vec<(String, Vec<jcode_sdk::api::Attachment>)>,
        cx: &mut Context<Self>,
    ) -> String {
        let mut pending_indices: Vec<usize> = self.pending_users.drain(..).collect();
        pending_indices.sort_unstable();
        pending_indices.dedup();
        let pending_set: HashSet<usize> = pending_indices.iter().copied().collect();

        let mut remove = HashSet::new();
        let mut rescued = Vec::new();
        for user_index in pending_indices {
            let Some(Item::User(content)) = self.items.get(user_index) else {
                continue;
            };
            remove.insert(user_index);
            let mut images = Vec::new();
            let mut next = user_index + 1;
            while !pending_set.contains(&next) {
                match self.items.get(next) {
                    Some(Item::Image(image))
                        if image.source == jcode_sdk::RenderedImageSource::UserInput =>
                    {
                        images.push((image.media_type.clone(), image.data.clone()));
                        remove.insert(next);
                        next += 1;
                    }
                    _ => break,
                }
            }
            let files = unaccepted_files
                .iter()
                .position(|(sent, _)| sent.as_str() == content.as_str())
                .map(|offset| Files::captured(&unaccepted_files.remove(offset).1))
                .unwrap_or_else(|| {
                    content
                        .pastes()
                        .iter()
                        .map(|paste| crate::input::SubmittedAttachment::Paste {
                            text: paste.text.clone(),
                            anchor: paste.anchor,
                        })
                        .collect()
                });
            rescued.push(QueuedPrompt {
                legacy_steer_id: None,
                content: content.to_string(),
                images,
                files,
                active_skill: self.active_skill.clone(),
                after_yield: true,
                fifo_queue: false,
                send_now: false,
            });
        }
        for (index, item) in self.items.iter().enumerate() {
            if matches!(item, Item::Stopped(notice) if notice.provisional) {
                remove.insert(index);
            }
        }
        if !remove.is_empty() {
            let old_items = std::mem::take(&mut *self.items);
            let mut new_items = Vec::with_capacity(old_items.len().saturating_sub(remove.len()));
            let mut remap = HashMap::new();
            for (old_index, item) in old_items.into_iter().enumerate() {
                if !remove.contains(&old_index) {
                    let new_index = new_items.len();
                    remap.insert(old_index, new_index);
                    new_items.push(item);
                }
            }
            *self.items = new_items;
            self.accepted_users = std::mem::take(&mut self.accepted_users)
                .into_iter()
                .filter_map(|(old_index, at)| remap.get(&old_index).map(|&idx| (idx, at)))
                .collect();
            self.user_times = std::mem::take(&mut self.user_times)
                .into_iter()
                .filter_map(|(old, at)| remap.get(&old).map(|&new| (new, at)))
                .collect();
            self.transcript_measurements.invalidate();
        }
        rescued.append(&mut self.prompt_queue.steered);
        self.prompt_queue.remote.clear();
        self.prompt_queue.replay_pending_on_connect = !self.prompt_queue.pending_remote.is_empty();
        if !rescued.is_empty() {
            rescued.append(&mut self.prompt_queue.prompts);
            self.prompt_queue.prompts = rescued;
        }
        if !self.prompt_queue.prompts.is_empty() {
            self.prompt_queue.waiting_for_connection = true;
            self.prompt_queue.paused = false;
            self.prompt_queue.resume_after_retry = false;
        }
        let previous = std::mem::replace(&mut self.session_id, request_id);
        if let Some(dir) = working_dir {
            self.working_dir = Some(dir);
        }
        self.finish_response();
        self.status = "Starting fresh session…".into();
        self.history_loaded = false;
        self.reconnect_response = None;
        self.disconnected_output = None;
        self.restored_transcript = false;
        self.provisional_items = 0;
        self.provisional_task = None;
        self.awaiting_persisted = false;
        if self.items.is_empty() && custom_session_title(&previous, self.title.as_ref()).is_none() {
            self.title = "New session".into();
        }
        self.input
            .update(cx, |input, cx| input.set_pending_session(true, cx));
        cx.notify();
        previous
    }

    pub(crate) fn has_queued_prompts(&self) -> bool {
        !self.prompt_queue.prompts.is_empty()
            || !self.prompt_queue.remote.is_empty()
            || !self.prompt_queue.pending_remote.is_empty()
    }

    pub(crate) fn has_visible_queued_prompts(&self) -> bool {
        self.has_queued_prompts() || !self.prompt_queue.steered.is_empty()
    }

    /// Prompts handed to the runtime as steering and not yet delivered.
    #[cfg(test)]
    pub(crate) fn steered_prompt_count(&self) -> usize {
        self.prompt_queue.steered.len()
            + self
                .prompt_queue
                .remote
                .iter()
                .chain(&self.prompt_queue.pending_remote)
                .filter(|prompt| prompt.mode == jcode_sdk::api::QueuedPromptMode::Steer)
                .count()
    }

    /// True when a send goes to a turn that is already running, so the model
    /// only sees it at its next safe point. Before a turn is acknowledged the
    /// prompt still echoes at once, as it always did.
    fn send_is_steering(&self) -> bool {
        self.activity_active() || !self.pending_users.is_empty()
    }

    /// Delivered: the steered prompts become ordinary user messages.
    fn take_delivered_steers(
        &mut self,
        client_ids: &[String],
        legacy_delivery: bool,
    ) -> Vec<QueuedPrompt> {
        self.prompt_queue
            .steered
            .extract_if(.., |prompt| {
                prompt
                    .legacy_steer_id
                    .as_ref()
                    .map_or(legacy_delivery, |id| {
                        legacy_delivery || client_ids.contains(id)
                    })
            })
            .collect()
    }

    pub(crate) fn note_steer_submitted(&mut self, id: &str, cx: &mut Context<Self>) {
        if self
            .prompt_queue
            .steered
            .iter()
            .any(|p| p.legacy_steer_id.as_deref() == Some(id))
        {
            self.status = "running".into();
            cx.notify();
        }
    }

    fn push_user_prompt(
        &mut self,
        content: String,
        images: Vec<(String, String)>,
        attachments: Vec<jcode_sdk::api::Attachment>,
    ) {
        let index = self.items.len();
        self.items
            .push(Item::User(super::items::UserPrompt::from_wire(
                content,
                attachments,
            )));
        self.stamp_user(index);
        self.items.extend(
            images.into_iter().map(|(media_type, data)| {
                Item::Image(TranscriptImage::new(media_type, data, None))
            }),
        );
        self.stick_to_bottom = true;
        self.transcript_list.scroll_to_end();
    }

    /// Screenshot fixture: `JCODE_DESKTOP_SCREENSHOT_QUEUED=N` seeds N messages
    /// the runtime has not delivered yet, so the queued rows can be looked at
    /// offline in the real app. `round` labels later seeds, because the demo
    /// turn delivers an earlier round into the transcript and identical text in
    /// both places would read as a duplication bug.
    pub(crate) fn seed_screenshot_queued(&mut self, count: usize, round: usize) {
        const SAMPLES: [&str; 3] = [
            "also update the changelog before you finish",
            "and re-run the desktop tests after that",
            "ping me when the build is green",
        ];
        self.prompt_queue.remote_mutations_supported = true;
        self.prompt_queue.remote_editing_supported = true;
        for index in 0..count {
            let sample = SAMPLES[index % SAMPLES.len()];
            self.prompt_queue.remote.push(jcode_sdk::api::QueuedPrompt {
                active_skill: None,
                client_id: format!("screenshot-{round}-{index}"),
                content: if round == 0 {
                    sample.to_string()
                } else {
                    format!("{sample} (round {})", round + 1)
                },
                images: Vec::new(),
                attachments: Vec::new(),
                mode: if index % 2 == 0 {
                    jcode_sdk::api::QueuedPromptMode::Steer
                } else {
                    jcode_sdk::api::QueuedPromptMode::AfterYield
                },
                editing: false,
            });
        }
    }

    pub(super) fn seed_screenshot_expanded_queue_image(&mut self, image: (String, String)) {
        self.prompt_queue.remote.push(jcode_sdk::api::QueuedPrompt {
            active_skill: None,
            client_id: "screenshot-image".into(),
            content: "[image]".into(),
            images: vec![image],
            attachments: vec![],
            mode: jcode_sdk::api::QueuedPromptMode::Steer,
            editing: false,
        });
        self.prompt_queue.card_expanded = Some("remote-screenshot-image".into());
    }

    /// Screenshot fixture: open the first seeded row in its inline editor,
    /// with a multi-line message, a screenshot, a file sent by path and a
    /// file sent inline, as a user would see it while editing.
    pub(crate) fn seed_screenshot_queue_edit(&mut self, cx: &mut Context<Self>) {
        const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAABgAAAAQCAIAAACDRijCAAAAKElEQVR42mN4tioADbnlnUBDxKhhGMYGkacNU81wNmg0HY2mIyoYBADRwYUfM0edPAAAAABJRU5ErkJggg==";
        let Some(prompt) = self.prompt_queue.remote.first_mut() else {
            return;
        };
        prompt.content = "Compare the layout in [#image 1] with the spec, then:\n- fix the spacing in the header\n- keep the footer as it is\n- check the log for the crash".into();
        prompt.images = vec![("image/png".into(), PNG.into())];
        prompt.attachments = vec![
            jcode_sdk::api::Attachment::File {
                name: "crash.log".into(),
                mime: "text/plain".into(),
                size: 48_213,
                data: None,
                path: Some("/tmp/crash.log".into()),
            },
            jcode_sdk::api::Attachment::File {
                name: "spec.md".into(),
                mime: "text/markdown".into(),
                size: 11,
                data: Some("IyBTcGVjCgpPSwo=".into()),
                path: None,
            },
        ];
        let prompt = prompt.clone();
        let after_yield = prompt.mode == jcode_sdk::api::QueuedPromptMode::AfterYield;
        self.open_queue_editor(
            QueueEditTarget::Remote(prompt.client_id),
            (prompt.content, prompt.images, prompt.attachments),
            (
                prompt.active_skill,
                after_yield,
                prompt.mode == jcode_sdk::api::QueuedPromptMode::Queue,
            ),
            None,
            cx,
        );
    }

    pub(super) fn pause_queue_for_stop(&mut self) {
        self.prompt_queue.paused = true;
        self.prompt_queue.resume_after_retry = false;
        self.prompt_queue.auto_poke.stop();
    }

    pub(crate) fn submit_or_queue(
        &mut self,
        content: String,
        images: Vec<(String, String)>,
        queued: bool,
        cx: &mut Context<Self>,
    ) {
        self.submit_or_queue_with_files(content, images, Vec::new(), queued, cx);
    }

    pub(crate) fn submit_skill_invocation(
        &mut self,
        name: String,
        arguments: String,
        images: Vec<(String, String)>,
        files: Vec<crate::input::SubmittedAttachment>,
        cx: &mut Context<Self>,
    ) {
        let arguments = arguments.trim_start();
        let content = if arguments.is_empty() {
            format!("/skill:{name}")
        } else {
            format!("/skill:{name} {arguments}")
        };
        self.submit_or_queue_with_files(content, images, files, true, cx);
    }

    fn last_turn_hit_cache_pause(&self) -> bool {
        use super::error_row::is_cache_pause_message;

        self.items
            .iter()
            .rev()
            .take_while(|item| !matches!(item, Item::User(_)))
            .any(|item| match item {
                Item::Error(row) => row.is_cache_pause(),
                Item::Stopped(notice) => {
                    notice.shows_error()
                        && !notice.provisional
                        && is_cache_pause_message(&notice.detail)
                }
                _ => false,
            })
    }

    pub(crate) fn submit_or_queue_with_files(
        &mut self,
        content: String,
        images: Vec<(String, String)>,
        files: Vec<crate::input::SubmittedAttachment>,
        queued: bool,
        cx: &mut Context<Self>,
    ) {
        let has_content = !content.trim().is_empty() || !images.is_empty() || !files.is_empty();
        if has_content {
            self.request_deferred_session(cx);
        }
        let after_cache_pause = !queued
            && self.turn_outcome == Some(turn::TurnOutcome::Error)
            && self.last_turn_hit_cache_pause();
        if !queued
            && has_content
            && (after_cache_pause
                || (self.prompt_queue.paused
                    && matches!(
                        self.turn_outcome,
                        Some(turn::TurnOutcome::Error | turn::TurnOutcome::Stopped)
                    )
                    && (!self.has_visible_queued_prompts()
                        || (images.is_empty() && files.is_empty()))))
            && self.prompt_queue.remote_supported
            && self.queue_connection_ready()
            && self.history_loaded
            && !self.activity_active()
            && self.pending_users.is_empty()
        {
            // Start a new turn without promoting the old queue or scheduling
            // a fallback Cancel for a turn that already ended.
            self.send_composer_prompt_with_files(content, images, files, after_cache_pause, cx);
            cx.notify();
            return;
        }
        if !queued && !has_content && self.has_visible_queued_prompts() {
            self.interrupt_all_queued_prompts(cx);
            return;
        }
        let queued = queued || self.has_visible_queued_prompts();
        if self.active_skill.is_some() && !self.prompt_queue.remote_supported {
            if !self.is_pending_session()
                && self.history_loaded
                && !self.activity_active()
                && self.pending_users.is_empty()
                && !self.has_visible_queued_prompts()
                && !self.prompt_queue.waiting_for_connection
            {
                self.send_composer_prompt_with_files(content, images, files, false, cx);
            } else {
                self.prompt_queue.prompts.push(QueuedPrompt {
                    legacy_steer_id: None,
                    content,
                    images,
                    files,
                    active_skill: self.active_skill.clone(),
                    after_yield: true,
                    fifo_queue: queued,
                    send_now: false,
                });
                self.prompt_queue.paused = false;
                self.send_queued_prompts(cx);
            }
            cx.notify();
            return;
        }

        if self.prompt_queue.remote_supported
            && !self.is_pending_session()
            && !self.prompt_queue.waiting_for_connection
        {
            self.send_remote_prompt_with_files(
                content,
                images,
                files,
                Delivery::mode(self.prompt_queue.default_after_yield, queued),
                self.active_skill.clone(),
                cx,
            );
            return;
        }
        let waiting_for_bootstrap = !self.prompt_queue.remote_supported && !self.history_loaded;
        if self.is_pending_session()
            || self.prompt_queue.waiting_for_connection
            || waiting_for_bootstrap
            || self.has_visible_queued_prompts()
            || (queued && (self.activity_active() || !self.pending_users.is_empty()))
        {
            self.prompt_queue.waiting_for_connection |=
                self.is_pending_session() || waiting_for_bootstrap;
            self.prompt_queue.prompts.push(QueuedPrompt {
                legacy_steer_id: None,
                content,
                images,
                files,
                active_skill: self.active_skill.clone(),
                after_yield: queued || self.prompt_queue.default_after_yield,
                fifo_queue: queued,
                send_now: false,
            });
            self.prompt_queue.paused = false;
            self.send_queued_prompts(cx);
        } else {
            self.send_composer_prompt_with_files(content, images, files, false, cx);
        }
        cx.notify();
    }

    fn set_remote_queue_mode(&self, client_id: &str, mode: jcode_sdk::api::QueuedPromptMode) {
        self.bridge.send(Command::SetQueuedPromptMode {
            session_id: self.session_id.clone(),
            client_id: client_id.to_owned(),
            mode,
        });
    }

    fn queued_remote_sendable(&self, prompt: &jcode_sdk::api::QueuedPrompt) -> bool {
        !prompt.editing
            && !self.prompt_queue.remote_removing.contains(&prompt.client_id)
            && !self.prompt_queue.queued_edit.as_ref().is_some_and(|edit| {
                matches!(&edit.target, QueueEditTarget::Remote(id) if *id == prompt.client_id)
            })
    }

    fn send_remote_queue_row(
        &mut self,
        client_id: &str,
        mode: jcode_sdk::api::QueuedPromptMode,
        cx: &mut Context<Self>,
    ) {
        use jcode_sdk::api::QueuedPromptMode::{AfterYield, Queue, Steer};
        if !self.queue_connection_ready()
            || !self.prompt_queue.remote.iter().any(|prompt| {
                prompt.client_id == client_id
                    && prompt.mode == mode
                    && self.queued_remote_sendable(prompt)
            })
        {
            return;
        }
        self.prompt_queue.remote_failures.remove(client_id);
        match mode {
            AfterYield | Queue => self.set_remote_queue_mode(client_id, Steer),
            Steer => self.bridge.send(Command::InterruptQueuedPrompt {
                session_id: self.session_id.clone(),
                client_id: client_id.to_owned(),
            }),
        }
        cx.notify();
    }

    fn send_local_queue_row(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.local_edit_index() == Some(index) || !self.queue_connection_ready() {
            return;
        }
        let Some(prompt) = self.prompt_queue.prompts.get_mut(index) else {
            return;
        };
        if prompt.after_yield || prompt.fifo_queue {
            prompt.after_yield = false;
            prompt.fifo_queue = false;
            cx.notify();
        } else {
            self.send_queued_prompt_now(index, cx);
        }
    }

    fn interrupt_queue_section(
        &mut self,
        mode: jcode_sdk::api::QueuedPromptMode,
        cx: &mut Context<Self>,
    ) {
        if !self.queue_connection_ready() {
            return;
        }
        if !self.prompt_queue.remote_supported
            && mode == jcode_sdk::api::QueuedPromptMode::Queue
            && self.local_edit_index().is_none()
            && self
                .prompt_queue
                .prompts
                .iter()
                .filter(|p| p.fifo_queue)
                .all(|p| p.active_skill.is_none())
        {
            let mut prompts = Vec::new();
            let mut index = 0;
            while index < self.prompt_queue.prompts.len() {
                if !self.prompt_queue.prompts[index].fifo_queue {
                    index += 1;
                    continue;
                }
                let prompt = self.prompt_queue.prompts.remove(index);
                self.local_queue_removed(index);
                prompts.push(prompt);
            }
            if !prompts.is_empty() {
                let (content, images, files) = Delivery::combine(prompts);
                self.prompt_queue.paused = false;
                self.send_prompt_with_skill_files(content, images, files, None, false, cx);
                cx.notify();
            }
            return;
        }
        let mut ids = Vec::new();
        for prompt in self
            .prompt_queue
            .remote
            .iter()
            .chain(&self.prompt_queue.pending_remote)
        {
            if prompt.mode == mode
                && self.queued_remote_sendable(prompt)
                && !ids.contains(&prompt.client_id)
            {
                ids.push(prompt.client_id.clone());
            }
        }
        let mut index = 0;
        while let Some(prompt) = self.prompt_queue.prompts.get(index) {
            if Delivery::mode(prompt.after_yield, prompt.fifo_queue) != mode
                || self.local_edit_index() == Some(index)
            {
                index += 1;
                continue;
            }
            if self.prompt_queue.remote_supported {
                let prompt = self.prompt_queue.prompts.remove(index);
                self.local_queue_removed(index);
                ids.push(self.send_remote_prompt_with_files(
                    prompt.content,
                    prompt.images,
                    prompt.files,
                    Delivery::mode(prompt.after_yield, prompt.fifo_queue),
                    prompt.active_skill,
                    cx,
                ));
            } else {
                let before = self.prompt_queue.prompts.len();
                self.send_queued_prompt_now(index, cx);
                index += usize::from(self.prompt_queue.prompts.len() == before);
            }
        }
        self.interrupt_queued_prompts(ids, cx);
    }

    fn interrupt_all_queued_prompts(&mut self, cx: &mut Context<Self>) {
        if self.is_pending_session() || self.queue_transport_lost() {
            self.prompt_queue.send_all_on_connect = true;
            cx.notify();
            return;
        }
        self.prompt_queue.paused = false;
        // Local prompts must reach the daemon queue before the batch
        // interrupt can name them. The batch covers prompts marked to send
        // now, so the flush must not interrupt them separately.
        if !self.prompt_queue.prompts.is_empty() {
            self.flush_local_queue(cx, true);
        }
        if !self.prompt_queue.prompts.is_empty() {
            self.prompt_queue.send_all_on_connect = true;
            cx.notify();
            return;
        }
        let mut ids = Vec::new();
        for prompt in self
            .prompt_queue
            .remote
            .iter()
            .chain(&self.prompt_queue.pending_remote)
        {
            if self.queued_remote_sendable(prompt) && !ids.contains(&prompt.client_id) {
                ids.push(prompt.client_id.clone());
            }
        }
        self.prompt_queue.send_all_on_connect = false;
        if ids.is_empty() {
            // Nothing daemon-owned to interrupt: a legacy runtime already got
            // the prompts through the ordinary send above.
            cx.notify();
            return;
        }
        self.interrupt_queued_prompts(ids, cx);
    }

    /// Interrupt exactly these daemon-owned prompts, and escalate to a turn
    /// cancel if they are still blocked two seconds later.
    fn interrupt_queued_prompts(&mut self, ids: Vec<String>, cx: &mut Context<Self>) {
        self.request_queue_interrupt(ids, false, cx);
    }

    fn request_queue_interrupt(
        &mut self,
        ids: Vec<String>,
        refresh_first: bool,
        cx: &mut Context<Self>,
    ) {
        if ids.is_empty() {
            return;
        }
        for id in &ids {
            self.prompt_queue.remote_failures.remove(id);
        }
        self.prompt_queue.send_now_generation =
            self.prompt_queue.send_now_generation.wrapping_add(1);
        let generation = self.prompt_queue.send_now_generation;
        for id in &ids {
            self.prompt_queue
                .send_now_pending
                .insert(id.clone(), generation);
        }
        let pending_ids = ids.clone();
        self.bridge.send(Command::InterruptQueuedPrompts {
            session_id: self.session_id.clone(),
            ids,
            refresh_first,
        });
        cx.spawn(async move |panel, cx| {
            cx.background_executor().timer(std::time::Duration::from_secs(2)).await;
            let _ = panel.update(cx, |this, cx| {
                let owned: Vec<_> = pending_ids
                    .into_iter()
                    .filter(|id| this.prompt_queue.send_now_pending.get(id) == Some(&generation))
                    .collect();
                for id in &owned {
                    this.prompt_queue.send_now_pending.remove(id);
                }
                let remaining: Vec<_> = owned.into_iter().filter(|id| {
                    !this.prompt_queue.delivered_ids.contains(id)
                        && !this.prompt_queue.remote_failures.contains_key(id)
                        && this.prompt_queue.remote.iter().chain(&this.prompt_queue.pending_remote)
                            .any(|p| &p.client_id == id && this.queued_remote_sendable(p))
                }).collect();
                if !remaining.is_empty() && this.prompt_queue.rollout_hold.is_none() && this.activity_active() {
                    let reason = "Delivery is still blocked. Escalating cancellation; retry Send now if it remains queued.".to_string();
                    for id in remaining { this.prompt_queue.remote_failures.insert(id, reason.clone()); }
                    this.bridge.send(Command::Cancel { session_id: this.session_id.clone() });
                    cx.notify();
                }
            });
        }).detach();
        cx.notify();
    }

    fn send_remote_prompt_with_files(
        &mut self,
        content: String,
        images: Vec<(String, String)>,
        files: Vec<crate::input::SubmittedAttachment>,
        mode: jcode_sdk::api::QueuedPromptMode,
        active_skill: Option<String>,
        cx: &mut Context<Self>,
    ) -> String {
        self.send_remote_prompt_with_attachments(
            content,
            images,
            Files::wire(&files),
            mode,
            active_skill,
            cx,
        )
    }

    /// Hand a prompt to the daemon queue and return its client id.
    fn send_remote_prompt_with_attachments(
        &mut self,
        content: String,
        images: Vec<(String, String)>,
        attachments: Vec<jcode_sdk::api::Attachment>,
        mode: jcode_sdk::api::QueuedPromptMode,
        active_skill: Option<String>,
        cx: &mut Context<Self>,
    ) -> String {
        if !self.activity_active() {
            self.prompt_queue.paused = false;
            self.prompt_queue.auto_poke.start(self.items.len());
        }
        self.prepare_prompt(&content);
        let id = new_queued_prompt_id();
        let prompt = jcode_sdk::api::QueuedPrompt {
            active_skill: if content.starts_with("/skill:") {
                None
            } else {
                active_skill
            },
            client_id: id,
            content,
            images,
            attachments,
            mode,
            editing: false,
        };
        let history_count = self
            .items
            .iter()
            .filter(|item| matches!(item, Item::User(text) if text == &prompt.content))
            .count();
        self.prompt_queue
            .pending_remote_history_counts
            .insert(prompt.client_id.clone(), history_count);
        self.prompt_queue.pending_remote.push(prompt.clone());
        let id = prompt.client_id.clone();
        self.bridge.send(Command::QueuePrompt {
            session_id: self.session_id.clone(),
            prompt,
        });
        self.watch_pending_ack(id.clone(), cx);
        crate::sounds::play(crate::sounds::Cue::Sent, cx);
        cx.notify();
        id
    }

    fn send_composer_prompt_with_files(
        &mut self,
        content: String,
        images: Vec<(String, String)>,
        files: Vec<crate::input::SubmittedAttachment>,
        resume_cache_pause: bool,
        cx: &mut Context<Self>,
    ) {
        self.prompt_queue.paused = false;
        // A new prompt means the user has moved on from what they searched for.
        self.search_terms.clear();
        self.prompt_queue.auto_poke.start(self.items.len());
        self.send_prompt_with_skill_files(
            content,
            images,
            files,
            self.active_skill.clone(),
            resume_cache_pause,
            cx,
        );
    }

    pub(super) fn send_prompt(
        &mut self,
        content: String,
        images: Vec<(String, String)>,
        cx: &mut Context<Self>,
    ) {
        self.send_prompt_with_skill(content, images, self.active_skill.clone(), cx);
    }

    fn send_prompt_with_skill(
        &mut self,
        content: String,
        images: Vec<(String, String)>,
        active_skill: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.send_prompt_with_skill_files(content, images, Vec::new(), active_skill, false, cx);
    }

    fn send_prompt_with_skill_files(
        &mut self,
        content: String,
        images: Vec<(String, String)>,
        files: Vec<crate::input::SubmittedAttachment>,
        active_skill: Option<String>,
        resume_cache_pause: bool,
        cx: &mut Context<Self>,
    ) {
        if content.starts_with("/skill:") {
            self.send_remote_prompt_with_files(
                content,
                images,
                files,
                jcode_sdk::api::QueuedPromptMode::Queue,
                None,
                cx,
            );
            return;
        }
        let steering = self.send_is_steering();
        let client_id =
            (steering && !resume_cache_pause && active_skill.is_none()).then(new_queued_prompt_id);
        if resume_cache_pause {
            self.bridge.send(Command::SendAfterCachePause {
                session_id: self.session_id.clone(),
                content: content.clone(),
                images: images.clone(),
                attachments: Files::wire(&files),
                skill: active_skill,
            });
        } else if let Some(skill) = active_skill {
            self.bridge.send(Command::SendSkill {
                session_id: self.session_id.clone(),
                content: content.clone(),
                images: images.clone(),
                attachments: Files::wire(&files),
                skill,
            });
        } else {
            self.bridge.send(Command::Send {
                client_id: client_id.clone(),
                session_id: self.session_id.clone(),
                content: content.clone(),
                images: images.clone(),
                attachments: Files::wire(&files),
            });
        }
        self.prepare_prompt(&content);
        let image_base = self.session_image_base;
        if steering {
            // Not delivered yet: show it as queued, and let the transcript
            // take it once the model has seen it.
            self.prompt_queue.steered.push(QueuedPrompt {
                legacy_steer_id: client_id,
                content,
                images,
                files,
                active_skill: None,
                after_yield: false,
                fifo_queue: false,
                send_now: false,
            });
            crate::sounds::play(crate::sounds::Cue::Sent, cx);
            return;
        }
        let index = self.items.len();
        self.items
            .push(Item::User(super::items::UserPrompt::from_wire(
                content,
                Files::wire(&files),
            )));
        self.stamp_user(index);
        let mut image_number = image_base;
        self.items
            .extend(images.into_iter().map(|(media_type, data)| {
                let mut image = TranscriptImage::new(media_type, data, None);
                if !image.is_video() {
                    image_number = image_number.saturating_add(1);
                    image.provisional_image_ordinal = Some(image_number);
                }
                Item::Image(image)
            }));
        self.pending_users.push_back(index);
        crate::sounds::play(crate::sounds::Cue::Sent, cx);
        self.stick_to_bottom = true;
        self.transcript_list.scroll_to_end();
    }

    fn prepare_prompt(&mut self, content: &str) {
        if !self.items.iter().any(|item| matches!(item, Item::User(_)))
            && custom_session_title(&self.session_id, self.title.as_ref()).is_none()
            && let Some(title) = first_prompt_title(&super::voice::tag::strip(content).0)
        {
            self.title = title.into();
        }
        if let Some(layout) = &mut self.startup_layout {
            layout.committed = true;
        }
    }

    pub(super) fn observe_prompt_queue(&mut self, event: &ApiEvent, cx: &mut Context<Self>) {
        let sender = match event {
            ApiEvent::SoftInterruptInjected { author, .. } => author
                .as_ref()
                .and_then(jcode_session_types::MessageAuthor::label),
            _ => None,
        };
        let prompt_delivery = matches!(event, ApiEvent::SoftInterruptInjected { display_role, .. }
            if display_role.is_none() || sender.is_some());
        let human_injection = prompt_delivery && sender.is_none();
        let users_before = human_injection.then(|| {
            self.items
                .iter()
                .filter(|item| matches!(item, Item::User(_)))
                .count()
        });
        // One injection may combine prompts from this window and other clients.
        // In that case only the daemon's combined content preserves every prompt.
        let mixed_delivery = match event {
            ApiEvent::SoftInterruptInjected {
                client_ids,
                content: Some(_),
                ..
            } if human_injection => client_ids.iter().any(|id| {
                !self.prompt_queue.delivered_ids.contains(id)
                    && !self
                        .prompt_queue
                        .remote
                        .iter()
                        .chain(&self.prompt_queue.pending_remote)
                        .chain(&self.prompt_queue.uncertain_remote)
                        .any(|prompt| &prompt.client_id == id)
                    && !self
                        .prompt_queue
                        .steered
                        .iter()
                        .any(|prompt| prompt.legacy_steer_id.as_ref() == Some(id))
            }),
            _ => false,
        };
        let mut mixed_images = Vec::new();
        let mut mixed_attachments = Vec::new();
        match event {
            ApiEvent::RolloutAdmission { hold, .. } => {
                if hold.is_some() {
                    // These timers can only diagnose a turn that failed to
                    // stop. A daemon admission hold has no turn to cancel.
                    self.prompt_queue.send_now_pending.clear();
                }
                self.prompt_queue.rollout_hold.clone_from(hold);
            }
            ApiEvent::QueuedPrompts { prompts, .. } => {
                self.prompt_queue.remote_supported = true;
                let queue = &mut self.prompt_queue;
                queue
                    .uncertain_remote
                    .retain(|pending| !prompts.iter().any(|p| p.client_id == pending.client_id));
                // A snapshot may arrive before the corresponding receipt or
                // interrupt reply. Keep the selected payload until we know.
                queue
                    .uncertain_remote
                    .extend(queue.remote.extract_if(.., |prompt| {
                        queue.send_now_pending.contains_key(&prompt.client_id)
                            && !prompts.iter().any(|p| p.client_id == prompt.client_id)
                    }));
                self.prompt_queue.remote_failures.retain(|id, _| {
                    prompts.iter().any(|p| &p.client_id == id)
                        || self
                            .prompt_queue
                            .pending_remote
                            .iter()
                            .any(|p| &p.client_id == id)
                });
                self.prompt_queue
                    .pending_remote
                    .retain(|pending| !prompts.iter().any(|p| p.client_id == pending.client_id));
                self.prompt_queue
                    .pending_remote_history_counts
                    .retain(|id, _| {
                        self.prompt_queue
                            .pending_remote
                            .iter()
                            .chain(&self.prompt_queue.uncertain_remote)
                            .any(|prompt| &prompt.client_id == id)
                    });
                self.prompt_queue.remote = prompts
                    .iter()
                    .filter(|prompt| {
                        !self.prompt_queue.delivered_ids.contains(&prompt.client_id)
                            && !self
                                .prompt_queue
                                .remote_cancelled
                                .iter()
                                .any(|cancelled| cancelled.client_id == prompt.client_id)
                    })
                    .cloned()
                    .collect();
                self.retry_cancelled_removals();
                if std::mem::take(&mut self.prompt_queue.replay_pending_on_connect) {
                    for prompt in self.prompt_queue.pending_remote.clone() {
                        self.prompt_queue.remote_failures.remove(&prompt.client_id);
                        self.watch_pending_ack(prompt.client_id.clone(), cx);
                        self.bridge.send(Command::QueuePrompt {
                            session_id: self.session_id.clone(),
                            prompt,
                        });
                    }
                }
                self.sync_queued_edit_snapshot(cx);
                self.queue_reconnected(cx);
            }
            ApiEvent::SoftInterruptInjected {
                client_ids, point, ..
            } if prompt_delivery && !client_ids.is_empty() => {
                let queue = &mut self.prompt_queue;
                let delivered: Vec<_> = queue
                    .remote
                    .extract_if(.., |prompt| client_ids.contains(&prompt.client_id))
                    .chain(
                        queue
                            .pending_remote
                            .extract_if(.., |prompt| client_ids.contains(&prompt.client_id)),
                    )
                    .chain(
                        queue
                            .uncertain_remote
                            .extract_if(.., |prompt| client_ids.contains(&prompt.client_id)),
                    )
                    .collect();
                if !delivered.is_empty() {
                    self.flush_reasoning();
                    self.flush_streaming();
                }
                for prompt in delivered {
                    self.prompt_queue.remote_failures.remove(&prompt.client_id);
                    // A retry after a lost acknowledgement can report a receipt
                    // already present in history restored before this event.
                    // The daemon has committed this exact input, so avoid a
                    // second local echo when the loaded transcript has it.
                    let previous = self
                        .prompt_queue
                        .pending_remote_history_counts
                        .remove(&prompt.client_id)
                        .unwrap_or(0);
                    if !human_injection {
                        continue;
                    }
                    let current = self
                        .items
                        .iter()
                        .filter(|item| matches!(item, Item::User(text) if text == &prompt.content))
                        .count();
                    let already_in_history =
                        point == "already_delivered" && self.history_loaded && current > previous;
                    if mixed_delivery {
                        mixed_images.extend(prompt.images);
                        mixed_attachments.extend(prompt.attachments);
                    } else if !already_in_history {
                        self.push_user_prompt(prompt.content, prompt.images, prompt.attachments);
                    }
                }
            }
            _ => {}
        }
        if human_injection
            && !self.prompt_queue.steered.is_empty()
            && let ApiEvent::SoftInterruptInjected {
                client_ids,
                content,
                ..
            } = event
        {
            let delivered =
                self.take_delivered_steers(client_ids, client_ids.is_empty() && content.is_none());
            if !delivered.is_empty() {
                self.flush_reasoning();
                self.flush_streaming();
            }
            for prompt in delivered {
                let attachments = Files::wire(&prompt.files);
                if mixed_delivery {
                    mixed_images.extend(prompt.images);
                    mixed_attachments.extend(attachments);
                } else {
                    self.push_user_prompt(prompt.content, prompt.images, attachments);
                }
            }
        }
        if prompt_delivery
            && let ApiEvent::SoftInterruptInjected {
                client_ids,
                content,
                point,
                timestamp_ms,
                ..
            } = event
        {
            let already_seen = !client_ids.is_empty()
                && client_ids
                    .iter()
                    .all(|id| self.prompt_queue.delivered_ids.contains(id));
            let no_local_echo = users_before.is_none_or(|before| {
                before
                    == self
                        .items
                        .iter()
                        .filter(|item| matches!(item, Item::User(_)))
                        .count()
            });
            let text = content.as_deref().unwrap_or_default();
            let history_contains_retry = point == "already_delivered"
                && self.items.iter().any(|item| match (&sender, item) {
                    (None, Item::User(prompt)) => prompt == text,
                    (
                        Some(sender),
                        Item::AgentMessage {
                            from_name: Some(name),
                            is_prompt: true,
                            message,
                            timestamp_ms: stored_at,
                            ..
                        },
                    ) => {
                        name == sender
                            && message == text
                            && stored_at.zip(*timestamp_ms).is_none_or(|(a, b)| a == b)
                    }
                    _ => false,
                });
            if !already_seen && no_local_echo && !history_contains_retry {
                if let Some(sender) = sender {
                    self.items.push(Item::AgentMessage {
                        from_session: String::new(),
                        from_name: Some(sender),
                        is_prompt: true,
                        message: text.into(),
                        timestamp_ms: *timestamp_ms,
                    });
                } else if !text.trim().is_empty() {
                    self.flush_reasoning();
                    self.flush_streaming();
                    self.push_user_prompt(text.to_owned(), mixed_images, mixed_attachments);
                }
            }
            if self.prompt_queue.delivered_ids.len() > 4096 {
                self.prompt_queue.delivered_ids.clear();
            }
            self.prompt_queue
                .delivered_ids
                .extend(client_ids.iter().cloned());
        }
        self.prompt_queue.auto_poke.observe(event);
        match event {
            ApiEvent::Error { .. } | ApiEvent::TurnStopped { .. } => {
                self.prompt_queue.paused = true;
                self.prompt_queue.resume_after_retry = false;
            }
            ApiEvent::ConnectionPhase { phase, .. }
                if classify::is_retry_phase(phase) && self.prompt_queue.paused =>
            {
                self.prompt_queue.resume_after_retry = true;
            }
            ApiEvent::MessageAccepted { .. }
            | ApiEvent::TextDelta { .. }
            | ApiEvent::ReasoningDelta { .. }
            | ApiEvent::ToolStart { .. }
                if self.prompt_queue.resume_after_retry =>
            {
                // Resume only once the retry starts, not on the countdown or
                // TurnDone, which also terminates failed attempts. Hidden
                // continuation reminders may stream without MessageAccepted.
                self.prompt_queue.resume_after_retry = false;
                self.prompt_queue.paused = false;
            }
            ApiEvent::ConnectionPhase { phase, .. } if phase.is_empty() => {
                // An abandoned retry must not re-arm the queue on unrelated
                // output arriving later (or after a user's Stop).
                self.prompt_queue.resume_after_retry = false;
            }
            ApiEvent::SessionStatus { status, .. }
                if matches!(status.as_str(), "cancelled" | "canceled") =>
            {
                self.prompt_queue.paused = true;
                self.prompt_queue.resume_after_retry = false;
            }
            ApiEvent::TurnDone { .. } => {
                let panel = cx.weak_entity();
                cx.defer(move |cx| {
                    let _ = panel.update(cx, |this, cx| {
                        this.send_queued_prompts(cx);
                        this.send_auto_poke(cx);
                    });
                });
            }
            ApiEvent::SessionStatus { status, .. } if status == "idle" => {
                let panel = cx.weak_entity();
                cx.defer(move |cx| {
                    let _ = panel.update(cx, |this, cx| this.send_queued_prompts(cx));
                });
                self.queue_reconnected(cx);
            }
            ApiEvent::SessionStatus { status, .. }
                if matches!(status.as_str(), "connected" | "attached") =>
            {
                self.prompt_queue.rollout_hold = None;
                self.queue_reconnected(cx);
            }
            _ => {}
        }
    }

    /// The transport dropped. Prompts typed now are held for reconnect, and
    /// sending is pointless until the session returns.
    fn queue_transport_lost(&self) -> bool {
        self.waiting_for_gateway_slot()
            || self.waiting_for_live_session()
            || self.status.starts_with("lost:")
            || self.status.eq_ignore_ascii_case("disconnected")
    }

    /// True while the queue is held back by the connection rather than by the
    /// user: a pending startup, a lost session, or prompts typed while the
    /// runtime was still attaching.
    pub(super) fn queue_waiting_for_connection(&self) -> bool {
        self.prompt_queue.waiting_for_connection
            || self.awaiting_reattach_history
            || self.is_pending_session()
            || self.queue_transport_lost()
    }

    /// A per-row queue action can reach the runtime now.
    pub(super) fn queue_connection_ready(&self) -> bool {
        !self.queue_waiting_for_connection()
    }

    /// The transport is back: release prompts typed during the outage and
    /// finish a Send all now the user asked for while it was down. Nothing
    /// here reports a failure, because a reconnect is expected to happen.
    pub(super) fn queue_reconnected(&mut self, cx: &mut Context<Self>) {
        self.prompt_queue.waiting_for_connection = false;
        if self.prompt_queue.prompts.is_empty() && !self.prompt_queue.send_all_on_connect {
            return;
        }
        let panel = cx.weak_entity();
        cx.defer(move |cx| {
            let _ = panel.update(cx, |this, cx| {
                if std::mem::take(&mut this.prompt_queue.send_all_on_connect) {
                    this.interrupt_all_queued_prompts(cx);
                } else {
                    this.send_queued_prompts(cx);
                }
            });
        });
    }

    pub(super) fn send_queued_prompts(&mut self, cx: &mut Context<Self>) {
        let send_now = self.flush_local_queue(cx, false);
        self.interrupt_queued_prompts(send_now, cx);
    }

    /// Move deliverable local prompts to the runtime. Returns the daemon ids
    /// of prompts the user asked to send now, for the caller to interrupt.
    fn flush_local_queue(&mut self, cx: &mut Context<Self>, batch: bool) -> Vec<String> {
        if self.local_edit_index().is_some() {
            return Vec::new();
        }
        if self.prompt_queue.prompts.is_empty() {
            if !self.is_pending_session() && self.history_loaded {
                self.prompt_queue.waiting_for_connection = false;
            }
            return Vec::new();
        }
        if self.prompt_queue.paused
            || self.is_pending_session()
            || !self.history_loaded()
            || self.queue_transport_lost()
        {
            return Vec::new();
        }
        if !self.prompt_queue.remote_supported {
            self.send_legacy_prompts_now(cx);
        }
        if !self.prompt_queue.remote_supported
            && self
                .prompt_queue
                .prompts
                .iter()
                .any(|prompt| prompt.active_skill.is_some())
        {
            if self.activity_active()
                || !self.pending_users.is_empty()
                || !(self.status == "idle" || self.status == "connected")
            {
                return Vec::new();
            }
            let prompt = self.prompt_queue.prompts.remove(0);
            self.prompt_queue.waiting_for_connection = false;
            self.prompt_queue.paused = false;
            self.prompt_queue.auto_poke.start(self.items.len());
            self.send_prompt_with_skill_files(
                prompt.content,
                prompt.images,
                prompt.files,
                prompt.active_skill,
                false,
                cx,
            );
            cx.notify();
            return Vec::new();
        }
        if !self.prompt_queue.remote_supported
            && (!(self.status == "idle"
                || (self.prompt_queue.waiting_for_connection && self.status == "connected"))
                || self.activity_active()
                || !self.pending_users.is_empty())
        {
            return Vec::new();
        }
        let prompts = if self.prompt_queue.remote_supported || batch {
            std::mem::take(&mut self.prompt_queue.prompts)
        } else {
            let count = self
                .prompt_queue
                .prompts
                .iter()
                .position(|prompt| prompt.fifo_queue)
                .map_or(self.prompt_queue.prompts.len(), |index| index.max(1));
            self.prompt_queue.prompts.drain(..count).collect()
        };
        self.prompt_queue.waiting_for_connection = false;
        if prompts.is_empty() {
            return Vec::new();
        }
        if self.prompt_queue.remote_supported {
            let mut send_now = Vec::new();
            for prompt in prompts {
                let id = self.send_remote_prompt_with_files(
                    prompt.content,
                    prompt.images,
                    prompt.files,
                    Delivery::mode(prompt.after_yield, prompt.fifo_queue),
                    prompt.active_skill,
                    cx,
                );
                if prompt.send_now {
                    send_now.push(id);
                }
            }
            cx.notify();
            return send_now;
        }
        // Legacy daemons have only the local queue. Keep their historical
        // behavior of combining prompts into one follow-up turn.
        let (content, images, files) = Delivery::combine(prompts);
        self.prompt_queue.paused = false;
        self.prompt_queue.auto_poke.start(self.items.len());
        self.send_prompt_with_skill_files(content, images, files, None, false, cx);
        cx.notify();
        Vec::new()
    }

    /// A legacy runtime has no daemon queue, so a prompt marked to send now
    /// goes out directly once the session is reachable, steering a running
    /// turn. The rest of the local queue keeps waiting for the turn to end.
    fn send_legacy_prompts_now(&mut self, cx: &mut Context<Self>) {
        let reachable =
            self.status == "idle" || self.status == "connected" || self.activity_active();
        if !reachable {
            return;
        }
        let mut index = 0;
        while index < self.prompt_queue.prompts.len() {
            let prompt = &self.prompt_queue.prompts[index];
            if !prompt.send_now || prompt.active_skill.is_some() {
                index += 1;
                continue;
            }
            let prompt = self.prompt_queue.prompts.remove(index);
            self.prompt_queue.waiting_for_connection = false;
            self.prompt_queue.auto_poke.start(self.items.len());
            self.send_prompt_with_skill_files(
                prompt.content,
                prompt.images,
                prompt.files,
                None,
                false,
                cx,
            );
            cx.notify();
        }
    }

    /// Send one queued prompt immediately. During an active turn the harness
    /// delivers it as an urgent steer rather than waiting for the turn to end.
    pub(super) fn send_queued_prompt_now(&mut self, index: usize, cx: &mut Context<Self>) {
        if self
            .prompt_queue
            .prompts
            .get(index)
            .is_some_and(|prompt| prompt.active_skill.is_some())
            && self.activity_active()
        {
            self.items.push(Item::error(
                "Skill prompts wait until the current turn finishes.".into(),
            ));
            cx.notify();
            return;
        }
        if index >= self.prompt_queue.prompts.len()
            || self.is_pending_session()
            || self.prompt_queue.waiting_for_connection
            || self.local_edit_index() == Some(index)
        {
            return;
        }
        let prompt = self.prompt_queue.prompts.remove(index);
        self.local_queue_removed(index);
        self.send_prompt_with_skill_files(
            prompt.content,
            prompt.images,
            prompt.files,
            prompt.active_skill,
            false,
            cx,
        );
        cx.notify();
    }

    /// Everything waiting above the composer: prompts already handed to the
    /// runtime as steering, then prompts held back until the turn ends.
    pub(super) fn render_prompt_queue(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        self.render_queue_card(cx)
    }

    pub(super) fn render_rollout_banner(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let hold = self.prompt_queue.rollout_hold.as_ref()?;
        let rollout_id = hold.rollout_id.clone();
        let theme = Theme::global();
        Some(
            div()
                .id("rollout-hold-banner")
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .px_3()
                .py_2()
                .rounded_md()
                .bg(card::Kit::surface(theme))
                .text_color(theme.TEXT)
                .child(div().min_w_0().child(hold.message()))
                .when(hold.cancellable, |banner| {
                    banner.child(
                        div()
                            .id("cancel-rollout")
                            .debug_selector(|| "cancel-rollout".into())
                            .flex_shrink_0()
                            .cursor_pointer()
                            .px_2()
                            .py_1()
                            .rounded_full()
                            .bg(theme.ACCENT_DIM)
                            .text_color(theme.ACCENT)
                            .hover(|el| el.bg(theme.PANEL_BORDER))
                            .child("Cancel rollout")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.bridge.send(Command::CancelRollout {
                                    session_id: this.session_id.clone(),
                                    rollout_id: rollout_id.clone(),
                                });
                                cx.stop_propagation();
                            })),
                    )
                })
                .into_any_element(),
        )
    }

    pub(super) fn seed_screenshot_rollout(&mut self, cx: &mut Context<Self>) {
        use jcode_sdk::api::{RolloutAdmissionHold, RolloutBlocker, RolloutHoldPhase};
        self.seed_screenshot_queued(1, 0);
        self.apply(
            &ApiEvent::RolloutAdmission {
                session_id: self.session_id.clone(),
                hold: Some(RolloutAdmissionHold {
                    rollout_id: "rollout_sample".into(),
                    phase: RolloutHoldPhase::Checkpointing,
                    blockers: vec![RolloutBlocker {
                        session_id: "session_calf_sample".into(),
                        turn_age_secs: Some(2280),
                    }],
                    deadline_unix_ms: 2_000_000_000_000,
                    cancellable: true,
                }),
            },
            cx,
        );
    }

    fn render_queued_content(
        &self,
        content: &str,
        images: &[(String, String)],
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let (content, _) = super::voice::tag::strip(content);
        let images: Vec<_> = images
            .iter()
            .filter(|(mime, _)| !mime.starts_with("video/"))
            .collect();
        let (content, _) = crate::image_chip::numbered_text(&content, images.len());
        let flat = content.split_whitespace().collect::<Vec<_>>().join(" ");
        let ranges = crate::image_chip::image_marker_ranges(&flat);
        if ranges.is_empty() {
            return div().min_w_0().truncate().child(flat).into_any_element();
        }
        let mut row = div()
            .flex()
            .items_center()
            .gap(px(2.))
            .min_w_0()
            .overflow_hidden();
        let mut offset = 0;
        for (index, range) in ranges.iter().enumerate() {
            row = row.child(flat[offset..range.start].to_owned());
            let image = images
                .get(index)
                .map(|(media, data)| TranscriptImage::new(media.clone(), data.clone(), None));
            let mut chip = crate::image_chip::chip(
                image.as_ref().and_then(|image| image.preview.clone()),
                &flat[range.clone()],
                "queue-image-chip",
                "queue-image-thumbnail",
                "queue-image-label",
            )
            .id(("queue-image-chip", index))
            .flex_none();
            if let Some(image) = image {
                chip = chip
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_image_preview(image.clone(), window, cx);
                        cx.stop_propagation();
                    }));
            }
            row = row.child(chip);
            offset = range.end;
        }
        row.child(flat[offset..].to_owned()).into_any_element()
    }

    fn render_expanded_queued_content(
        &self,
        content: &str,
        images: &[(String, String)],
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let (content, _) = super::voice::tag::strip(content);
        let images: Vec<_> = images
            .iter()
            .filter(|(mime, _)| !mime.starts_with("video/"))
            .collect();
        let (content, _) = crate::image_chip::numbered_text(&content, images.len());
        let ranges = crate::image_chip::image_marker_ranges(&content);
        let body = div()
            .debug_selector(|| "queue-expanded-content".into())
            .px_4()
            .pb_2()
            .min_w_0()
            .text_color(Theme::global().TEXT);
        if ranges.is_empty() {
            return body.child(content.into_owned()).into_any_element();
        }
        let images: Vec<_> = images
            .iter()
            .map(|(media, data)| TranscriptImage::new(media.clone(), data.clone(), None))
            .collect();
        let chips = ranges
            .iter()
            .enumerate()
            .map(|(index, range)| {
                (
                    range.clone(),
                    content[range.clone()].to_owned(),
                    images.get(index).and_then(|image| image.preview.clone()),
                )
            })
            .collect();
        let display = crate::image_chip::mask_markers(&content, ranges.iter().cloned());
        let highlights = ranges
            .iter()
            .cloned()
            .map(|range| (range, crate::image_chip::hidden_marker()));
        let text = gpui::StyledText::new(display).with_highlights(highlights);
        let layout = text.layout().clone();
        let panel = cx.entity().downgrade();
        let text = gpui::InteractiveText::new("queue-expanded-images", text).on_click(
            ranges,
            move |index, window, cx| {
                if let Some(image) = images.get(index) {
                    let _ = panel.update(cx, |panel, cx| {
                        panel.open_image_preview(image.clone(), window, cx);
                    });
                    cx.stop_propagation();
                }
            },
        );
        body.child(div().relative().text_size(px(13.)).child(text).child(
            crate::image_chip::PositionedChips::with_selectors(
                layout,
                chips,
                (
                    "queue-expanded-image-chip",
                    "queue-expanded-image-thumbnail",
                    "queue-expanded-image-label",
                ),
            ),
        ))
        .into_any_element()
    }
}

#[cfg(test)]
#[path = "panel_queue_tests.rs"]
mod tests;
