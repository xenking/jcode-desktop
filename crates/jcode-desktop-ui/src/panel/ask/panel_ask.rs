//! Inline card for the `ask` tool: the agent blocks on the user's answers.
//!
// Each question owns its free-answer editor and each selected option its comment.
use super::chrome::{CardActionTooltip, embedded_reply_frame};
use super::*;
use crate::choice_keys::{self, ChoiceKey, Chord, MAX_NUMBERED, Scope, shown_label};
use gpui::{FontWeight, StyledText};
use jcode_sdk::{ApprovalChoice, AskAnswer, AskQuestion, AskResponse, ToolApproval};
use jcode_session_types::{AskClosure, AskKind, AskRecord};
use std::{cell::Cell, rc::Rc};

#[path = "panel_approval_group.rs"]
mod approval_group;
#[path = "panel_ask_form.rs"]
mod form;
pub(super) use approval_group::ApprovalGroup;

/// The typed record of a finished ask, as the daemon sent it, else rebuilt from
/// the prose of a session saved before records existed. `None` for other tools
/// and for asks that ended without an answer or a decline (cancelled, failed).
pub(crate) fn resolve_record(
    tool: &str,
    stored: Option<&AskRecord>,
    output: &str,
) -> Option<Box<AskRecord>> {
    jcode_session_types::is_ask_tool(tool)
        .then(|| AskRecord::resolve(stored, output))
        .flatten()
        .map(Box::new)
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct AskDraft {
    request_id: String,
    questions: Vec<AskQuestion>,
    chosen: Vec<Vec<usize>>,
    other: Vec<Option<String>>,
    comments: Vec<Vec<String>>,
    #[serde(default)]
    other_inputs: Vec<PromptInputSnapshot>,
    #[serde(default)]
    comment_inputs: Vec<Vec<PromptInputSnapshot>>,
    #[serde(default)]
    held: Vec<HeldAnswer>,
}

impl AskDraft {
    pub(super) fn matches_questions(&self, questions: &[AskQuestion]) -> bool {
        self.questions == questions
    }

    /// Every answer this draft holds, one per question, followed by the ones
    /// an earlier update had no question for.
    fn answers(&self) -> Vec<HeldAnswer> {
        let mut answers: Vec<HeldAnswer> = self
            .questions
            .iter()
            .enumerate()
            .map(|(q, question)| HeldAnswer {
                question: question.clone(),
                chosen: self.chosen[q].clone(),
                other: self.other[q].clone(),
                comments: self.comments[q].clone(),
                other_input: self.other_inputs.get(q).cloned(),
                comment_inputs: self.comment_inputs.get(q).cloned().unwrap_or_default(),
            })
            .collect();
        answers.extend(self.held.iter().cloned());
        answers
    }
}

/// What a person entered for a question that an update removed or replaced.
/// It is never sent. It stays on the card, named by its question, and returns
/// to that question if an update brings it back.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct HeldAnswer {
    question: AskQuestion,
    chosen: Vec<usize>,
    other: Option<String>,
    comments: Vec<String>,
    other_input: Option<PromptInputSnapshot>,
    comment_inputs: Vec<PromptInputSnapshot>,
}

impl HeldAnswer {
    fn has_content(&self) -> bool {
        let attached = |input: &PromptInputSnapshot| !input.attachments.is_empty();
        !self.chosen.is_empty()
            || self.other.is_some()
            || self.comments.iter().any(|note| !note.is_empty())
            || self.other_input.as_ref().is_some_and(attached)
            || self.comment_inputs.iter().any(attached)
    }

    /// The notes to show the person, with the count of attached images.
    fn summary(&self) -> String {
        let attached = |input: &PromptInputSnapshot| input.attachments.len();
        let images = self.other_input.iter().map(attached).sum::<usize>()
            + self.comment_inputs.iter().map(attached).sum::<usize>();
        let mut parts: Vec<String> = self
            .chosen
            .iter()
            .filter_map(|&i| self.question.options.get(i))
            .map(|option| option.label.clone())
            .collect();
        parts.extend(self.other.clone());
        parts.extend(self.comments.iter().filter(|c| !c.is_empty()).cloned());
        if images > 0 {
            parts.push(format!("{images} image(s)"));
        }
        parts.join(" · ")
    }
}

#[derive(Clone, Debug)]
pub(crate) struct AskCard {
    pub request_id: String,
    pub tool_call_id: String,
    pub(super) revision: Option<u64>,
    body: Option<Box<jcode_applet_types::View>>,
    form: form::FormDraft,
    legacy_draft_reset: bool,
    /// Answers whose question an update removed. See [`HeldAnswer`].
    held: Vec<HeldAnswer>,
    /// Who may answer; only a plain question may be answered by automation.
    pub kind: AskKind,
    /// The worker that asked, when this is a descendant's question shown on its
    /// root. `None` for the session's own question.
    pub(super) requester_label: Option<String>,
    pub questions: Vec<AskQuestion>,
    pub chosen: Vec<Vec<usize>>,
    pub other: Vec<Option<String>>,
    pub comments: Vec<Vec<String>>,
    pub other_inputs: Vec<Entity<PromptInput>>,
    pub comment_inputs: Vec<Vec<Entity<PromptInput>>>,
    pub cursor_question: usize,
    pub cursor_option: usize,
    comment_open: Vec<Vec<bool>>,
    pub(super) focus_scope: Option<gpui::FocusHandle>,
    tab_focus: Vec<gpui::FocusHandle>,
    option_focus: Vec<Vec<gpui::FocusHandle>>,
    /// Esc handed the keys to the composer; the card stays pending and keeps them off the
    /// composer's way until it is clicked again.
    pub(super) keys_released: bool,
    pub voice_target: Option<(usize, Option<usize>)>,
    attempt_id: Option<u64>,
    pub submit_error: Option<String>,
    scroll: gpui::ScrollHandle,
    /// Where the open question's options last painted, to keep the cursor row in view.
    option_bounds: std::rc::Rc<std::cell::RefCell<HashMap<usize, gpui::Bounds<gpui::Pixels>>>>,
    /// Argument values of an approval the user unfolded, by key.
    expanded_arguments: HashSet<String>,
    /// What each option label last painted, so tests can compare the wrapped
    /// lines with the box the layout gave them.
    #[cfg(test)]
    label_layouts: LabelLayouts,
}

/// Test access to what each option label painted.
#[cfg(test)]
#[derive(Clone, Default)]
pub(crate) struct LabelLayouts(
    std::rc::Rc<std::cell::RefCell<std::collections::HashMap<(usize, usize), gpui::TextLayout>>>,
);

#[cfg(test)]
impl std::fmt::Debug for LabelLayouts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LabelLayouts")
    }
}

impl AskCard {
    fn snapshot_key(&self) -> (String, Option<u64>) {
        (self.request_id.clone(), self.revision)
    }

    fn is_snapshot(&self, key: &(String, Option<u64>)) -> bool {
        self.request_id == key.0 && self.revision == key.1
    }

    /// The editor dictation should land in while this card is waiting.
    pub(super) fn voice_input(&self) -> Option<Entity<PromptInput>> {
        let (q, option) = self.voice_target?;
        match option {
            Some(o) => self.comment_inputs.get(q)?.get(o).cloned(),
            None => self.other_inputs.get(q).cloned(),
        }
    }

    pub fn new(request_id: String, questions: Vec<AskQuestion>) -> Self {
        let n = questions.len();
        let mut card = Self {
            request_id,
            tool_call_id: String::new(),
            revision: None,
            body: None,
            form: form::FormDraft::default(),
            legacy_draft_reset: false,
            held: Vec::new(),
            kind: AskKind::default(),
            requester_label: None,
            comments: questions
                .iter()
                .map(|q| vec![String::new(); q.options.len()])
                .collect(),
            comment_open: questions
                .iter()
                .map(|q| vec![false; q.options.len()])
                .collect(),
            questions,
            chosen: vec![Vec::new(); n],
            other: vec![None; n],
            other_inputs: Vec::new(),
            comment_inputs: Vec::new(),
            focus_scope: None,
            tab_focus: Vec::new(),
            option_focus: Vec::new(),
            cursor_question: 0,
            cursor_option: 0,
            keys_released: false,
            voice_target: (n > 0).then_some((0, None)),
            attempt_id: None,
            submit_error: None,
            scroll: gpui::ScrollHandle::new(),
            option_bounds: Default::default(),
            expanded_arguments: HashSet::new(),
            #[cfg(test)]
            label_layouts: Default::default(),
        };
        card.cursor_option = card.landing_cursor(0);
        card
    }

    /// Where the cursor starts on tab `q`: an approval's one-call allow, a
    /// question's recommended option, else its first; the review's submit stop.
    fn landing_cursor(&self, q: usize) -> usize {
        if let Some(option) = self.approval_landing() {
            return option;
        }
        match self.questions.get(q) {
            Some(question) => crate::choice_keys::recommended_option(
                question.options.iter().map(|option| option.label.as_str()),
            )
            .unwrap_or(0),
            None => self.questions.len(),
        }
    }

    /// The rows the cursor walks on tab `q`: a question's options and its own-answer
    /// row, or the review's questions and its submit stop. An approval has no
    /// own-answer row.
    fn row_count(&self, q: usize) -> usize {
        self.questions
            .get(q)
            .map_or(self.questions.len(), |question| question.options.len())
            + usize::from(self.approval().is_none())
    }

    /// Whether the cursor is on the own-answer row of its question.
    fn on_own_answer(&self) -> bool {
        self.questions
            .get(self.cursor_question)
            .is_some_and(|question| self.cursor_option == question.options.len())
    }

    /// Move the cursor one row. It stops at the first and last row of the card and
    /// crosses into the neighbouring tab from a tab's last or first row.
    fn step_cursor(&mut self, delta: isize) {
        let q = self.cursor_question;
        let target = self.cursor_option as isize + delta;
        if (0..self.row_count(q) as isize).contains(&target) {
            self.move_cursor(target as usize);
        } else if delta < 0 && q > 0 {
            self.switch_tab(q - 1);
            self.cursor_option = self.row_count(q - 1) - 1;
        } else if delta > 0 && q + 1 < self.tab_count() {
            self.switch_tab(q + 1);
            self.cursor_option = 0;
        }
    }

    pub fn draft(&self, cx: &App) -> AskDraft {
        AskDraft {
            request_id: self.request_id.clone(),
            questions: self.questions.clone(),
            chosen: self.chosen.clone(),
            other: self.other.clone(),
            comments: self.comments.clone(),
            other_inputs: self
                .other_inputs
                .iter()
                .map(|input| input.read(cx).snapshot())
                .collect(),
            comment_inputs: self
                .comment_inputs
                .iter()
                .map(|inputs| {
                    inputs
                        .iter()
                        .map(|input| input.read(cx).snapshot())
                        .collect()
                })
                .collect(),
            held: self.held.clone(),
        }
    }

    pub(super) fn submitting(&self) -> bool {
        self.attempt_id.is_some()
    }

    pub fn restore_draft(&mut self, draft: AskDraft, cx: &mut App) {
        if draft.questions != self.questions
            || draft.chosen.len() != self.questions.len()
            || draft.other.len() != self.questions.len()
            || draft.comments.len() != self.questions.len()
            || draft
                .chosen
                .iter()
                .zip(&self.questions)
                .any(|(selected, q)| selected.iter().any(|&i| i >= q.options.len()))
            || draft
                .comments
                .iter()
                .zip(&self.questions)
                .any(|(comments, q)| comments.len() != q.options.len())
        {
            return;
        }
        self.chosen = draft.chosen;
        self.other = draft.other;
        self.comments = draft.comments;
        self.held = draft.held;
        for (q, comments) in self.comments.iter().enumerate() {
            for (o, comment) in comments.iter().enumerate() {
                self.comment_open[q][o] = !comment.is_empty();
            }
        }
        for (q, input) in self.other_inputs.iter().enumerate() {
            let text = self.other[q].clone().unwrap_or_default();
            if let Some(snapshot) = draft
                .other_inputs
                .get(q)
                .filter(|snapshot| snapshot.content.trim() == text.trim())
            {
                input.update(cx, |input, cx| input.restore(snapshot.clone(), cx));
            } else {
                input.update(cx, |input, cx| input.set_content(text, cx));
            }
        }
        for (q, inputs) in self.comment_inputs.iter().enumerate() {
            for (o, input) in inputs.iter().enumerate() {
                let text = self.comments[q][o].clone();
                if let Some(snapshot) = draft
                    .comment_inputs
                    .get(q)
                    .and_then(|inputs| inputs.get(o))
                    .filter(|snapshot| snapshot.content == text)
                {
                    input.update(cx, |input, cx| input.restore(snapshot.clone(), cx));
                } else {
                    input.update(cx, |input, cx| input.set_content(text, cx));
                }
            }
        }
    }

    /// Move what the user entered into a card whose questions changed.
    ///
    /// An answer follows its question only on proof: the identical question,
    /// the same wording with other options, or the same question whose only
    /// difference is a presentation timecode. Matching by position or by
    /// shared option labels such as Yes/No would put one question's note or
    /// image under another. A timecode correction must be the only candidate
    /// on both sides; whatever has no proven question is held on the card
    /// instead. Returns whether any choice was cleared or answer held.
    fn carry_over_answers(&mut self, old: &AskDraft, cx: &mut App) -> bool {
        let mut pool: Vec<Option<HeldAnswer>> = old.answers().into_iter().map(Some).collect();
        type Same = fn(&AskQuestion, &AskQuestion) -> bool;
        let passes: [Same; 2] = [
            |new, old| new == old,
            |new, old| new.question == old.question,
        ];
        let mut lost = false;
        let mut continued: Vec<Option<HeldAnswer>> = vec![None; self.questions.len()];
        for same in passes {
            for (q, new) in self.questions.iter().enumerate() {
                if continued[q].is_some() {
                    continue;
                }
                let fits = |entry: &Option<HeldAnswer>| {
                    entry.as_ref().is_some_and(|held| same(new, &held.question))
                };
                let found = Some(q)
                    .filter(|&i| i < pool.len() && fits(&pool[i]))
                    .or_else(|| pool.iter().position(fits));
                if let Some(i) = found {
                    continued[q] = pool[i].take();
                }
            }
        }
        // A presentation label such as `19:57 - Deploy?` becoming
        // `18:57:43 - Deploy?` is the same question. Accept it only when
        // exactly one old answer and one new question fit, so two similar
        // questions cannot trade notes.
        let mut corrections: Vec<(usize, usize)> = Vec::new();
        for (q, new) in self.questions.iter().enumerate() {
            if continued[q].is_some() {
                continue;
            }
            for (i, entry) in pool.iter().enumerate() {
                if entry
                    .as_ref()
                    .is_some_and(|held| corrected_wording(new, &held.question))
                {
                    corrections.push((q, i));
                }
            }
        }
        for &(q, i) in &corrections {
            let new_candidates = corrections.iter().filter(|(new, _)| *new == q).count();
            let old_candidates = corrections.iter().filter(|(_, old)| *old == i).count();
            if new_candidates == 1 && old_candidates == 1 {
                continued[q] = pool[i].take();
            }
        }
        for (q, held) in continued.into_iter().enumerate() {
            let Some(held) = held else { continue };
            let mut chosen = Vec::new();
            for &index in &held.chosen {
                let Some(label) = held.question.options.get(index).map(|option| &option.label)
                else {
                    lost = true;
                    continue;
                };
                match self.questions[q]
                    .options
                    .iter()
                    .position(|option| &option.label == label)
                {
                    Some(target) if !chosen.contains(&target) => chosen.push(target),
                    Some(_) => {}
                    None => lost = true,
                }
            }
            self.chosen[q] = chosen;
            if self.questions[q].allow_other {
                self.other[q].clone_from(&held.other);
                if let Some(snapshot) = held.other_input {
                    self.other_inputs[q].update(cx, |input, cx| input.restore(snapshot, cx));
                }
            } else {
                lost |= held.other.is_some()
                    || held
                        .other_input
                        .as_ref()
                        .is_some_and(|i| !i.attachments.is_empty());
            }
            for (o, option) in held.question.options.iter().enumerate() {
                let snapshot = held.comment_inputs.get(o);
                let has_note = held.comments.get(o).is_some_and(|note| !note.is_empty())
                    || snapshot.is_some_and(|input| !input.attachments.is_empty());
                if !has_note {
                    continue;
                }
                let target = self.questions[q]
                    .options
                    .iter()
                    .position(|candidate| candidate.label == option.label);
                let Some(target) = target else {
                    lost = true;
                    continue;
                };
                self.comments[q][target].clone_from(&held.comments[o]);
                self.comment_open[q][target] = true;
                if let Some(snapshot) = snapshot {
                    self.comment_inputs[q][target]
                        .update(cx, |input, cx| input.restore(snapshot.clone(), cx));
                }
            }
        }
        self.held = pool
            .into_iter()
            .flatten()
            .filter(HeldAnswer::has_content)
            .collect();
        lost || !self.held.is_empty()
    }

    pub(super) fn open_comment(&mut self, question: usize, option: usize) {
        self.comment_open[question][option] = true;
    }

    fn focused_editor(&self, window: &Window, cx: &App) -> Option<(usize, Option<usize>)> {
        let focused = |input: &Entity<PromptInput>| input.read(cx).is_focused(window);
        if let Some(q) = self.other_inputs.iter().position(focused) {
            return Some((q, None));
        }
        self.comment_inputs
            .iter()
            .enumerate()
            .find_map(|(q, inputs)| inputs.iter().position(focused).map(|o| (q, Some(o))))
    }

    pub fn toggle(&mut self, q: usize, option: usize) {
        if let Some(pos) = self.chosen[q].iter().position(|&i| i == option) {
            self.chosen[q].remove(pos);
        } else {
            self.select(q, option);
        }
    }

    /// Move the cursor row and scroll it into the card's view.
    fn move_cursor(&mut self, option: usize) {
        self.cursor_option = option;
        let (Some(row), viewport) = (
            self.option_bounds.borrow().get(&option).copied(),
            self.scroll.bounds(),
        ) else {
            return;
        };
        let offset = self.scroll.offset();
        let y = crate::choice_keys::reveal_offset(
            (viewport.top(), viewport.bottom()),
            (row.top(), row.bottom()),
            offset.y,
            self.scroll.max_offset().y,
        );
        self.scroll.set_offset(gpui::point(offset.x, y));
    }

    fn select(&mut self, q: usize, option: usize) {
        let chosen = &mut self.chosen[q];
        if self.questions[q].multi_select {
            if chosen.contains(&option) {
                return;
            }
            chosen.push(option);
        } else {
            *chosen = vec![option];
            self.other[q] = None;
        }
    }

    fn set_comment(&mut self, q: usize, option: usize, text: &str) {
        self.comments[q][option] = text.to_owned();
        if !text.trim().is_empty() {
            self.select(q, option);
        }
    }

    /// Question tabs, plus a review tab once there is more than one answer
    /// to look over. A single question is answered and sent from its own tab.
    pub(super) fn tab_count(&self) -> usize {
        self.questions.len() + usize::from(self.questions.len() > 1)
    }

    pub(super) fn switch_tab(&mut self, q: usize) {
        let q = q.min(self.tab_count().saturating_sub(1));
        if self.cursor_question != q {
            self.cursor_question = q;
            self.cursor_option = self.landing_cursor(q);
            self.scroll.set_offset(gpui::point(px(0.), px(0.)));
        }
    }

    pub fn set_other(&mut self, q: usize, text: &str) {
        let text = text.trim();
        self.other[q] = (!text.is_empty()).then(|| text.to_string());
        if self.other[q].is_some() && !self.questions[q].multi_select {
            self.chosen[q].clear();
        }
    }
}

fn question_without_header<'a>(question: &'a str, header: Option<&str>) -> &'a str {
    let Some(header) = header.map(str::trim).filter(|h| !h.is_empty()) else {
        return question;
    };
    let Some(rest) = question.strip_prefix(header) else {
        return question;
    };
    let rest = rest.trim_start();
    match rest.strip_prefix(':') {
        Some(text) if !text.trim().is_empty() => text.trim_start(),
        _ => question,
    }
}

/// Whether a question is the same question after a presentation timecode
/// correction.
///
/// `AskQuestion` carries no stable id, so the wording is its identity. The
/// shape must be unchanged, and every word and number must stay the same
/// except a clock used as a positional label, such as `19:57 - Which?`.
/// A clock inside the action itself (`Deploy at 19:57?`), a changed amount,
/// account or version, a negation, and any approval question all stay held.
fn corrected_wording(new: &AskQuestion, old: &AskQuestion) -> bool {
    if new.approval.is_some()
        || old.approval.is_some()
        || new.header != old.header
        || new.multi_select != old.multi_select
        || new.allow_other != old.allow_other
        || new.options != old.options
    {
        return false;
    }
    let new_clocks = presentation_clocks(&new.question);
    let old_clocks = presentation_clocks(&old.question);
    if new_clocks.is_empty() || new_clocks.len() != old_clocks.len() {
        return false;
    }
    let mut new_cursor = 0;
    let mut old_cursor = 0;
    let mut changed = false;
    for (new_clock, old_clock) in new_clocks.iter().zip(&old_clocks) {
        if new.question[new_cursor..new_clock.0] != old.question[old_cursor..old_clock.0] {
            return false;
        }
        changed |= new.question[new_clock.0..new_clock.1] != old.question[old_clock.0..old_clock.1];
        new_cursor = new_clock.1;
        old_cursor = old_clock.1;
    }
    changed && new.question[new_cursor..] == old.question[old_cursor..]
}

/// Byte spans of the clocks used as positional presentation labels. Everything
/// outside them must compare byte for byte, so punctuation and case changes
/// are never mistaken for a timecode correction.
fn presentation_clocks(text: &str) -> Vec<(usize, usize)> {
    fn is_clock(token: &str) -> bool {
        let parts: Vec<&str> = token.split(':').collect();
        matches!(parts.len(), 2 | 3)
            && (1..=2).contains(&parts[0].len())
            && parts
                .iter()
                .all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit()))
            && parts.iter().skip(1).all(|part| part.len() == 2)
    }
    fn is_presentation(raw: &[&str], index: usize, token: &str, clock: &str) -> bool {
        let start = token.find(clock).unwrap_or(0);
        let before = &token[..start];
        let after = &token[start + clock.len()..];
        if before.contains('[')
            || before.contains('(')
            || after.contains(']')
            || after.contains(')')
        {
            return true;
        }
        if index != 0 {
            // A label inside prose: `Tech call, 18:57:43. Alex: ...` or
            // `Part 2, 20:15:47, about Django modules. ...`. The clock follows a
            // comma and ends its clause. `Deploy at 19:57?` does not.
            let follows_comma = raw
                .get(index - 1)
                .is_some_and(|previous| previous.trim_end().ends_with(','));
            let ends_clause =
                after.starts_with('.') || after.starts_with(',') || after.starts_with(';');
            return follows_comma && ends_clause;
        }
        if after.starts_with(':')
            || after.starts_with('-')
            || after.starts_with('|')
            || after.starts_with('—')
            || after.starts_with('–')
        {
            return true;
        }
        raw.get(1).is_some_and(|next| {
            next.chars()
                .next()
                .is_some_and(|c| matches!(c, ':' | '-' | '|' | '—' | '–'))
        })
    }
    let mut cursor = 0;
    let mut tokens = Vec::new();
    for token in text.split_whitespace() {
        let Some(offset) = text[cursor..].find(token) else {
            break;
        };
        let start = cursor + offset;
        tokens.push((start, token));
        cursor = start + token.len();
    }
    let raw: Vec<&str> = tokens.iter().map(|(_, token)| *token).collect();
    let mut clocks = Vec::new();
    for (index, (start, token)) in tokens.iter().enumerate() {
        let core = token.trim_matches(|c: char| !c.is_alphanumeric() && c != ':');
        if !is_clock(core) || !is_presentation(&raw, index, token, core) {
            continue;
        }
        let leading = token.len()
            - token
                .trim_start_matches(|c: char| !c.is_alphanumeric() && c != ':')
                .len();
        clocks.push((start + leading, start + leading + core.len()));
    }
    clocks
}

/// A question that arrived while another card was on screen.
#[derive(Clone, Debug)]
pub(super) struct QueuedAsk {
    pub(super) request_id: String,
    pub(super) tool_call_id: String,
    pub(super) kind: AskKind,
    pub(super) requester_label: Option<String>,
    pub(super) questions: Vec<AskQuestion>,
    pub(super) revision: Option<u64>,
    pub(super) body: Option<Box<jcode_applet_types::View>>,
}

#[derive(Deserialize)]
struct AskToolInput {
    questions: Vec<AskQuestion>,
}

const ASK_CONNECTION_CHANGED: &str =
    "The connection changed. Your answer is retained here and was not resent.";

impl Panel {
    pub(super) fn show_live_ask(&mut self, snapshot: QueuedAsk, cx: &mut Context<Self>) {
        if self
            .unavailable_asks
            .get(&snapshot.request_id)
            .is_some_and(|id| *id != self.ask_attachment_id)
        {
            self.unavailable_asks.remove(&snapshot.request_id);
        }
        self.show_ask_snapshot(snapshot, cx);
    }

    pub(super) fn dismiss_stopped_asks(&mut self, cx: &mut Context<Self>) {
        self.ask_recovery = None;
        self.pending_ask_draft = None;
        self.queued_asks.retain(|ask| {
            if ask.revision.is_some() {
                true
            } else {
                self.answered_asks.insert(ask.request_id.clone());
                false
            }
        });
        if self
            .ask_card
            .as_ref()
            .is_some_and(|card| card.revision.is_none())
        {
            self.cancel_ask_voice(cx);
            if let Some(card) = self.ask_card.take() {
                self.ask_focus_return = card.focus_scope;
                self.answered_asks.insert(card.request_id);
            }
            self.show_next_queued_ask(cx);
        }
    }

    pub(super) fn show_ask(
        &mut self,
        request_id: &str,
        tool_call_id: &str,
        questions: &[AskQuestion],
        kind: AskKind,
        requester_label: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        self.show_ask_snapshot(
            QueuedAsk {
                request_id: request_id.to_owned(),
                tool_call_id: tool_call_id.to_owned(),
                kind,
                requester_label: requester_label.map(str::to_owned),
                questions: questions.to_vec(),
                revision: None,
                body: None,
            },
            cx,
        );
    }

    fn show_ask_snapshot(&mut self, snapshot: QueuedAsk, cx: &mut Context<Self>) {
        let request_id = snapshot.request_id.as_str();
        let tool_call_id = snapshot.tool_call_id.as_str();
        if self.answered_asks.contains(request_id) || self.unavailable_asks.contains_key(request_id)
        {
            return;
        }
        self.ask_recovery = None;
        if let Some(card) = self.ask_card.as_mut()
            && card.request_id == request_id
        {
            if snapshot.revision < card.revision {
                return;
            }
            if snapshot.revision == card.revision
                && snapshot.questions == card.questions
                && snapshot.body == card.body
            {
                if !tool_call_id.is_empty() {
                    tool_call_id.clone_into(&mut card.tool_call_id);
                }
                card.requester_label = snapshot.requester_label;
                return;
            }
            if snapshot.revision.is_some() {
                self.pending_ask_draft = None;
                self.cancel_ask_voice(cx);
            }
        }
        // Several questions can wait at once, such as an `ask` and a
        // computer-use consent prompt, and a reconnect replays all of them.
        // Queue the others behind the card on screen instead of replacing it,
        // or the replaced question can never be answered.
        if let Some(card) = self.ask_card.as_ref()
            && card.request_id != request_id
            && (tool_call_id.is_empty() || card.tool_call_id != tool_call_id)
        {
            match self
                .queued_asks
                .iter_mut()
                .find(|ask| ask.request_id == request_id)
            {
                Some(existing) if snapshot.revision >= existing.revision => *existing = snapshot,
                Some(_) => return,
                None => self.queued_asks.push_back(snapshot),
            }
            cx.notify();
            return;
        }
        let previous = self
            .ask_card
            .as_ref()
            .filter(|card| card.request_id == request_id);
        let form = form::FormDraft::revise(
            snapshot.body.as_deref(),
            previous.map(|card| (&card.form, card.body.as_deref())),
        );
        let draft = previous.map(|card| card.draft(cx));
        let legacy_draft_reset = previous.is_some_and(|card| card.legacy_draft_reset);
        let mut card = AskCard::new(snapshot.request_id, snapshot.questions);
        card.tool_call_id = snapshot.tool_call_id;
        card.kind = snapshot.kind;
        card.requester_label = snapshot.requester_label;
        card.revision = snapshot.revision;
        card.body = snapshot.body;
        card.form = form;
        card.legacy_draft_reset = legacy_draft_reset;
        self.ask_card = Some(card);
        self.prepare_ask_inputs(cx);
        if let (Some(draft), Some(card)) = (draft, self.ask_card.as_mut()) {
            if draft.matches_questions(&card.questions) {
                card.restore_draft(draft, cx);
            } else if card.carry_over_answers(&draft, cx) {
                card.legacy_draft_reset = true;
            }
        } else if self.pending_ask_draft.as_ref().is_some_and(|draft| {
            self.ask_card
                .as_ref()
                .is_some_and(|card| draft.matches_questions(&card.questions))
        }) && let (Some(draft), Some(card)) =
            (self.pending_ask_draft.take(), self.ask_card.as_mut())
        {
            card.restore_draft(draft, cx);
        }
        self.stick_to_bottom = true;
        cx.notify();
    }

    fn recoverable_ask(&self) -> Option<(&str, Vec<AskQuestion>)> {
        let mut seen = HashSet::new();
        self.items.iter().rev().find_map(|item| {
            let Item::Tool {
                call_id,
                name,
                input,
                done,
                ..
            } = item
            else {
                return None;
            };
            // History and the event stream can both supply the same tool row.
            // Only the most recent state of that call can reopen a card.
            if name != "ask" || call_id.is_empty() || !seen.insert(call_id.as_str()) || *done {
                return None;
            }
            let request_id = format!("ask-{call_id}");
            if self.answered_asks.contains(&request_id)
                || self.unavailable_asks.contains_key(&request_id)
            {
                return None;
            }
            let AskToolInput { questions } = serde_json::from_str(input).ok()?;
            (!questions.is_empty()).then_some((call_id.as_str(), questions))
        })
    }

    pub(super) fn schedule_ask_recovery(&mut self, cx: &mut Context<Self>) {
        if self.ask_card.is_some() || self.ask_recovery.is_some() {
            return;
        }
        let Some((call_id, _)) = self.recoverable_ask() else {
            return;
        };
        let call_id = call_id.to_owned();
        let grace = cx.background_executor().timer(Duration::from_secs(1));
        self.ask_recovery = Some(cx.spawn(async move |panel, cx| {
            grace.await;
            let _ = panel.update(cx, |panel, cx| {
                panel.ask_recovery = None;
                if panel.ask_card.is_some() {
                    return;
                }
                match panel.recoverable_ask() {
                    Some((current, questions)) if current == call_id => {
                        panel.show_ask(
                            &format!("ask-{call_id}"),
                            &call_id,
                            &questions,
                            AskKind::Question,
                            None,
                            cx,
                        );
                    }
                    Some(_) => panel.schedule_ask_recovery(cx),
                    None => {}
                }
            });
        }));
    }

    pub(super) fn ask_result_images(&self, call_id: &str) -> Vec<(usize, &TranscriptImage)> {
        self.items.iter().enumerate().filter_map(|(index, item)| match item {
            Item::Image(image)
                if matches!(&image.source, jcode_sdk::RenderedImageSource::ToolResult { tool_name } if tool_name == "ask")
                    && matches!(&image.anchor, Some(jcode_sdk::RenderedImageAnchor::ToolCall { id }) if id == call_id) => Some((index, image)),
            _ => None,
        }).collect()
    }

    pub(super) fn ask_editor_focused(&self, window: &Window, cx: &App) -> bool {
        self.ask_card
            .as_ref()
            .is_some_and(|card| card.focused_editor(window, cx).is_some())
    }

    pub(crate) fn capture_focused_ask_voice_target(&mut self, window: &Window, cx: &App) -> bool {
        let Some(card) = self.ask_card.as_mut() else {
            return false;
        };
        let Some(editor) = card.focused_editor(window, cx) else {
            return false;
        };
        card.voice_target = Some(editor);
        true
    }

    fn render_ask_microphone(
        &self,
        q: usize,
        option: Option<usize>,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let theme = Theme::global();
        let active = self.voice_active()
            && self.ask_card.as_ref().and_then(|card| card.voice_target) == Some((q, option));
        crate::keyboard::button(div().id(("ask-voice", q * 16 + option.map_or(0, |o| o + 1))))
            .debug_selector(move || format!("ask-voice-{q}-{}", option.map_or(0, |o| o + 1)))
            .relative()
            .size(px(28.))
            .rounded_full()
            .cursor_pointer()
            .bg(if active { theme.ERROR } else { theme.TOOL_BG })
            .child({
                let icon = div()
                    .absolute()
                    .inset_0()
                    .when(active, |el| {
                        el.debug_selector(move || {
                            format!(
                                "ask-voice-recording-indicator-{q}-{}",
                                option.map_or(0, |o| o + 1)
                            )
                        })
                    })
                    .child(jcode_desktop_voice::chrome::voice_microphone_face(
                        if active {
                            crate::theme::to_hsla(theme.BG)
                        } else {
                            crate::theme::to_hsla(theme.TEXT_DIM)
                        },
                    ));
                if active {
                    gpui::AnimationExt::with_animation(
                        icon,
                        ("ask-voice-pulse", q * 16 + option.map_or(0, |o| o + 1)),
                        gpui::Animation::new(std::time::Duration::from_millis(1200))
                            .repeat()
                            .with_easing(gpui::pulsating_between(0.5, 1.0)),
                        |el, opacity| el.opacity(opacity),
                    )
                    .into_any_element()
                } else {
                    icon.into_any_element()
                }
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                if !this.voice_active()
                    && let Some(card) = this.ask_card.as_mut()
                {
                    card.voice_target = Some((q, option));
                }
                if let Some(input) = this.ask_voice_input() {
                    window.focus(&input.read(cx).editor_focus(), cx);
                }
                window.dispatch_action(Box::new(voice::ToggleVoice), cx);
                cx.stop_propagation();
            }))
            .into_any_element()
    }

    pub(super) fn handle_ask_editor_submit(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(card) = self.ask_card.as_ref() else {
            return false;
        };
        let Some((q, option)) = card.focused_editor(window, cx) else {
            return false;
        };
        // Enter in a comment must not advance or submit the Ask.
        if option.is_none() && q == card.cursor_question && card.other[q].is_some() {
            self.advance_ask(window, cx);
        }
        true
    }

    fn advance_ask(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(card) = self.ask_card.as_mut().filter(|card| !card.submitting()) else {
            return;
        };
        if card.cursor_question + 1 < card.tab_count() {
            card.switch_tab(card.cursor_question + 1);
            window.focus(&self.focus_handle, cx);
            cx.notify();
        } else {
            let response = card.response_with_images(cx);
            self.answer_ask(response, cx);
        }
    }

    pub(super) fn prepare_ask_inputs(&mut self, cx: &mut Context<Self>) {
        let Some(card) = self.ask_card.as_ref() else {
            return;
        };
        let snapshot = card.snapshot_key();
        let counts: Vec<usize> = card.questions.iter().map(|q| q.options.len()).collect();
        let mut other_inputs = Vec::new();
        let mut comment_inputs = Vec::new();
        for (q, count) in counts.into_iter().enumerate() {
            let panel = cx.weak_entity();
            let snapshot_key = snapshot.clone();
            other_inputs.push(cx.new(|cx| {
                PromptInput::embedded_editor(cx, "Your own answer…").with_on_change(
                    move |text, app| {
                        let _ = panel.update(app, |panel, cx| {
                            if let Some(card) = panel
                                .ask_card
                                .as_mut()
                                .filter(|card| card.is_snapshot(&snapshot_key))
                            {
                                card.set_other(q, text);
                                cx.notify();
                            }
                        });
                    },
                )
            }));
            let mut inputs = Vec::new();
            for o in 0..count {
                let panel = cx.weak_entity();
                let snapshot_key = snapshot.clone();
                inputs.push(cx.new(|cx| {
                    PromptInput::embedded_editor(cx, "Add a comment…").with_on_change(
                        move |text, app| {
                            let _ = panel.update(app, |panel, cx| {
                                if let Some(card) = panel
                                    .ask_card
                                    .as_mut()
                                    .filter(|card| card.is_snapshot(&snapshot_key))
                                {
                                    card.set_comment(q, o, text);
                                    cx.notify();
                                }
                            });
                        },
                    )
                }));
            }
            comment_inputs.push(inputs);
        }
        if let Some(card) = self.ask_card.as_mut() {
            card.other_inputs = other_inputs;
            card.comment_inputs = comment_inputs;
            card.focus_scope = Some(cx.focus_handle());
            card.tab_focus = (0..card.tab_count()).map(|_| cx.focus_handle()).collect();
            card.option_focus = card
                .questions
                .iter()
                .map(|q| (0..q.options.len()).map(|_| cx.focus_handle()).collect())
                .collect();
        }
    }

    pub(crate) fn ask_response_settled(
        &mut self,
        request_id: &str,
        attempt_id: u64,
        result: Result<(), crate::harness::AskResponseError>,
        cx: &mut Context<Self>,
    ) {
        use crate::harness::AskResponseError;
        if self.settle_approval(request_id, attempt_id, &result, cx) {
            return;
        }
        let Some(card) = self
            .ask_card
            .as_mut()
            .filter(|card| card.request_id == request_id && card.attempt_id == Some(attempt_id))
        else {
            return;
        };
        match result {
            Ok(()) => {
                self.answered_asks.insert(request_id.to_owned());
                self.close_ask_card(cx);
            }
            Err(AskResponseError::Stale) => {
                self.unavailable_asks
                    .insert(request_id.to_owned(), self.ask_attachment_id);
                self.items.push(super::Item::error(
                    "This question is no longer pending. Your answer was not accepted.".into(),
                ));
                self.close_ask_card(cx);
            }
            Err(AskResponseError::ConnectionChanged) => {
                card.attempt_id = None;
                card.submit_error = Some(ASK_CONNECTION_CHANGED.into());
            }
            Err(AskResponseError::Failed(error)) => {
                card.attempt_id = None;
                card.submit_error = Some(error);
            }
        }
        cx.notify();
    }

    /// An ask shown here was answered on another client or the call that asked
    /// stopped. Drop its card before anyone types an answer that can no longer
    /// be taken, and say why in its place.
    pub(crate) fn ask_closed(
        &mut self,
        request_id: &str,
        closure: &AskClosure,
        cx: &mut Context<Self>,
    ) {
        let screen_kind = self
            .ask_card
            .as_ref()
            .filter(|card| card.request_id == request_id)
            .map(|card| card.kind);
        let kind = screen_kind.or_else(|| {
            self.queued_asks
                .iter()
                .find(|ask| ask.request_id == request_id)
                .map(|ask| ask.kind)
        });
        match closure {
            AskClosure::Answered { .. } => {
                self.answered_asks.insert(request_id.to_owned());
            }
            // A replay on a later attachment may ask it again.
            AskClosure::Withdrawn { .. } => {
                self.unavailable_asks
                    .insert(request_id.to_owned(), self.ask_attachment_id);
            }
        }
        if let Some(group) = self.approval_group.as_mut() {
            group.forget(request_id);
        }
        self.queued_asks.retain(|ask| ask.request_id != request_id);
        if let Some(kind) = kind {
            self.items
                .push(super::Item::SwarmWorkerNotice(closure.notice(kind)));
        }
        if screen_kind.is_some() {
            self.close_ask_card(cx);
        }
        cx.notify();
    }

    fn close_ask_card(&mut self, cx: &mut Context<Self>) {
        self.cancel_ask_voice(cx);
        self.ask_focus_return = self.ask_card.take().and_then(|card| card.focus_scope);
        self.pending_ask_draft = None;
        self.show_next_queued_ask(cx);
        self.schedule_ask_recovery(cx);
    }

    pub(crate) fn reconcile_asks(
        &mut self,
        attachment_id: u64,
        pending: Option<&[String]>,
        cx: &mut Context<Self>,
    ) {
        if attachment_id <= self.ask_attachment_id {
            return;
        }
        let previous_attachment = std::mem::replace(&mut self.ask_attachment_id, attachment_id);
        if let Some(group) = self.approval_group.as_mut() {
            group.reconnect();
        }
        if let Some(card) = self.ask_card.as_mut()
            && card.attempt_id.take().is_some()
        {
            card.submit_error = Some(ASK_CONNECTION_CHANGED.into());
        }
        if let Some(pending) = pending {
            self.ask_recovery = None;
            self.unavailable_asks.retain(|id, _| !pending.contains(id));
            for item in &self.items {
                if let super::Item::Tool {
                    name,
                    call_id,
                    done: false,
                    ..
                } = item
                    && name == "ask"
                    && !call_id.is_empty()
                {
                    let request_id = format!("ask-{call_id}");
                    if !pending.contains(&request_id) {
                        self.unavailable_asks
                            .entry(request_id)
                            .or_insert(previous_attachment);
                    }
                }
            }
            self.queued_asks.retain(|ask| {
                let still_pending = pending.contains(&ask.request_id);
                if !still_pending {
                    self.unavailable_asks
                        .insert(ask.request_id.clone(), previous_attachment);
                }
                still_pending
            });
            if let Some(card) = self
                .ask_card
                .as_ref()
                .filter(|card| !pending.contains(&card.request_id))
            {
                self.unavailable_asks
                    .insert(card.request_id.clone(), previous_attachment);
                self.items.push(super::Item::error(
                    "This question is no longer pending. No answer was sent on reconnect.".into(),
                ));
                self.close_ask_card(cx);
            }
            self.schedule_ask_recovery(cx);
        }
        cx.notify();
    }

    /// Retire a queued question whose tool finished without it being shown.
    pub(super) fn forget_queued_ask(&mut self, call_id: &str) {
        self.queued_asks.retain(|ask| {
            ask.revision.is_some()
                || (ask.tool_call_id != call_id
                    && ask.request_id.strip_prefix("ask-") != Some(call_id))
        });
    }

    /// Show the oldest question still waiting once the card is free.
    pub(super) fn show_next_queued_ask(&mut self, cx: &mut Context<Self>) {
        while self.ask_card.is_none() {
            let Some(next) = self.queued_asks.pop_front() else {
                return;
            };
            self.show_ask_snapshot(next, cx);
        }
    }
}

// Keys: one map for every list answered from the keyboard (`choice_keys`).

impl Panel {
    pub(super) fn handle_ask_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(card) = self.ask_card.as_ref().filter(|card| !card.submitting()) else {
            return false;
        };
        if card.questions.is_empty() || self.ask_head_is_grouped() {
            return false;
        }
        let key = event.keystroke.key.as_str();
        let modifiers = event.keystroke.modifiers;
        let chord = Chord {
            key,
            shift: modifiers.shift,
            other_modifier: modifiers.control
                || modifiers.alt
                || modifiers.platform
                || modifiers.function,
        };
        let editing = card.focused_editor(window, cx).is_some();
        let q = card.cursor_question;
        let count = card
            .questions
            .get(q)
            .map_or(0, |question| question.options.len());
        if editing {
            return match choice_keys::classify(chord, Scope::Text, count) {
                Some(ChoiceKey::Dismiss) => {
                    window.focus(&self.focus_handle, cx);
                    cx.notify();
                    true
                }
                Some(ChoiceKey::NextGroup) => {
                    window.focus(&self.focus_handle, cx);
                    self.next_ask_tab(true, window, cx);
                    true
                }
                Some(ChoiceKey::Confirm) => self.handle_ask_editor_submit(window, cx),
                _ => false,
            };
        }
        // The card's own selectable text (its question) takes focus when clicked.
        let keys_here = self.focus_handle.is_focused(window)
            || [&self.transcript_selection, &self.applet_selection]
                .iter()
                .any(|selection| selection.read(cx).focus_handle().is_focused(window));
        if chord.other_modifier || !keys_here {
            return false;
        }
        let action = choice_keys::classify(chord, Scope::List, count);
        let Some(card) = self.ask_card.as_mut() else {
            return false;
        };
        let at = card.cursor_option;
        match action {
            Some(ChoiceKey::Dismiss) => {
                card.keys_released = true;
                self.focus_input(window, cx);
            }
            Some(ChoiceKey::Confirm) => {
                self.confirm_ask_row(window, cx);
                return true;
            }
            Some(ChoiceKey::PrevGroup) if card.approval().is_some() => card.step_cursor(-1),
            Some(ChoiceKey::NextGroup) if card.approval().is_some() && key != "tab" => {
                card.step_cursor(1)
            }
            Some(ChoiceKey::PrevGroup) => card.switch_tab(q.saturating_sub(1)),
            Some(ChoiceKey::NextGroup) => {
                self.next_ask_tab(key == "tab", window, cx);
                return true;
            }
            Some(ChoiceKey::Prev) => card.step_cursor(-1),
            Some(ChoiceKey::Next) => card.step_cursor(1),
            Some(ChoiceKey::Toggle) if card.questions[q].multi_select && at < count => {
                card.toggle(q, at)
            }
            Some(ChoiceKey::Pick(option)) => {
                card.move_cursor(option);
                if card.questions[q].multi_select {
                    card.toggle(q, option);
                } else {
                    card.select(q, option);
                }
            }
            None if key == "n" && at < count && card.approval().is_none() => {
                card.open_comment(q, at);
                if let Some(input) = card.comment_inputs.get(q).and_then(|inputs| inputs.get(at)) {
                    let focus = input.read(cx).editor_focus();
                    window.focus(&focus, cx);
                }
            }
            _ => return false,
        }
        cx.notify();
        true
    }

    /// Tab and Right: the next question. Past the last tab Right stays and Tab hands
    /// the keys to the composer.
    fn next_ask_tab(&mut self, release: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(card) = self.ask_card.as_mut() else {
            return;
        };
        if card.cursor_question + 1 < card.tab_count() {
            card.switch_tab(card.cursor_question + 1);
        } else if release {
            card.keys_released = true;
            self.focus_input(window, cx);
        }
        cx.notify();
    }

    /// Enter on the highlighted row. An option is picked (a multi-select that has nothing
    /// yet takes it, one that has keeps what it has) and the card moves on; the own-answer
    /// row opens its field; on the review a question row reopens that question and the
    /// submit stop sends the answers.
    fn confirm_ask_row(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(card) = self.ask_card.as_mut() else {
            return;
        };
        let (q, at) = (card.cursor_question, card.cursor_option);
        if card.on_own_answer() {
            if let Some(input) = card.other_inputs.get(q) {
                window.focus(&input.read(cx).editor_focus(), cx);
            }
        } else if q >= card.questions.len() {
            if at < card.questions.len() {
                card.switch_tab(at);
            } else {
                self.advance_ask(window, cx);
                return;
            }
        } else {
            let unanswered = card.chosen[q].is_empty() && card.other[q].is_none();
            if !card.questions[q].multi_select || unanswered {
                card.select(q, at);
            }
            self.advance_ask(window, cx);
            return;
        }
        cx.notify();
    }
}

// Submission: the only code that builds and sends the wire response, so a
// change to the answer wire touches this section only.
impl AskCard {
    pub fn response(&self) -> AskResponse {
        let answers = self
            .questions
            .iter()
            .enumerate()
            .map(|(q, question)| {
                let mut idx = self.chosen[q].clone();
                idx.sort_unstable();
                AskAnswer {
                    selected: idx
                        .into_iter()
                        .filter_map(|i| question.options.get(i).map(|o| o.label.clone()))
                        .collect(),
                    other: self.other[q].clone(),
                    comments: self.chosen[q]
                        .iter()
                        .filter_map(|&i| {
                            let text = self.comments[q].get(i)?.trim();
                            let label = &question.options.get(i)?.label;
                            (!text.is_empty()).then(|| (label.clone(), text.to_owned()))
                        })
                        .collect(),
                    other_images: Vec::new(),
                    comment_images: Default::default(),
                }
            })
            .collect();
        AskResponse {
            answers: (!self.questions.is_empty()).then_some(answers),
            fields: self
                .form
                .submission(self.body.as_deref(), self.kind.is_human_approval()),
            revision: self.revision,
        }
    }

    /// Snapshot only the active answers, in marker order, immediately before
    /// dispatch. Images belonging to deselected choices are never sent.
    pub(super) fn response_with_images(&self, cx: &App) -> AskResponse {
        fn images(input: &Entity<PromptInput>, cx: &App) -> Vec<(String, String)> {
            let snapshot = input.read(cx).snapshot();
            let mut attachments = snapshot.attachments;
            attachments
                .sort_by_key(|image| snapshot.content.find(&image.label).unwrap_or(usize::MAX));
            attachments
                .into_iter()
                .map(|image| (image.media_type, image.encoded))
                .collect()
        }
        let mut response = self.response();
        if let Some(answers) = response.answers.as_mut() {
            for (q, answer) in answers.iter_mut().enumerate() {
                if answer.other.is_some()
                    && let Some(input) = self.other_inputs.get(q)
                {
                    answer.other_images = images(input, cx);
                }
                for &o in &self.chosen[q] {
                    if let (Some(option), Some(input)) = (
                        self.questions[q].options.get(o),
                        self.comment_inputs.get(q).and_then(|inputs| inputs.get(o)),
                    ) {
                        let attachments = images(input, cx);
                        if !attachments.is_empty() {
                            answer
                                .comment_images
                                .insert(option.label.clone(), attachments);
                        }
                    }
                }
            }
        }
        response
    }
}

impl Panel {
    pub(super) fn answer_ask(&mut self, mut response: AskResponse, cx: &mut Context<Self>) {
        self.cancel_ask_voice(cx);
        let Some(card) = self.ask_card.as_mut() else {
            return;
        };
        if card.submitting() {
            return;
        }
        static NEXT_ATTEMPT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let attempt_id = NEXT_ATTEMPT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        card.attempt_id = Some(attempt_id);
        card.submit_error = None;
        response.revision = card.revision;
        self.bridge.send(Command::AskResponse {
            session_id: self.session_id.clone(),
            request_id: card.request_id.clone(),
            attachment_id: self.ask_attachment_id,
            attempt_id,
            response,
        });
        cx.notify();
    }
}

// The card's view: a compact, resizable card with rich questions. Questions and
// option descriptions go through the chat's markdown renderer and an applet
// mounted on the ask call renders with the applet surface; long content scrolls
// inside the card, and the tab strip and answer row never wrap. The card is as
// tall as its content, up to a cap.
const COMMENT_ICON: &[u8] = include_bytes!("../../../../../assets/icons/comment.svg");

/// A card taller than this share of the window would cover the conversation it
/// is asking about, so it scrolls instead. Dragging the handle can lower the cap
/// or raise it up to `MAX_WINDOW_SHARE`; the card is never taller than its content.
const DEFAULT_WINDOW_SHARE: f32 = 0.45;
const MAX_WINDOW_SHARE: f32 = 0.8;
/// The lowest height a drag can set: the tab strip, one option and the answer row.
const MIN_HEIGHT: f32 = 120.;
/// Markdown row numbers for card text, clear of every transcript row.
const MARKDOWN_ROW: usize = 1 << 40;

fn ask_action(
    id: &'static str,
    label: &'static str,
    icon: &'static [u8],
    primary: bool,
    enabled: bool,
    highlighted: bool,
) -> gpui::Stateful<gpui::Div> {
    let theme = Theme::global();
    div()
        .id(id)
        .debug_selector(move || id.into())
        .when(enabled, crate::keyboard::button)
        .flex_none()
        .size(px(26.))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .border_1()
        .border_color(if highlighted {
            theme.ACCENT
        } else {
            gpui::rgba(0x0000_0000)
        })
        .bg(if primary {
            theme.ACCENT_DIM
        } else {
            theme.TOOL_BG
        })
        .when(enabled, |el| {
            el.cursor_pointer().hover(|el| el.bg(theme.ACCENT_DIM))
        })
        .tooltip(move |_, cx| cx.new(|_| CardActionTooltip(label)).into())
        .child(gpui::svg().data(icon).size(px(16.)).text_color(if enabled {
            theme.TEXT
        } else {
            theme.TEXT_FAINT
        }))
}

/// A small round icon button pinned in an option row's right margin.
fn row_button(
    id: &'static str,
    index: usize,
    tip: &'static str,
    icon: &'static [u8],
    lit: bool,
) -> gpui::Stateful<gpui::Div> {
    let theme = Theme::global();
    crate::keyboard::button(div().id((id, index)))
        .flex_none()
        .size(px(22.))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .cursor_pointer()
        .bg(theme.TOOL_BG)
        .border_1()
        .border_color(if lit {
            theme.ACCENT
        } else {
            theme.INPUT_BORDER
        })
        .hover(|el| el.bg(theme.ACCENT_DIM))
        .tooltip(move |_, cx| cx.new(|_| CardActionTooltip(tip)).into())
        .child(gpui::svg().data(icon).size(px(12.)).text_color(if lit {
            theme.ACCENT
        } else {
            theme.TEXT
        }))
}

impl AskCard {
    /// What a hidden-window run can read of the card beyond its answers: where
    /// the keyboard is.
    pub(in crate::panel) fn ux_state(
        &self,
        panel_focused: bool,
        window: &Window,
        cx: &App,
    ) -> serde_json::Value {
        let focus = match self.focused_editor(window, cx) {
            Some((_, None)) => "free-text",
            Some((_, Some(_))) => "comment",
            None if panel_focused => "options",
            None => "elsewhere",
        };
        serde_json::json!({"focus": focus, "keys_released": self.keys_released})
    }
}

impl Panel {
    /// The bounds a drag may give the card, and the height it has by default.
    /// Measured against the window: the room above the composer shrinks as the
    /// card grows, so it cannot size the card it is measured around.
    fn ask_height(
        &self,
        window: &Window,
    ) -> (std::ops::RangeInclusive<gpui::Pixels>, gpui::Pixels) {
        let window_height = window.viewport_size().height;
        (
            px(MIN_HEIGHT)..=(window_height * MAX_WINDOW_SHARE).max(px(MIN_HEIGHT)),
            (window_height * DEFAULT_WINDOW_SHARE).max(px(MIN_HEIGHT)),
        )
    }

    fn render_ask_nav(&self, card: &AskCard, window: &Window, cx: &mut Context<Self>) -> gpui::Div {
        let last_tab = card.cursor_question + 1 >= card.tab_count();
        let enabled = !card.submitting();
        // On the review the cursor's last stop is the button that sends the answers.
        let submit_stop = card.cursor_question >= card.questions.len()
            && card.cursor_option == card.questions.len()
            && self.focus_handle.is_focused(window);
        let (id, label, icon): (_, _, &[u8]) = if last_tab {
            (
                "ask-submit",
                if enabled { "Submit" } else { "Sending…" },
                include_bytes!("../../../../../assets/icons/arrow-right-to-line.svg"),
            )
        } else {
            (
                "ask-next",
                "Next",
                include_bytes!("../../../../../assets/icons/arrow-right.svg"),
            )
        };
        div()
            .flex_none()
            .flex()
            .gap_1()
            .when(card.cursor_question > 0, |el| {
                el.child(
                    ask_action(
                        "ask-back",
                        "Back",
                        include_bytes!("../../../../../assets/icons/arrow-left.svg"),
                        false,
                        enabled,
                        false,
                    )
                    .when(enabled, |el| {
                        el.on_click(cx.listener(|this, _, window, cx| {
                            if let Some(card) = this.ask_card.as_mut() {
                                card.switch_tab(card.cursor_question.saturating_sub(1));
                                window.focus(&this.focus_handle, cx);
                                cx.notify();
                            }
                        }))
                    }),
                )
            })
            .child(
                ask_action(id, label, icon, true, enabled, submit_stop).when(enabled, |el| {
                    let snapshot = card.snapshot_key();
                    el.on_click(cx.listener(move |this, _, window, cx| {
                        if this
                            .ask_card
                            .as_ref()
                            .is_some_and(|card| card.is_snapshot(&snapshot))
                        {
                            this.advance_ask(window, cx);
                        }
                    }))
                }),
            )
    }

    /// Markdown through the chat's renderer, in the card's own selection scope.
    fn ask_markdown(
        &self,
        card: &AskCard,
        source: &str,
        key: String,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        crate::markdown::render_ask_text(
            source,
            MARKDOWN_ROW,
            &format!("ask-{}-{key}", card.request_id),
            &self.applet_selection,
            window,
            cx,
            self.media_preview_handler(cx),
        )
        .into_any_element()
    }

    fn render_ask_tabs(&self, card: &AskCard, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let theme = Theme::global();
        let mut tabs = div()
            .id("ask-tabs")
            .debug_selector(|| "ask-tabs".into())
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap_1()
            .overflow_hidden();
        // One question is a card with a title, not a strip with one numbered tab.
        if card.tab_count() == 1 {
            let title = card
                .questions
                .first()
                .and_then(|question| question.header.as_deref())
                .map(str::trim)
                .filter(|header| !header.is_empty())
                .unwrap_or("Question")
                .to_owned();
            return tabs
                .child(
                    div()
                        .debug_selector(|| "ask-title".into())
                        .min_w_0()
                        // As tall as the discard button beside it, like the tab strip.
                        .min_h(px(26.))
                        .flex()
                        .items_center()
                        .px_1()
                        .truncate()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.TEXT_DIM)
                        .child(title),
                )
                .child(div().flex_1())
                .children(self.ask_queue_note());
        }
        for q in 0..card.tab_count() {
            let label = match card.questions.get(q) {
                Some(question) => match question.header.as_deref().filter(|s| !s.trim().is_empty())
                {
                    Some(header) => format!("{} {}", q + 1, header.trim()),
                    None => format!("Question {}", q + 1),
                },
                None => "Review".to_owned(),
            };
            let label_selector = format!("ask-tab-label-{label}");
            let button = div().id(("ask-tab", q));
            let button = if let Some(focus) = card.tab_focus.get(q) {
                crate::keyboard::tracked_button(button, focus)
            } else {
                crate::keyboard::button(button)
            };
            tabs = tabs.child(
                button
                    .on_key_down(cx.listener(
                        move |this, event: &gpui::KeyDownEvent, window, cx| {
                            if event.keystroke.modifiers != gpui::Modifiers::default() {
                                return;
                            }
                            let Some(card) = this.ask_card.as_mut() else {
                                return;
                            };
                            let next = match event.keystroke.key.as_str() {
                                "left" => (q + card.tab_count() - 1) % card.tab_count(),
                                "right" => (q + 1) % card.tab_count(),
                                _ => return,
                            };
                            card.switch_tab(next);
                            if let Some(handle) = card.tab_focus.get(next) {
                                window.focus(handle, cx);
                            }
                            cx.stop_propagation();
                            cx.notify();
                        },
                    ))
                    .debug_selector(move || format!("ask-tab-{q}"))
                    .min_w_0()
                    .max_w_full()
                    .px_2p5()
                    .py(px(2.))
                    .rounded_full()
                    .cursor_pointer()
                    .font_weight(FontWeight::SEMIBOLD)
                    .when(card.cursor_question == q, |el| {
                        el.bg(theme.ACCENT_DIM).text_color(theme.TEXT)
                    })
                    .when(card.cursor_question != q, |el| {
                        el.text_color(theme.TEXT_DIM)
                    })
                    .child(
                        div()
                            .debug_selector(move || label_selector)
                            .truncate()
                            .child(label),
                    )
                    .on_click(cx.listener(move |this, event, window, cx| {
                        cx.stop_propagation();
                        if let Some(card) = this.ask_card.as_mut() {
                            card.switch_tab(q);
                            if !matches!(event, gpui::ClickEvent::Keyboard(_)) {
                                window.focus(&this.focus_handle, cx);
                            }
                            cx.notify();
                        }
                    })),
            );
        }
        tabs.children(self.ask_queue_note())
    }

    fn render_ask_mark(card: &AskCard, q: usize, o: usize) -> gpui::Div {
        let theme = Theme::global();
        let multi = card.questions[q].multi_select;
        let selected = card.chosen[q].contains(&o);
        div()
            .debug_selector(move || format!("ask-mark-{q}-{o}"))
            .flex_none()
            .size(px(16.))
            .border_1()
            .border_color(if selected {
                theme.ACCENT
            } else {
                theme.TEXT_DIM
            })
            .when(multi, |el| el.rounded_sm())
            .when(!multi, |el| el.rounded_full())
            .flex()
            .items_center()
            .justify_center()
            .when(!multi, |el| {
                el.child(
                    div()
                        .size(px(8.))
                        .rounded_full()
                        .when(selected, |el| el.bg(theme.ACCENT)),
                )
            })
            .when(multi, |el| {
                let color = theme.ACCENT;
                el.child(
                    gpui::canvas(
                        |_, _, _| (),
                        move |bounds, _, window, _| {
                            if !selected {
                                return;
                            }
                            let mut path = gpui::PathBuilder::stroke(px(2.));
                            path.move_to(bounds.origin + gpui::point(px(2.), px(6.)));
                            path.line_to(bounds.origin + gpui::point(px(4.5), px(9.)));
                            path.line_to(bounds.origin + gpui::point(px(10.), px(2.)));
                            if let Ok(path) = path.build() {
                                window.paint_path(path, color);
                            }
                        },
                    )
                    .size(px(12.)),
                )
            })
    }

    fn render_ask_option(
        &self,
        card: &AskCard,
        q: usize,
        o: usize,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let theme = Theme::global();
        let option = &card.questions[q].options[o];
        let selected = card.chosen[q].contains(&o);
        let has_comment = !card.comments[q][o].trim().is_empty();
        let description = option
            .description
            .as_deref()
            .filter(|d| !d.trim().is_empty());
        let (label, recommended) = shown_label(&option.label);
        let row = div().id(("ask-option-row", q * 16 + o));
        let row = if let Some(focus) = card.option_focus.get(q).and_then(|rows| rows.get(o)) {
            crate::keyboard::tracked_button(row, focus)
        } else {
            crate::keyboard::button(row)
        };
        let row = row
            .on_key_down(
                cx.listener(move |this, event: &gpui::KeyDownEvent, window, cx| {
                    let Some(card) = this.ask_card.as_mut() else {
                        return;
                    };
                    let Some(rows) = card.option_focus.get(q) else {
                        return;
                    };
                    if let Some(next) = crate::keyboard::arrow_peer(event, rows, window, cx) {
                        window.focus(&next, cx);
                        cx.stop_propagation();
                    }
                }),
            )
            .flex()
            .flex_col()
            .min_w_0()
            .px_2()
            .py(px(3.))
            .rounded_lg()
            .cursor_pointer()
            .when(!selected, |el| el.hover(|el| el.bg(theme.INPUT_BG)))
            .child(
                // The label is a stretched block with the indicator and the
                // comment button pinned in its margins. As a shrinking flex item the
                // installed app laid it out as one line yet painted it one
                // letter per line.
                div()
                    .relative()
                    .min_w_0()
                    .min_h(px(22.))
                    .pl(px(24.))
                    .pr(px(28.))
                    .child(
                        Self::render_ask_mark(card, q, o)
                            .absolute()
                            .left_0()
                            .top(px(3.)),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .debug_selector(move || format!("ask-label-{q}-{o}"))
                            .child({
                                let mut title = if o < MAX_NUMBERED {
                                    format!("{}. {label}", o + 1)
                                } else {
                                    label.to_owned()
                                };
                                let recommendation = recommended.then(|| {
                                    title.push_str("  ");
                                    let start = title.len();
                                    title.push_str("Recommended");
                                    (
                                        start..title.len(),
                                        gpui::HighlightStyle {
                                            color: Some(theme.ACCENT.into()),
                                            background_color: Some(theme.ACCENT_DIM.into()),
                                            ..Default::default()
                                        },
                                    )
                                });
                                let text = StyledText::new(title).with_highlights(recommendation);
                                #[cfg(test)]
                                card.label_layouts
                                    .0
                                    .borrow_mut()
                                    .insert((q, o), text.layout().clone());
                                text
                            }),
                    )
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .right_0()
                            .flex()
                            .items_center()
                            .child(
                                row_button(
                                    "ask-comment-button",
                                    q * 16 + o,
                                    "Comment",
                                    COMMENT_ICON,
                                    has_comment,
                                )
                                .debug_selector(move || format!("ask-comment-button-{q}-{o}"))
                                .on_click(cx.listener(
                                    move |this, _, window, cx| {
                                        if let Some(card) = this.ask_card.as_mut() {
                                            card.cursor_option = o;
                                            card.open_comment(q, o);
                                            if let Some(input) = card
                                                .comment_inputs
                                                .get(q)
                                                .and_then(|inputs| inputs.get(o))
                                            {
                                                let focus = input.read(cx).editor_focus();
                                                window.focus(&focus, cx);
                                            }
                                            cx.stop_propagation();
                                            cx.notify();
                                        }
                                    },
                                )),
                            ),
                    ),
            )
            .when_some(description, |el, desc| {
                el.child(
                    div()
                        .min_w_0()
                        .ml(px(24.))
                        .mr(px(28.))
                        .pb_1()
                        .debug_selector(move || format!("ask-description-{q}-{o}"))
                        .text_color(theme.TEXT_DIM)
                        .child(desc.to_owned()),
                )
            })
            .on_click(cx.listener({
                let snapshot = card.snapshot_key();
                move |this, event, window, cx| {
                    cx.stop_propagation();
                    if let Some(card) = this
                        .ask_card
                        .as_mut()
                        .filter(|card| card.is_snapshot(&snapshot))
                    {
                        card.cursor_question = q;
                        card.cursor_option = o;
                        card.toggle(q, o);
                        if !matches!(event, gpui::ClickEvent::Keyboard(_)) {
                            window.focus(&this.focus_handle, cx);
                        }
                        cx.notify();
                    }
                }
            }));
        let editor = card
            .comment_inputs
            .get(q)
            .and_then(|inputs| inputs.get(o))
            .filter(|_| card.comment_open[q][o]);
        let bounds = card.option_bounds.clone();
        div()
            .debug_selector(move || format!("ask-option-{q}-{o}"))
            .relative()
            .flex()
            .flex_col()
            .min_w_0()
            .child(
                gpui::canvas(
                    move |area, _, _| {
                        bounds.borrow_mut().insert(o, area);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .rounded(if editor.is_some() { px(12.) } else { px(16.) })
            .when(selected, |el| el.bg(theme.ACCENT_DIM))
            // Focus changes the outline, not the width used to wrap the options.
            .border_1()
            .when(
                self.focus_handle.is_focused(window) && card.cursor_option == o,
                |el| el.border_color(theme.ACCENT),
            )
            .child(row)
            .when_some(editor, |el, input| {
                el.child(
                    div()
                        .ml(px(30.))
                        .pr_2()
                        .pb_1()
                        .debug_selector(move || format!("ask-comment-{q}-{o}"))
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(embedded_reply_frame(input, selected, window, cx))
                        .child(self.render_ask_microphone(q, Some(o), cx)),
                )
            })
    }

    /// The answers so far, one row per question for the cursor to walk.
    fn render_ask_review(&self, card: &AskCard, window: &Window) -> gpui::Div {
        let theme = Theme::global();
        let answers = card.response().answers.unwrap_or_default();
        let focused = self.focus_handle.is_focused(window);
        let mut review = div()
            .debug_selector(|| "ask-review".into())
            .flex()
            .flex_col()
            .gap_1();
        for (q, (question, answer)) in card.questions.iter().zip(answers).enumerate() {
            let mut values = answer.selected;
            if let Some(other) = answer.other {
                values.push(other);
            }
            let unanswered = values.is_empty();
            let text = if unanswered {
                "Unanswered".to_string()
            } else {
                values.join(", ")
            };
            let mut details = vec![
                div()
                    .when(unanswered, |el| {
                        el.debug_selector(move || format!("ask-review-unanswered-{q}"))
                    })
                    .text_color(theme.TEXT_DIM)
                    .child(text),
            ];
            for &o in &card.chosen[q] {
                let comment = card.comments[q][o].trim();
                if !comment.is_empty() {
                    details.push(
                        div()
                            .debug_selector(move || format!("ask-review-comment-{q}-{o}"))
                            .text_color(theme.TEXT_DIM)
                            .child(format!("{}: {}", question.options[o].label, comment)),
                    );
                }
            }
            review = review.child(
                div()
                    .debug_selector(move || format!("ask-review-row-{q}"))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .px_2()
                    .py(px(3.))
                    .rounded_lg()
                    .border_1()
                    .border_color(if focused && card.cursor_option == q {
                        theme.ACCENT
                    } else {
                        gpui::rgba(0x0000_0000)
                    })
                    .child(format!("{}. {}", q + 1, question.question))
                    .children(details),
            );
        }
        review
    }

    pub(in crate::panel) fn render_ask_card(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let card = self.ask_card.as_ref()?;
        if self.ask_head_is_grouped() {
            return None;
        }
        let theme = Theme::global();
        let (bounds, automatic) = self.ask_height(window);
        // A cap, never a height: the card is as tall as its content up to it, so a
        // remembered drag taller than the content leaves no blank area.
        let height = self.ask_resize.content_cap(automatic, &bounds);
        let measured = Rc::new(Cell::new(height));
        let drag_height = measured.clone();
        let mut body = super::ask_frame::frame("ask-card")
            .when_some(card.focus_scope.as_ref(), |el, scope| el.track_focus(scope))
            .debug_selector(|| "ask-card".into())
            .on_scroll_wheel(
                cx.listener(|this, event: &gpui::ScrollWheelEvent, window, cx| {
                    if let Some(card) = &this.ask_card {
                        let scroll = &card.scroll;
                        if !scroll.bounds().contains(&event.position) {
                            let dy = event.delta.pixel_delta(window.line_height()).y;
                            let y = (scroll.offset().y + dy).clamp(-scroll.max_offset().y, px(0.));
                            scroll.set_offset(gpui::point(scroll.offset().x, y));
                            cx.stop_propagation();
                            cx.notify();
                        }
                    }
                }),
            )
            .relative()
            .gap_1()
            .max_h(height)
            .overflow_hidden()
            .px_2()
            .pt(px(10.))
            .pb_1p5()
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .child(self.ask_resize.handle(
                        "ask-resize",
                        "ask-resize",
                        move || drag_height.get(),
                        bounds,
                        cx,
                    )),
            )
            .child(
                gpui::canvas(
                    move |bounds, _, _| measured.set(bounds.size.height + px(2.)),
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .children(
                card.requester_label
                    .as_ref()
                    .filter(|requester| {
                        // A worker's ask sent to an older daemon names the worker in the
                        // question itself; that text is the label, so do not repeat it.
                        let legacy_prefix = format!("Worker \"{requester}\": ");
                        card.questions.is_empty()
                            || !card
                                .questions
                                .iter()
                                .all(|q| q.question.starts_with(&legacy_prefix))
                    })
                    .map(|requester| {
                        div()
                            .debug_selector(|| "ask-requester".into())
                            .min_w_0()
                            .whitespace_normal()
                            .text_color(theme.TEXT_DIM)
                            .child(format!("From {requester}"))
                    }),
            )
            .children(
                card.submit_error
                    .as_ref()
                    .map(|error| div().text_color(theme.TEXT_DIM).child(error.clone())),
            )
            .children(
                card.form
                    .notice()
                    .map(|notice| div().text_color(theme.TEXT_DIM).child(notice)),
            )
            .when(card.legacy_draft_reset, |el| {
                el.child(
                    div()
                        .text_color(theme.TEXT_DIM)
                        .child("The questions changed. Review your cleared answers."),
                )
            })
            .children(card.held.iter().enumerate().map(|(index, held)| {
                div()
                    .id(("ask-held-answer", index))
                    .debug_selector(move || format!("ask-held-answer-{index}"))
                    .text_color(theme.TEXT_DIM)
                    .child(format!(
                        "Not sent. Your earlier answer to \u{201c}{}\u{201d}: {}",
                        held.question.question,
                        held.summary()
                    ))
            }));
        if let Some(approval) = card.approval() {
            return Some(card.render_approval(self, body, approval, window, cx));
        }
        let enabled = !card.submitting();
        let form_only = card.questions.is_empty();
        body = body.when(!form_only, |body| {
            body.child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(self.render_ask_tabs(card, cx))
                    .child(
                        ask_action(
                            "ask-decline",
                            "Discard",
                            include_bytes!("../../../../../assets/icons/close.svg"),
                            false,
                            enabled,
                            false,
                        )
                        .when(enabled, |el| {
                            let snapshot = card.snapshot_key();
                            el.on_click(cx.listener(move |this, _, _, cx| {
                                if this
                                    .ask_card
                                    .as_ref()
                                    .is_some_and(|card| card.is_snapshot(&snapshot))
                                {
                                    this.answer_ask(AskResponse::declined(), cx);
                                }
                            }))
                        }),
                    ),
            )
        });
        let mut questions = div()
            .id("ask-scroll")
            .debug_selector(|| "ask-scroll".into())
            .flex()
            .flex_col()
            .gap_1()
            .min_w_0()
            .min_h_0()
            .children(self.ask_native_body(card, window, cx));
        let mut reply = None;
        let focused = self.focus_handle.is_focused(window);
        for (q, question) in card
            .questions
            .iter()
            .enumerate()
            .filter(|(q, _)| *q == card.cursor_question)
        {
            let mut block = div()
                .flex()
                .flex_col()
                .gap_0p5()
                .min_w_0()
                .p_1p5()
                .rounded_md()
                .bg(theme.QUOTE_BG)
                .child(
                    div()
                        .min_w_0()
                        .pb_1()
                        .font_family(theme.FONT_AI)
                        .debug_selector(move || format!("ask-question-{q}"))
                        .child(self.ask_markdown(
                            card,
                            question_without_header(&question.question, question.header.as_deref()),
                            format!("q{q}"),
                            window,
                            cx,
                        )),
                );
            if let Some(applet) = self.ask_applet(card, window, cx) {
                block = block.child(
                    div()
                        .min_w_0()
                        .pb_1()
                        .debug_selector(|| "ask-applet".into())
                        .child(applet),
                );
            }
            for o in 0..question.options.len() {
                block = block.child(self.render_ask_option(card, q, o, window, cx));
            }
            if let Some(input) = card.other_inputs.get(q) {
                let own_selected = card.other[q].is_some();
                let on_row = focused && card.on_own_answer();
                reply = Some(
                    div()
                        .debug_selector(move || format!("ask-other-editor-{q}"))
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(
                            embedded_reply_frame(input, own_selected, window, cx)
                                .when(on_row, |el| el.border_color(theme.PANEL_BORDER_FOCUS)),
                        )
                        .child(self.render_ask_microphone(q, None, cx))
                        .into_any_element(),
                );
            }
            questions = questions.child(block);
        }
        if !form_only && card.cursor_question == card.questions.len() {
            questions = questions.child(self.render_ask_review(card, window));
        }
        body = body.child(
            div()
                .relative()
                .flex()
                .flex_col()
                .min_h_0()
                .child(crate::transcript_scroll::tracked_vertical(
                    questions,
                    &card.scroll,
                ))
                .child(crate::scrollbar::vertical(&card.scroll, "ask-scrollbar"))
                .when(card.submitting(), |el| {
                    el.child(div().absolute().inset_0().occlude())
                }),
        );
        Some(
            body.child(
                div()
                    .id("ask-reply-row")
                    .debug_selector(|| "ask-reply-row".into())
                    .flex_none()
                    .relative()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_1()
                    .children(reply)
                    .child(if form_only {
                        self.render_form_actions(card, cx)
                    } else {
                        self.render_ask_nav(card, window, cx)
                    })
                    .when(card.submitting(), |el| {
                        el.child(div().absolute().inset_0().occlude())
                    }),
            )
            .into_any_element(),
        )
    }

    /// The applet mounted on the ask call, drawn by the applet surface.
    fn ask_applet(
        &self,
        card: &AskCard,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let id = crate::applet_runtime::get(cx)
            .tool_card_instance_id(&self.session_id, &card.tool_call_id)?;
        crate::applet_surface::card(&id, false, &self.applet_selection, window, cx)
    }

    fn ask_native_body(
        &self,
        card: &AskCard,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Div> {
        let document = jcode_applet_types::Document {
            revision: card.revision.unwrap_or(0),
            title: String::new(),
            view: card.body.as_deref()?.clone(),
            state: card.form.state(),
            assets: vec![],
        };
        let scope = format!("ask:{}", card.request_id);
        let panel = cx.weak_entity();
        let snapshot = card.snapshot_key();
        let rendered_view = document.view.clone();
        let render = crate::applet_view::RenderCx {
            scope: &scope,
            document: &document,
            assets: &Default::default(),
            selection: &self.applet_selection,
            emit: Rc::new(move |event, app| {
                let crate::applet_view::ViewEvent::SetState { key, value, .. } = event else {
                    return;
                };
                let _ = panel.update(app, |panel, cx| {
                    let Some(card) = panel
                        .ask_card
                        .as_mut()
                        .filter(|card| card.request_id == snapshot.0 && !card.submitting())
                    else {
                        return;
                    };
                    let current = form::fields(card.body.as_deref());
                    let field = current.iter().find(|field| field.id == key);
                    let rendered = form::fields(Some(&rendered_view));
                    // An editor can deliver its deferred keystroke just after a revision arrives.
                    if field.is_some_and(|field| {
                        card.is_snapshot(&snapshot) || rendered.contains(field)
                    }) {
                        card.form.set(key, value);
                        card.submit_error = None;
                        cx.notify();
                    } else if let Some(old) = rendered.iter().find(|field| field.id == key) {
                        card.form.note_reset(&old.props.label);
                        cx.notify();
                    }
                });
            }),
            compact: true,
            control_session: None,
            granted: &[],
            session_tasks: None,
        };
        Some(
            div()
                .debug_selector(|| "ask-native-body".into())
                .min_w_0()
                .px_1()
                .child(crate::applet_view::render(&render, window, cx)),
        )
    }

    fn render_form_actions(&self, card: &AskCard, cx: &mut Context<Self>) -> gpui::Div {
        use crate::components::Pill;
        let action = |label, id, submit, cx: &mut Context<Self>| {
            let snapshot = card.snapshot_key();
            let pill = if submit {
                Pill::primary(id, label)
            } else {
                Pill::secondary(id, label)
            };
            pill.debug_selector(id)
                .disabled(card.submitting())
                .on_click(cx.listener(move |panel, _, _, cx| {
                    let Some(card) = panel
                        .ask_card
                        .as_ref()
                        .filter(|card| card.is_snapshot(&snapshot))
                    else {
                        return;
                    };
                    let response = if submit {
                        card.response()
                    } else {
                        AskResponse::declined()
                    };
                    panel.answer_ask(response, cx);
                }))
        };
        div()
            .flex()
            .gap_1()
            .child(action("Discard", "ask-decline", false, cx))
            .child(action(
                if card.submitting() {
                    "Sending…"
                } else {
                    "Submit"
                },
                "ask-submit",
                true,
                cx,
            ))
    }
}

#[path = "panel_ask_approval.rs"]
mod approval;
#[cfg(test)]
#[path = "panel_ask_tests.rs"]
mod tests;
#[cfg(test)]
#[path = "panel_ask_ux_tests.rs"]
mod ux_tests;
