use super::*;
use crate::swarm_glyph::{Icon, Mark};
use crate::swarm_view::Glyph;
use jcode_sdk::api::{
    BackgroundTaskOutput, BackgroundTaskStatus as Status, BackgroundTaskSummary as Job,
    BackgroundTasksSnapshot, format_progress_summary,
};

#[derive(Default)]
pub(super) struct BackgroundJobs {
    pub tasks: Vec<Job>,
    pub finished_open: bool,
    pub finished_focus: Option<FocusHandle>,
    row_focus: HashMap<String, FocusHandle>,
    selected: Option<String>,
    reveal_selected: bool,
    output: Option<BackgroundTaskOutput>,
    scroll: gpui::ScrollHandle,
    started: HashMap<String, Instant>,
    tickers: crate::pulse_text::Tickers,
}

impl BackgroundJobs {
    pub fn control_state(&self) -> serde_json::Result<serde_json::Value> {
        #[derive(serde::Serialize)]
        struct State<'a> {
            tasks: &'a [Job],
            selected: Option<&'a str>,
            output: Option<&'a BackgroundTaskOutput>,
        }
        serde_json::to_value(State {
            tasks: &self.tasks,
            selected: self.selected.as_deref(),
            output: self.output.as_ref(),
        })
    }

    pub fn active(&self) -> usize {
        self.tasks
            .partition_point(|job| job.status == Status::Running)
    }

    pub fn sections(&self) -> (&[Job], &[Job]) {
        self.tasks.split_at(self.active())
    }

    pub fn started_at(&self, id: &str) -> Option<Instant> {
        self.started.get(id).copied()
    }
}

impl Panel {
    pub(super) fn seed_tool_row_clocks(&mut self, cx: &mut Context<Self>) {
        let now = chrono::Utc::now();
        let snapshot = serde_json::from_value(serde_json::json!({"tasks": [
            {"task_id":"row-job-live", "label":"Index live", "status":"running", "started_at":(now - chrono::Duration::seconds(42)).to_rfc3339(), "stalled":false, "can_cancel":true},
            {"task_id":"row-job-done", "label":"Index done", "status":"completed", "started_at":(now - chrono::Duration::seconds(95)).to_rfc3339(), "duration_secs":83.42, "stalled":false, "can_cancel":false},
        ]})).expect("valid transcript row fixture jobs");
        self.apply_background_tasks(&snapshot, cx);
        self.tool_started.insert(
            "row-running".into(),
            Instant::now() - Duration::from_secs(3),
        );
        self.tool_wall_times.insert(
            "row-running".into(),
            (Some(now.timestamp_millis() - 3_000), None),
        );
    }

    pub(super) fn seed_active_work_fixture(&mut self, running_jobs: i64, cx: &mut Context<Self>) {
        use crate::swarm_view::Worker;
        use jcode_sdk::{SessionInfo, WorkerMeta, WorkerPhase};

        let now = chrono::Utc::now();
        let workers = (0..5)
            .map(|index| {
                let (animal, label, phase) = match index {
                    0 => ("vole", "Polish workspace navigation", WorkerPhase::Thinking),
                    1 => ("fox", "Check transcript cards", WorkerPhase::Tool),
                    _ => ("otter", "Finish verification", WorkerPhase::Idle),
                };
                let active = index < 2;
                let session: SessionInfo = serde_json::from_value(serde_json::json!({
                    "session_id": format!("session_{animal}_{index}_a"),
                    "status": if active { "active" } else { "idle" },
                    "parent_session_id": self.session_id,
                    "swarm_status": if active { "running" } else { "ready" },
                    "agent_label": label,
                }))
                .expect("valid active-work fixture session");
                let meta = WorkerMeta {
                    provider: Some(if index == 1 { "anthropic" } else { "openai" }.into()),
                    model: Some(
                        if index == 1 {
                            "claude-opus-5-5"
                        } else {
                            "gpt-6.2-sol"
                        }
                        .into(),
                    ),
                    effort: Some("high".into()),
                    phase: Some(phase),
                    tool: (index == 1).then(|| "bash".into()),
                    last_activity_ms: Some(now.timestamp_millis() - 18_000 - index * 1_000),
                    ..Default::default()
                };
                Worker::from_session(&session, Some(&meta), now.timestamp_millis() as u64)
            })
            .collect();
        self.set_swarm_workers(workers, cx);

        let tasks = (0..running_jobs + 12)
            .map(|index| {
                let running = index < running_jobs;
                let label = match index {
                    0 => "Build the Desktop UI".into(),
                    1 => "Run focused tests".into(),
                    _ if running => format!("Running check {index:02}"),
                    _ => format!("Completed check {index:02}"),
                };
                Job {
                    task_id: format!("active-work-{index}"),
                    label,
                    status: if running {
                        Status::Running
                    } else {
                        Status::Completed
                    },
                    started_at: (now - chrono::Duration::seconds(18 + index * 3)).to_rfc3339(),
                    duration_secs: (!running).then_some(76.0),
                    stalled: false,
                    can_cancel: running,
                    progress: None,
                    error: None,
                    exit_code: (!running).then_some(0),
                    cancelled: false,
                    last_output_line: None,
                }
            })
            .collect();
        self.apply_background_tasks(
            &BackgroundTasksSnapshot {
                tasks,
                output: None,
            },
            cx,
        );
    }

    pub(super) fn apply_background_tasks(
        &mut self,
        snapshot: &BackgroundTasksSnapshot,
        cx: &mut Context<Self>,
    ) {
        let state = &mut self.background_jobs;
        let watching_live = state
            .selected
            .as_ref()
            .is_some_and(|id| state.started.contains_key(id));
        state.tasks.clone_from(&snapshot.tasks);
        // Keep running jobs reachable when there is a long history of completed tasks.
        state.tasks.sort_by_key(|job| job.status != Status::Running);
        state
            .row_focus
            .retain(|id, _| state.tasks.iter().any(|job| job.task_id == *id));
        state.started.retain(|id, _| {
            state
                .tasks
                .iter()
                .any(|job| job.task_id == *id && job.status == Status::Running)
        });
        for job in state
            .tasks
            .iter()
            .filter(|job| job.status == Status::Running)
        {
            state.started.entry(job.task_id.clone()).or_insert_with(|| {
                let elapsed = chrono::DateTime::parse_from_rfc3339(&job.started_at)
                    .ok()
                    .and_then(|start| {
                        chrono::Utc::now()
                            .signed_duration_since(start)
                            .to_std()
                            .ok()
                    })
                    .unwrap_or_default();
                let now = Instant::now();
                now.checked_sub(elapsed).unwrap_or(now)
            });
        }
        state.tickers.retain(|key| state.started.contains_key(key));
        self.swarm_marks.retain(|key| {
            key.strip_prefix("background:")
                .is_none_or(|id| state.started.contains_key(id))
        });
        if let Some(output) = &snapshot.output
            && state.selected.as_ref() == Some(&output.task_id)
            && state.output.as_ref() != Some(output)
        {
            state.reveal_selected |= state.output.is_none();
            state.output = Some(output.clone());
            state.scroll.scroll_to_bottom();
        }
        if let Some(id) = &state.selected {
            match state.tasks.iter().find(|job| &job.task_id == id) {
                None => self.select_background_job(None, cx),
                Some(job) if watching_live && job.status != Status::Running => {
                    state.finished_open = true;
                    state.reveal_selected = true;
                }
                _ => {}
            }
        }
        if self.background_jobs.tasks.is_empty() && self.swarm_workers.is_empty() {
            self.swarm_list_open = false;
        }
        cx.notify();
    }

    pub(super) fn select_background_job(
        &mut self,
        task_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.background_jobs.selected != task_id {
            self.background_jobs.selected = task_id.clone();
            self.background_jobs.reveal_selected = task_id.is_some();
            self.background_jobs.output = None;
            if crate::harness::screenshot_mode()
                && let Some(id) = task_id.as_ref().filter(|id| id.starts_with("active-work-"))
            {
                self.background_jobs.output = Some(BackgroundTaskOutput {
                    task_id: id.clone(),
                    tail: "Checking workspace crates\nCompiled jcode-desktop-ui".into(),
                    truncated: false,
                });
            }
            self.bridge.send(Command::WatchBackgroundTaskOutput {
                session_id: self.session_id.clone(),
                task_id,
            });
            cx.notify();
        }
    }

    pub(super) fn toggle_finished_background_jobs(&mut self, cx: &mut Context<Self>) {
        let jobs = &mut self.background_jobs;
        jobs.finished_open = !jobs.finished_open;
        if !jobs.finished_open
            && jobs
                .selected
                .as_ref()
                .is_some_and(|id| jobs.sections().1.iter().any(|job| &job.task_id == id))
        {
            self.select_background_job(None, cx);
        }
        cx.notify();
    }

    pub(super) fn render_background_job_entry(
        &mut self,
        index: usize,
        scroll_index: usize,
        job: &Job,
        cx: &mut Context<Self>,
    ) -> (gpui::AnyElement, FocusHandle) {
        let focus = self
            .background_jobs
            .row_focus
            .entry(job.task_id.clone())
            .or_insert_with(|| cx.focus_handle())
            .clone();
        let row = self.render_background_job_row(index, job, &focus, cx);
        let entry = if let Some(detail) = self.render_background_job_detail(job, cx) {
            if std::mem::take(&mut self.background_jobs.reveal_selected) {
                self.swarm_list_scroll.scroll_to_item(scroll_index);
            }
            div()
                .flex_none()
                .min_w_0()
                .child(row)
                .child(detail)
                .into_any_element()
        } else {
            row
        };
        (entry, focus)
    }

    fn render_background_job_row(
        &mut self,
        index: usize,
        job: &Job,
        focus: &FocusHandle,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let theme = Theme::global();
        let id = job.task_id.clone();
        let title = one_line(&job.label);
        let selected = self.background_jobs.selected.as_ref() == Some(&id);
        let (status, mark) = job_status(job, theme);
        let icon = self
            .swarm_marks
            .element(&format!("background:{id}"), mark, cx);
        let duration = job
            .duration_secs
            .and_then(|secs| Duration::try_from_secs_f64(secs).ok())
            .map(format_tool_elapsed);
        let ticker = self.background_jobs.started.get(&id).map(|&since| {
            self.background_jobs.tickers.get(
                &id,
                crate::pulse_text::Kind::Elapsed {
                    since,
                    format: format_tool_elapsed,
                },
                cx,
            )
        });
        let progress = (job.status == Status::Running)
            .then(|| {
                job.progress
                    .as_ref()
                    .map(format_progress_summary)
                    .or_else(|| job.last_output_line.clone())
            })
            .flatten()
            .map(|value| one_line(&value))
            .filter(|value| !value.is_empty());
        let exit = (status == "failed")
            .then_some(job.exit_code)
            .flatten()
            .map(|code| format!("exit {code}"));
        let tooltip_title = title.clone();
        let tooltip_rows = [
            Some(status.into()),
            exit.clone(),
            duration.clone(),
            progress.clone(),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
        crate::keyboard::tracked_button(
            div().id(SharedString::from(format!("background-job-{id}"))),
            focus,
        )
        .debug_selector(move || format!("background-job-row-{index}"))
        .flex_none()
        .w_full()
        .min_w_0()
        .min_h(px(22.0))
        .px_2()
        .flex()
        .items_center()
        .gap(px(5.0))
        .overflow_hidden()
        .whitespace_nowrap()
        .rounded_full()
        .cursor_pointer()
        .text_size(px(11.0))
        .text_color(theme.composer_secondary())
        .border_1()
        .border_color(if selected {
            theme.PANEL_BORDER_FOCUS
        } else {
            gpui::transparent_black().into()
        })
        .when(selected, |el| el.bg(theme.USER_BG))
        .hover(|el| el.bg(theme.USER_BG))
        .tooltip(move |_, cx| {
            cx.new(|_| super::meter::RowsTooltip {
                title: tooltip_title.clone(),
                rows: tooltip_rows.clone(),
            })
            .into()
        })
        .children(crate::fixture_control_targets::marker(
            || format!("background-job:{}", job.task_id),
            || Some(self.session_id.clone()),
        ))
        .child(
            div()
                .debug_selector(move || format!("background-job-mark-{index}"))
                .flex_none()
                .child(icon),
        )
        .child(
            div()
                .debug_selector(move || format!("background-job-title-{index}"))
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(theme.TEXT)
                .child(title),
        )
        .children(progress.map(|progress| {
            div()
                .debug_selector(move || format!("background-job-progress-{index}"))
                .min_w_0()
                .max_w(gpui::relative(0.3))
                .truncate()
                .child(progress)
        }))
        .when(job.status != Status::Completed, |row| {
            row.child(
                div()
                    .debug_selector(move || format!("background-job-status-{index}"))
                    .flex_none()
                    .child(status),
            )
        })
        .children(exit.map(|exit| {
            div()
                .debug_selector(move || format!("background-job-exit-{index}"))
                .flex_none()
                .child(exit)
        }))
        .child(
            div()
                .debug_selector(move || format!("background-job-duration-{index}"))
                .flex_none()
                .children(duration)
                .children(ticker),
        )
        .on_click(cx.listener(move |this, _, _, cx| {
            cx.stop_propagation();
            let task_id = (this.background_jobs.selected.as_ref() != Some(&id)).then(|| id.clone());
            this.select_background_job(task_id, cx);
        }))
        .into_any_element()
    }

    fn render_background_job_detail(
        &self,
        job: &Job,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let state = &self.background_jobs;
        if state.selected.as_ref() != Some(&job.task_id) {
            return None;
        }
        let theme = Theme::global();
        let text = state.output.as_ref().map_or_else(
            || "No output yet".into(),
            |output| {
                if output.tail.is_empty() {
                    return "No output yet".into();
                }
                if output.truncated {
                    format!("…\n{}", output.tail)
                } else {
                    output.tail.clone()
                }
            },
        );
        let status = {
            let mut parts = vec![job_status(job, theme).0.to_owned()];
            if let Some(progress) = &job.progress {
                parts.push(format_progress_summary(progress));
            }
            if let Some(error) = &job.error {
                parts.push(error.clone());
            }
            parts.join(" · ")
        };
        let cancel = job.can_cancel.then(|| {
            let task_id = job.task_id.clone();
            crate::keyboard::button(div().id("background-job-cancel"))
                .debug_selector(|| "background-job-cancel".into())
                .flex_none()
                .px_2()
                .rounded_full()
                .cursor_pointer()
                .text_color(theme.WARN)
                .hover(|el| el.bg(theme.USER_BG))
                .child("Cancel task")
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    // The cancel button disappears when the task stops. Keep focus in
                    // the list instead of blurring and closing the final log.
                    if let Some(focus) = this.background_jobs.row_focus.get(&task_id) {
                        window.focus(focus, cx);
                    } else {
                        window.focus(&this.swarm_list_focus, cx);
                    }
                    this.bridge.send(Command::CancelBackgroundTask {
                        session_id: this.session_id.clone(),
                        task_id: task_id.clone(),
                    });
                }))
        });
        Some(
            div()
                .id("background-job-detail")
                .debug_selector(|| "background-job-detail".into())
                .flex_none()
                .w_full()
                .min_w_0()
                .mt_1()
                .p_2()
                .rounded_xl()
                .bg(theme.USER_BG)
                .text_size(px(11.0))
                .text_color(theme.composer_secondary())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().flex_1().min_w_0().truncate().child(status))
                        .children(cancel),
                )
                .child(
                    div()
                        .id("background-job-log")
                        .debug_selector(|| "background-job-log".into())
                        .track_scroll(&state.scroll)
                        .max_h(px(144.0))
                        .mt_1()
                        .overflow_y_scroll()
                        .font_family(theme.FONT_MONO)
                        .child(text),
                )
                .into_any_element(),
        )
    }
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn job_status(job: &Job, theme: &Palette) -> (&'static str, Mark) {
    let glyph = |glyph| Mark::glyph(glyph, 11.0);
    let stopped = || Mark::still(Icon::Stop, theme.composer_secondary(), 11.0);
    match job.status {
        Status::Running if job.stalled => ("stalled", glyph(Glyph::Pause)),
        Status::Running => ("running", glyph(Glyph::Spinner)),
        Status::Completed => ("completed", glyph(Glyph::Check)),
        Status::Failed if job.cancelled || job.error.as_deref() == Some("Cancelled by user") => {
            ("cancelled", stopped())
        }
        Status::Failed => ("failed", glyph(Glyph::Cross)),
        Status::Superseded => ("superseded", stopped()),
        Status::Interrupted => ("interrupted", stopped()),
    }
}
