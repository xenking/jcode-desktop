//! Logical selectable text, independent of virtual-row layout and painting.
use super::*;
use jcode_sdk::api::{CodemodeSummary, MemoryDisplay};
use std::hash::{Hash, Hasher};

use expandable::Open;

type Segments = Vec<(SharedString, SharedString)>;

#[derive(Default)]
pub(super) struct TranscriptTextDocument {
    rows: HashMap<usize, (u64, Segments)>,
    order: Vec<usize>,
    /// The items revision the settled rows were last fingerprinted at. While
    /// it holds, a settled row is the same item it was, so only rows built
    /// from live text, and disclosure changes, need hashing again. Streaming
    /// changes only those, many times a second.
    settled_revision: Option<u64>,
    display: Option<crate::config::DisplayConfig>,
}

impl TranscriptTextDocument {
    #[cfg(test)]
    pub(super) fn sync(
        &mut self,
        items: &Transcript,
        rows: &[TranscriptRenderRow],
        expanded_regions: &HashSet<String>,
    ) -> Option<Segments> {
        self.sync_with_display(
            items,
            rows,
            expanded_regions,
            &crate::config::display(),
            &HashMap::new(),
            &HashMap::new(),
        )
    }

    /// Return a replacement only when text, disclosure state, or row order
    /// changes. Settled markdown is not reparsed on pointer/animation frames.
    pub(super) fn sync_with_display(
        &mut self,
        items: &Transcript,
        rows: &[TranscriptRenderRow],
        expanded_regions: &HashSet<String>,
        display: &crate::config::DisplayConfig,
        codemode_summaries: &HashMap<String, Box<CodemodeSummary>>,
        memory_displays: &HashMap<String, Box<MemoryDisplay>>,
    ) -> Option<Segments> {
        let preferences_changed = self.display.as_ref() != Some(display);
        if preferences_changed {
            self.rows.clear();
            self.settled_revision = None;
            self.display = Some(display.clone());
        }
        let order: Vec<_> = rows.iter().map(|row| row.index).collect();
        let mut changed = preferences_changed || self.order != order;
        let settled_unchanged = self.settled_revision == Some(items.revision());
        for row in rows {
            if let TranscriptRowSource::Group(group) = &row.source {
                let (key, header) = group.selection_header(items);
                let mut segments = vec![header];
                if expanded_regions.contains(&key) {
                    for index in group.children.clone() {
                        let item = &items[index];
                        segments.extend(segments_with_regions(
                            item,
                            index,
                            Open::for_row(expanded_regions, item, index),
                            display,
                            expanded_regions,
                            None,
                            None,
                        ));
                    }
                }
                if self
                    .rows
                    .get(&row.index)
                    .is_none_or(|entry| entry.1 != segments)
                {
                    self.rows.insert(row.index, (0, segments));
                    changed = true;
                }
                continue;
            }
            let item = row.source.item(items);
            let open = Open::for_row(expanded_regions, item, row.index);
            let flags = open.bits();
            let json_candidate = matches!(item, Item::Tool { name, output, .. } if open.card && !matches!(name.as_str(), "bash" | "bg" | "read" | "edit" | "apply_patch" | "diff") && matches!(output.trim_start().chars().next(), Some('{' | '[')));
            let codemode_open = open.card
                && matches!(item, Item::Tool { name, .. } if codemode_card::captures_receipts(name));
            let json_state = if let Item::Tool { call_id, .. } = item
                && (json_candidate || codemode_open)
            {
                let prefix = tool_output::json_prefix(call_id);
                let mut keys: Vec<_> = expanded_regions
                    .iter()
                    .filter(|key| {
                        key.starts_with(&prefix) || (codemode_open && key.starts_with("codemode-"))
                    })
                    .collect();
                keys.sort_unstable();
                let mut hasher = std::collections::hash_map::DefaultHasher::new();
                keys.hash(&mut hasher);
                hasher.finish()
            } else {
                0
            };
            let codemode = match item {
                Item::Tool { name, call_id, .. } if codemode_card::captures_receipts(name) => {
                    codemode_summaries.get(call_id).map(Box::as_ref)
                }
                _ => None,
            };
            if settled_unchanged
                && !matches!(item, Item::Tool { name, .. } if codemode_card::captures_receipts(name))
                && !json_candidate
                && matches!(row.source, TranscriptRowSource::Settled(_))
                && self
                    .rows
                    .get(&row.index)
                    .is_some_and(|entry| entry.0 & Open::MASK == flags)
            {
                continue;
            }
            // The low bits carry the disclosure flags so a settled row
            // skipped above still notices when it is expanded or collapsed.
            let fingerprint = ((fingerprint(item, open, display.screenshot_mode, codemode)
                ^ json_state)
                & !Open::MASK)
                | flags;
            if self
                .rows
                .get(&row.index)
                .is_some_and(|entry| entry.0 == fingerprint)
            {
                continue;
            }
            let memory = match item {
                Item::Tool { call_id, .. } => memory_displays.get(call_id).map(Box::as_ref),
                _ => None,
            };
            let segments = segments_with_regions(
                item,
                row.index,
                open,
                display,
                expanded_regions,
                codemode,
                memory,
            );
            if let Some(entry) = self.rows.get_mut(&row.index) {
                // Input deltas can change the fingerprint without changing any
                // selectable text (for example, arguments after a completed
                // intent in a collapsed tool). Keep the cached segments and
                // selection document, but remember the new fingerprint.
                let row_changed = entry.0 & Open::MASK != flags || entry.1 != segments;
                entry.0 = fingerprint;
                if row_changed {
                    entry.1 = segments;
                    changed = true;
                }
            } else {
                self.rows.insert(row.index, (fingerprint, segments));
                changed = true;
            }
        }
        self.settled_revision = Some(items.revision());
        if !changed {
            return None;
        }
        let retained: HashSet<_> = order.iter().copied().collect();
        self.rows.retain(|index, _| retained.contains(index));
        self.order = order;
        Some(
            self.order
                .iter()
                .flat_map(|index| self.rows[index].1.iter().cloned())
                .collect(),
        )
    }
}

fn fingerprint(
    item: &Item,
    open: Open,
    screenshot_mode: bool,
    codemode: Option<&CodemodeSummary>,
) -> u64 {
    let mut state = std::collections::hash_map::DefaultHasher::new();
    std::mem::discriminant(item).hash(&mut state);
    open.bits().hash(&mut state);
    match item {
        Item::User(text) => {
            text.as_str().hash(&mut state);
            for paste in text.pastes() {
                paste.anchor.hash(&mut state);
                paste.text.hash(&mut state);
            }
        }
        Item::Assistant(text) | Item::AssistantOutput { text, .. } | Item::Reasoning(text) => {
            text.hash(&mut state)
        }
        Item::Error(row) => (&row.message, row.dismissed).hash(&mut state),
        Item::AgentMessage { message, .. } => message.hash(&mut state),
        Item::SideQuestion(question) => question.hash(&mut state),
        Item::Tool {
            call_id,
            name,
            input,
            output,
            error,
            done,
            ask,
        } => {
            call_id.hash(&mut state);
            name.hash(&mut state);
            input.hash(&mut state);
            output.hash(&mut state);
            error.hash(&mut state);
            done.hash(&mut state);
            if let Some(summary) = codemode {
                summary.report_body_bytes.hash(&mut state);
                summary.calls_omitted.hash(&mut state);
                summary.calls.len().hash(&mut state);
                for call in &summary.calls {
                    (
                        &call.tool,
                        &call.action,
                        &call.target,
                        &call.preview,
                        &call.diagnostic,
                        std::mem::discriminant(&call.status),
                        &call.intent,
                        call.subject
                            .as_ref()
                            .map(|subject| (&subject.key, &subject.value)),
                    )
                        .hash(&mut state);
                }
            }
            if name == "ask" && *done {
                // AskSettled can replace only the record. Hash the same text the
                // card projects, not the unchanged acknowledgement from action open.
                decision::questions(
                    ask.as_deref(),
                    input,
                    output,
                    error.as_deref(),
                    screenshot_mode,
                )
                .hash(&mut state);
            }
        }
        Item::BackgroundTask {
            label,
            summary,
            detail,
            done,
            ..
        } => {
            (label, summary, detail, done).hash(&mut state);
        }
        Item::Stopped(notice) => {
            notice.detail.hash(&mut state);
            notice.failure.hash(&mut state);
            notice.retry.hash(&mut state);
        }
        Item::CacheMiss(notice) => notice.text().hash(&mut state),
        Item::ClientDecision(record) => {
            decision::questions(Some(record), "", "", None, screenshot_mode).hash(&mut state);
        }
        Item::ProviderGuardrailRetry { text, .. } => text.hash(&mut state),
        Item::AutoPokeNotice(text) | Item::SwarmWorkerNotice(text) => text.hash(&mut state),
        Item::InterruptionNotice {
            notices,
            skipped_tools,
        } => (notices, skipped_tools).hash(&mut state),
        // A divider's text is selectable, so its state participates in the
        // document hash: expanding it must invalidate the cached document.
        Item::Compaction(row)
        | Item::ModelSwitch(row)
        | Item::Memory(compaction::MemoryRow { row, .. }) => {
            row.content.hash(&mut state);
            row.state.hash(&mut state);
        }
        Item::Wake(row) => {
            row.label().hash(&mut state);
            row.divider.content.hash(&mut state);
            row.divider.state.hash(&mut state);
        }
        Item::Image(_) | Item::ResponseStats(_) | Item::Todos(_) => {}
        Item::Applet(instance) => instance.hash(&mut state),
    }
    state.finish()
}

#[cfg(test)]
fn segments(item: &Item, index: usize, open: Open) -> Segments {
    segments_with_display(item, index, open, &crate::config::display())
}

#[cfg(test)]
pub(super) fn segments_with_display(
    item: &Item,
    index: usize,
    open: Open,
    display: &crate::config::DisplayConfig,
) -> Segments {
    segments_with_regions(item, index, open, display, &HashSet::new(), None, None)
}

fn segments_with_regions(
    item: &Item,
    index: usize,
    open: Open,
    display: &crate::config::DisplayConfig,
    expanded_regions: &HashSet<String>,
    codemode: Option<&CodemodeSummary>,
    memory: Option<&MemoryDisplay>,
) -> Segments {
    if display.screenshot_mode {
        match item {
            Item::AutoPokeNotice(_)
            | Item::BackgroundTask { .. }
            | Item::Image(_)
            | Item::Error(_) => {
                return Vec::new();
            }
            Item::Stopped(notice) => {
                return vec![(
                    format!("{index}-notice-title").into(),
                    notice.title().to_owned().into(),
                )];
            }
            Item::CacheMiss(_) => {
                return vec![(format!("{index}-notice-title").into(), "Cache miss".into())];
            }
            _ => {}
        }
    }
    let mut result = Vec::new();
    let mut push = |key: String, text: String| {
        if !text.is_empty() {
            result.push((key.into(), text.into()));
        }
    };
    match item {
        Item::AutoPokeNotice(text) => push(format!("{index}-auto-poke"), text.clone()),
        Item::User(text) if jcode_sdk::todo::is_auto_poke_message(text) => {
            push(
                format!("{index}-auto-poke"),
                super::queue::PokeText::notice(text),
            );
        }
        Item::User(text) => {
            let (text, _) = super::voice::tag::strip(text);
            return markdown::selection_segments(&text, index, false, true);
        }
        Item::Assistant(text) | Item::AssistantOutput { text, .. } => {
            return markdown::selection_segments(text, index, false, false);
        }
        Item::AgentMessage { message, .. } if open.details => {
            return markdown::selection_segments(
                agent_message::dm_body(message),
                index,
                false,
                false,
            );
        }
        Item::AgentMessage { .. } => {}
        Item::SideQuestion(question) if open.details => {
            return question.selection_segments(index);
        }
        Item::SideQuestion(_) => {}
        Item::Reasoning(text) => return markdown::selection_segments(text, index, true, false),
        Item::Tool {
            call_id,
            name,
            input,
            output,
            error,
            done,
            ask,
            ..
        } => {
            if let Some(reason) = classify::blocked_question(item) {
                push(
                    format!("blocked-ask-heading-{index}"),
                    decision::BLOCKED_HEADING.into(),
                );
                if let Some(reason) =
                    decision::visible_blocked_reason(reason, display.screenshot_mode)
                {
                    push(format!("blocked-ask-{index}"), reason.to_owned());
                }
                return result;
            }
            if name == "ask" && *done {
                return super::decision::selection_segments(
                    index,
                    ask.as_deref(),
                    input,
                    output,
                    error.as_deref(),
                    display.screenshot_mode,
                )
                .into_iter()
                .map(|(key, text)| (key.into(), text.into()))
                .collect();
            }
            if name == jcode_sdk::api::inline_html::NAME
                && *done
                && error.is_none()
                && output.trim() == jcode_sdk::api::inline_html::RECEIPT
            {
                return result;
            }
            if let Some(card) = memory_card::for_item(item, memory) {
                return memory_card::selection_segments(
                    &card,
                    index,
                    open.card,
                    display.screenshot_mode,
                );
            }
            if display.screenshot_mode {
                return result;
            }
            if let Some(summary) = codemode.filter(|summary| codemode_card::grouped(name, summary))
            {
                let batch = !classify::is_codemode(name);
                let wrapper = if batch { "batch" } else { "codemode" };
                let (key, label) =
                    tool_group::wrapper_selection_header(call_id, wrapper, input, summary);
                push(key, label);
                if open.card {
                    let segments = if batch {
                        codemode_card::batch_detail_segments(
                            index,
                            call_id,
                            output,
                            error.as_deref(),
                            summary,
                            expanded_regions,
                        )
                    } else {
                        codemode_card::detail_segments(
                            index,
                            call_id,
                            input,
                            output,
                            error.as_deref(),
                            Some(summary),
                            expanded_regions,
                        )
                    };
                    for (key, text) in segments {
                        push(key, text);
                    }
                }
                return result;
            }
            push(format!("tool-name-{index}"), name.clone());
            push(
                format!("tool-summary-{index}"),
                completed_tool_summary(name, input, *done && error.is_none()),
            );
            if open.card && classify::is_codemode(name) && *done {
                for (key, text) in codemode_card::detail_segments(
                    index,
                    call_id,
                    input,
                    output,
                    error.as_deref(),
                    codemode,
                    expanded_regions,
                ) {
                    push(key, text);
                }
                return result;
            }
            if open.card {
                if classify::is_swarm(name) {
                    push(
                        format!("tool-detail-{index}"),
                        swarm_card::detail(name, input, output, error.as_deref()),
                    );
                    return result;
                }
                let files = if display.diff_display != crate::config::DiffDisplay::Off {
                    diff_review::inline_result_files(
                        name,
                        input,
                        if error.is_none() { output } else { "" },
                    )
                } else {
                    std::sync::Arc::new(Vec::new())
                };
                for (file_index, file) in files.iter().enumerate() {
                    let key = diff_review::edit_preview_key(call_id, file_index);
                    push(format!("{key}-name"), name.clone());
                    push(
                        format!("{key}-intent"),
                        diff_review::edit_preview_intent(input),
                    );
                    push(format!("{key}-path"), file.path.clone());
                    if let Some(error) = error {
                        push(format!("{key}-error"), error.clone());
                    }
                }
                let output = tool_output::distinct_output(output, error.as_deref());
                if *done
                    && error.is_none()
                    && let Some(source) = tool_output::skill_load_markdown(name, input, output)
                {
                    for (key, text) in markdown::selection_segments(
                        source,
                        tool_output::markdown_row(index),
                        false,
                        false,
                    ) {
                        push(key.to_string(), text.to_string());
                    }
                } else if let Some((args, result)) =
                    tool_output::bash_sections(name, input, output, error.as_deref())
                {
                    push(format!("tool-detail-{index}"), args.into_text());
                    push(format!("tool-bash-output-{index}"), result);
                } else if let Some(result) = tool_output::background_output(name, output) {
                    if let Some(preview) = result.preview {
                        push(format!("tool-bg-preview-{index}"), preview);
                    }
                    if let Some(error) = error {
                        push(
                            format!("tool-detail-error-{index}"),
                            format!("Error\n{}", strip_ansi(error)),
                        );
                    }
                } else if let Some(lines) =
                    tool_output::json_lines(name, output, call_id, expanded_regions)
                {
                    push(format!("tool-detail-{index}"), tool_detail(name, input, ""));
                    for (line_index, line) in lines.into_iter().enumerate() {
                        push(format!("tool-json-{index}-{line_index}"), line.text);
                    }
                    if let Some(error) = error {
                        push(
                            format!("tool-detail-error-{index}"),
                            format!("Error\n{}", strip_ansi(error)),
                        );
                    }
                } else if let Some(markdown) = tool_output::markdown_output(name, output) {
                    push(format!("tool-detail-{index}"), tool_detail(name, input, ""));
                    for (key, text) in markdown::selection_segments(
                        &markdown,
                        tool_output::markdown_row(index),
                        false,
                        false,
                    ) {
                        push(key.to_string(), text.to_string());
                    }
                    if let Some(error) = error {
                        push(
                            format!("tool-detail-error-{index}"),
                            format!("Error\n{}", strip_ansi(error)),
                        );
                    }
                } else {
                    push(
                        format!("tool-detail-{index}"),
                        tool_output::ToolDetail::new(name, input, output, error.as_deref())
                            .into_text(),
                    );
                }
            } else if let Some(error) = error {
                push(
                    format!("tool-error-{index}"),
                    condense(&strip_ansi(error), 300),
                );
            }
        }
        Item::Error(row) => {
            let summary = match row.source {
                ErrorSource::Runtime(_) => recovery::native_error_message(&row.message),
                ErrorSource::Local | ErrorSource::RecoveryPaused { .. } => row.message.clone(),
            };
            push(format!("{index}-error"), summary);
            if open.details {
                push(format!("{index}-error-raw"), row.message.clone());
            }
        }
        Item::Stopped(notice) => {
            if notice.shows_error() {
                push(
                    format!("{index}-error"),
                    recovery::native_error_message(&notice.detail),
                );
            } else {
                push(format!("{index}-stop-reason"), notice.plain_detail());
            }
        }
        Item::BackgroundTask {
            task_id,
            label,
            summary,
            detail,
            ..
        } => {
            push(format!("background-label-{index}"), label.clone());
            push(
                format!("background-summary-{index}"),
                background_task::copy_summary(summary),
            );
            if open.details {
                push(
                    format!("background-detail-{index}"),
                    background_task::detail_text(task_id, summary, detail.as_deref()),
                );
            }
        }
        Item::CacheMiss(notice) => push(format!("{index}-kv-cache-miss"), notice.text()),
        Item::ClientDecision(record) => {
            for (key, text) in
                super::decision::client_selection_segments(index, record, display.screenshot_mode)
            {
                push(key, text);
            }
        }
        Item::ProviderGuardrailRetry { text, .. } => {
            push(format!("{index}-provider-guardrail-retry"), text.clone())
        }
        Item::SwarmWorkerNotice(text) => push(format!("{index}-swarm-worker-notice"), text.clone()),
        Item::InterruptionNotice {
            notices,
            skipped_tools,
        } => push(
            format!("{index}-interruption-notice"),
            super::rows::interruption_notice_label(*notices, *skipped_tools),
        ),
        Item::Compaction(row) => {
            push(format!("{index}-compaction-label"), row.label().to_string());
            if row.state.is_expanded(false)
                && let Some(detail) = row.detail()
            {
                push(format!("{index}-compaction-detail"), detail.to_string());
            }
        }
        Item::Memory(memory) => {
            let card = memory_card::for_row(memory);
            return memory_card::selection_segments(
                &card,
                index,
                memory.row.state.is_expanded(display.screenshot_mode),
                display.screenshot_mode,
            );
        }
        Item::ModelSwitch(row) => {
            push(
                format!("{index}-model-switch-label"),
                row.label().to_owned(),
            );
        }
        Item::Wake(row) => {
            push(format!("{index}-wake-label"), row.label().to_owned());
            if row.divider.state.is_expanded(false)
                && let Some(detail) = row.divider.detail()
            {
                push(format!("{index}-wake-detail"), detail.to_owned());
            }
        }
        // Pinned todos and non-text chrome are outside the transcript document.
        Item::Todos(_) | Item::Image(_) | Item::ResponseStats(_) | Item::Applet(_) => {}
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn drag_observer_cancels_only_preexisting_momentum(cx: &mut gpui::TestAppContext) {
        let (panel, vcx) = cx.add_window_view(|_, cx| {
            let mut panel = Panel::new(
                "selection-momentum".into(),
                None,
                None,
                crate::harness::spawn_inert(),
                cx,
            );
            *panel.items = vec![Item::Assistant("Select this text".into())];
            panel
        });
        vcx.run_until_parked();
        let bounds = vcx.debug_bounds("selectable-text-0-0").unwrap();
        panel.update(vcx, |panel, _| {
            panel.transcript_wheel_glide.remaining = 123.
        });
        vcx.simulate_event(gpui::MouseDownEvent {
            button: gpui::MouseButton::Left,
            position: bounds.center(),
            modifiers: gpui::Modifiers::default(),
            click_count: 1,
            first_mouse: false,
        });
        vcx.run_until_parked();
        let selection = panel.read_with(vcx, |panel, _| {
            assert!(panel.transcript_dragging);
            assert!(!panel.stick_to_bottom);
            assert_eq!(panel.transcript_wheel_glide.remaining, 0.);
            panel.transcript_selection.clone()
        });
        // Notifications caused by extending a selection must not discard new
        // wheel input received after the drag began.
        panel.update(vcx, |panel, _| {
            panel.transcript_wheel_glide.remaining = 456.
        });
        selection.update(vcx, |_, cx| cx.notify());
        vcx.run_until_parked();
        panel.read_with(vcx, |panel, _| {
            assert_eq!(panel.transcript_wheel_glide.remaining, 456.);
        });
        selection.update(vcx, |selection, cx| {
            selection.finish();
            cx.notify();
        });
        vcx.run_until_parked();
        panel.read_with(vcx, |panel, _| assert!(!panel.transcript_dragging));
    }

    fn rows(items: &[Item]) -> Vec<TranscriptRenderRow> {
        items
            .iter()
            .enumerate()
            .map(|(index, _)| TranscriptRenderRow {
                index,
                source: TranscriptRowSource::Settled(index),
                role: None,
                show_label: false,
            })
            .collect()
    }

    fn tool() -> Item {
        Item::Tool {
            call_id: "call".into(),
            name: "bash".into(),
            input: r#"{"command":"printf hello"}"#.into(),
            output: "hidden output".into(),
            done: true,
            error: None,
            ask: None,
        }
    }

    #[test]
    fn complete_document_caches_rows_and_excludes_collapsed_output() {
        let mut cache = TranscriptTextDocument::default();
        let items: Transcript = vec![
            Item::User("Prompt".into()),
            tool(),
            Item::Assistant("Answer".into()),
        ]
        .into();
        let rows = rows(&items);
        let mut tools = HashSet::new();
        let doc = cache.sync(&items, &rows, &tools).unwrap();
        assert_eq!(doc.first().unwrap().0.as_ref(), "0-0");
        assert_eq!(doc.last().unwrap().0.as_ref(), "2-0");
        assert!(doc.iter().any(|(key, _)| key.as_ref() == "tool-summary-1"));
        assert!(!doc.iter().any(|(_, text)| text.contains("hidden output")));
        assert!(cache.sync(&items, &rows, &tools).is_none());
        tools.insert("call".into());
        let expanded = cache.sync(&items, &rows, &tools).unwrap();
        assert!(
            expanded
                .iter()
                .any(|(key, text)| key.as_ref() == "tool-bash-output-1"
                    && text.contains("hidden output"))
        );
        assert!(cache.sync(&items, &rows, &tools).is_none());
        let trimmed = cache.sync(&items, &rows[..1], &tools).unwrap();
        assert_eq!(trimmed.len(), 1);
        assert_eq!(cache.rows.len(), 1);
    }

    #[test]
    fn settled_rows_are_rehashed_only_when_the_transcript_changes() {
        let mut cache = TranscriptTextDocument::default();
        let mut items: Transcript =
            vec![Item::User("Prompt".into()), Item::Assistant("first".into())].into();
        let tools = HashSet::new();
        let rows_now = rows(&items);
        assert!(cache.sync(&items, &rows_now, &tools).is_some());
        // Same transcript: nothing to replace.
        assert!(cache.sync(&items, &rows_now, &tools).is_none());
        // An in-place edit bumps the revision, so the changed row is seen.
        if let Some(Item::Assistant(text)) = items.get_mut(1) {
            *text = "second".into();
        }
        let doc = cache.sync(&items, &rows(&items), &tools).unwrap();
        assert!(doc.iter().any(|(_, text)| text.contains("second")));
        assert!(!doc.iter().any(|(_, text)| text.contains("first")));
        // Live text is an owned row and is always compared.
        let mut live = rows(&items);
        live.push(TranscriptRenderRow {
            index: 2,
            source: TranscriptRowSource::Owned(Box::new(Item::Assistant("partial".into()))),
            role: None,
            show_label: false,
        });
        let doc = cache.sync(&items, &live, &tools).unwrap();
        assert!(doc.iter().any(|(_, text)| text.contains("partial")));
        live[2].source =
            TranscriptRowSource::Owned(Box::new(Item::Assistant("partial more".into())));
        let doc = cache.sync(&items, &live, &tools).unwrap();
        assert!(doc.iter().any(|(_, text)| text.contains("partial more")));
    }

    #[test]
    fn streaming_tool_input_reuses_collapsed_document_but_updates_expanded_detail() {
        let items = Transcript::default();
        let mut tools = HashSet::new();
        let mut input = r#"{"intent":"Inspect the workspace","command":""#.to_string();
        let mut collapsed = TranscriptTextDocument::default();
        let mut expanded = TranscriptTextDocument::default();
        let mut collapsed_replacements = 0;
        let mut expanded_replacements = 0;
        let mut fingerprint_misses = 0;
        let mut last_fingerprint = None;
        let mut cached_segments = None;
        tools.insert("call".into());
        for delta in 0..=128 {
            if delta > 0 {
                input.push_str(&"x".repeat(256));
            }
            let mut item = tool();
            if let Item::Tool {
                input: value, done, ..
            } = &mut item
            {
                *value = input.clone();
                *done = false;
            }
            let live = vec![TranscriptRenderRow {
                index: 0,
                source: TranscriptRowSource::Owned(Box::new(item.clone())),
                role: None,
                show_label: false,
            }];
            let fingerprint = fingerprint(&item, Open::default(), false, None) & !Open::MASK;
            if last_fingerprint != Some(fingerprint) {
                fingerprint_misses += 1;
            }
            last_fingerprint = Some(fingerprint);
            if let Some(doc) = collapsed.sync(&items, &live, &HashSet::new()) {
                collapsed_replacements += 1;
                assert!(doc.iter().any(|(_, text)| text == "Inspect the workspace"));
                cached_segments = Some(collapsed.rows[&0].1.as_ptr());
            }
            assert_eq!(collapsed.rows[&0].0, fingerprint);
            assert_eq!(Some(collapsed.rows[&0].1.as_ptr()), cached_segments);
            if let Some(doc) = expanded.sync(&items, &live, &tools) {
                expanded_replacements += 1;
                assert!(
                    doc.iter()
                        .any(|(key, text)| { key == "tool-detail-0" && text.contains(&input) })
                );
            }
            assert!(collapsed.sync(&items, &live, &HashSet::new()).is_none());
            assert!(expanded.sync(&items, &live, &tools).is_none());
        }
        assert_eq!(fingerprint_misses, 129);
        assert_eq!(collapsed_replacements, 1);
        assert_eq!(expanded_replacements, 129);
        eprintln!(
            "streaming selectable document: {fingerprint_misses} fingerprint misses, {collapsed_replacements} collapsed replacements, {expanded_replacements} expanded replacements (128 collapsed replacements avoided)"
        );
    }

    #[test]
    fn semantic_reuse_preserves_visible_replacements_order_and_disclosure() {
        let mut cache = TranscriptTextDocument::default();
        let mut items: Transcript = vec![tool(), Item::Assistant("Answer".into())].into();
        let mut tools = HashSet::new();
        let original = cache.sync(&items, &rows(&items), &tools).unwrap();
        // A settled replacement with different hidden output retains the document.
        if let Item::Tool { output, .. } = &mut items[0] {
            *output = "replacement hidden output".into();
        }
        assert!(cache.sync(&items, &rows(&items), &tools).is_none());
        assert_eq!(cache.rows[&0].1, original[..2]);
        // Visible errors must still invalidate a collapsed row.
        if let Item::Tool { error, .. } = &mut items[0] {
            *error = Some("Visible error".into());
        }
        let doc = cache.sync(&items, &rows(&items), &tools).unwrap();
        assert!(doc.iter().any(|(_, text)| text == "Visible error"));
        assert!(doc.iter().all(|(key, _)| !key.starts_with("tool-status-")));
        let mut reordered = rows(&items);
        reordered.reverse();
        let doc = cache.sync(&items, &reordered, &tools).unwrap();
        assert_eq!(doc[0].0, "1-0");
        // A disclosure change is retained even for a row with no detail leaves.
        if let Item::Tool { name, .. } = &mut items[0] {
            *name = "todo".into();
        }
        cache.sync(&items, &reordered, &tools).unwrap();
        tools.insert("call".into());
        cache.sync(&items, &reordered, &tools).unwrap();
        assert!(cache.sync(&items, &reordered, &tools).is_none());
        tools.clear();
        cache.sync(&items, &reordered, &tools).unwrap();
        // Replacing a row's kind must not retain its old selectable keys/text.
        items[0] = Item::Assistant("Replacement".into());
        let doc = cache.sync(&items, &reordered, &tools).unwrap();
        assert_eq!(doc.last().unwrap(), &("0-0".into(), "Replacement".into()));
        assert!(!doc.iter().any(|(key, _)| key.starts_with("tool-")));
    }

    #[test]
    fn prompt_document_includes_the_full_transcript_prompt() {
        let text = format!("{}\nTAIL", "first line\n".repeat(8));
        let full = segments(&Item::User(text.into()), 0, Open::default());
        assert!(full.iter().any(|(_, text)| text.contains("TAIL")));
    }

    #[test]
    fn interruption_notice_text_is_part_of_the_selection_document() {
        let item = Item::InterruptionNotice {
            notices: 2,
            skipped_tools: 3,
        };
        let doc = segments(&item, 7, Open::default());
        let label = super::rows::interruption_notice_label(2, 3);
        assert!(
            doc.iter().any(
                |(key, text)| key.as_ref() == "7-interruption-notice" && text.as_ref() == label
            ),
            "notice text missing from {doc:?}"
        );
    }

    #[test]
    fn screenshot_decisions_keep_visible_statuses_and_omit_hidden_reasons() {
        let mut items: Transcript = vec![
            Item::Tool {
                call_id: "blocked".into(),
                name: "ask".into(),
                input: "{}".into(),
                output: "Tool call blocked by pre_tool hook: private hook reason".into(),
                done: true,
                error: None,
                ask: None,
            },
            Item::Tool {
                call_id: "withdrawn".into(),
                name: "ask".into(),
                input: r#"{"action":"open"}"#.into(),
                output: "{}".into(),
                done: true,
                error: None,
                ask: Some(Box::new(jcode_session_types::AskRecord::withdrawn(
                    vec![],
                    "private withdrawal reason".into(),
                ))),
            },
        ]
        .into();
        let rows = rows(&items);
        let mut document = TranscriptTextDocument::default();
        let screenshot = crate::config::DisplayConfig {
            screenshot_mode: true,
            ..Default::default()
        };
        let doc = document
            .sync_with_display(
                &items,
                &rows,
                &HashSet::new(),
                &screenshot,
                &HashMap::new(),
                &HashMap::new(),
            )
            .unwrap();
        assert_eq!(
            doc.iter()
                .map(|(_, text)| text.as_ref())
                .collect::<Vec<_>>(),
            ["Question blocked before display", "Decision", "Withdrawn"],
        );
        // A hidden-only record change must not replace the selectable document.
        if let Item::Tool {
            ask: Some(record), ..
        } = &mut items[1]
        {
            record.withdrawal_reason = Some("another private reason".into());
        }
        assert!(
            document
                .sync_with_display(
                    &items,
                    &rows,
                    &HashSet::new(),
                    &screenshot,
                    &HashMap::new(),
                    &HashMap::new(),
                )
                .is_none()
        );
    }

    #[test]
    fn edit_tool_document_contains_raw_and_rich_text_only_when_open() {
        let edit = Item::Tool {
            call_id: "edit".into(),
            name: "edit".into(),
            input: r#"{"file_path":"src/main.rs","old_string":"before","new_string":"after"}"#
                .into(),
            output: "Applied".into(),
            done: true,
            error: None,
            ask: None,
        };
        let closed = segments(&edit, 5, Open::default());
        assert!(!closed.iter().any(|(_, text)| text.contains("Applied")));
        let open = Open {
            card: true,
            ..Open::default()
        };
        let doc = segments(&edit, 5, open);
        assert!(
            doc.iter()
                .any(|(key, text)| key == "tool-detail-5" && text.contains("Applied"))
        );
        assert!(
            doc.iter()
                .any(|(key, text)| key == "tool-edit-edit-0-path" && text == "src/main.rs")
        );
        let moved = segments(&edit, 99, open);
        assert!(moved.iter().any(|(key, _)| key == "tool-edit-edit-0-path"));
        assert_ne!(
            fingerprint(&edit, Open::default(), false, None),
            fingerprint(&edit, open, false, None)
        );
    }

    #[test]
    fn multi_file_edit_document_keeps_each_header_in_order_with_stable_call_keys() {
        let mut tool = diff_review::fixture_items().pop().unwrap();
        let open = Open {
            card: true,
            ..Open::default()
        };
        let doc = segments(&tool, 12, open);
        let keys: Vec<_> = doc
            .iter()
            .filter(|(key, _)| key.starts_with("tool-edit-"))
            .map(|(key, _)| key.as_ref())
            .collect();
        assert_eq!(
            keys,
            vec![
                "tool-edit-diff-fixture-0-name",
                "tool-edit-diff-fixture-0-intent",
                "tool-edit-diff-fixture-0-path",
                "tool-edit-diff-fixture-1-name",
                "tool-edit-diff-fixture-1-intent",
                "tool-edit-diff-fixture-1-path"
            ]
        );
        let old = fingerprint(&tool, open, false, None);
        if let Item::Tool { call_id, .. } = &mut tool {
            *call_id = "replacement-call".into();
        }
        assert_ne!(old, fingerprint(&tool, open, false, None));
        assert!(
            segments(&tool, 12, open)
                .iter()
                .filter(|(key, _)| key.starts_with("tool-edit-"))
                .all(|(key, _)| key.contains("replacement-call"))
        );
    }
}
