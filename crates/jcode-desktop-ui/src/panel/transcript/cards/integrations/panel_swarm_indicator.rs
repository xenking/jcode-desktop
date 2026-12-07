//! The composer bar's worker and background-job picker.

use super::*;
use crate::components::styles::{
    Elevation, Radius, TextSize, accent_tint_bg, hover_bg, selected_bg,
};
use crate::components::{Divider, ListHeader};
use crate::input::popup::{self, Popup};
use crate::swarm_glyph::{Icon, Mark, Motion};
use crate::swarm_view::Worker;

#[path = "active_work_tooltip.rs"]
mod active_work_tooltip;

#[path = "swarm_picker_tree.rs"]
mod picker_tree;

const AWAIT_RECHECK_MS: u64 = 3_000;
const AWAIT_REFRESH_DEBOUNCE: Duration = Duration::from_millis(75);

pub(super) enum AwaitRefresh {
    Waiting { _task: gpui::Task<()>, poll: bool },
    Reading { _task: gpui::Task<()>, again: bool },
}

fn await_now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or_default()
}

/// A worker row (composer list, sidebar, or transcript card) was clicked.
pub(crate) struct OpenSwarmWorker(pub String);

impl gpui::EventEmitter<OpenSwarmWorker> for Panel {}

impl Panel {
    pub(crate) fn sync_worker_strip(
        &mut self,
        workers: &[Worker],
        record: Option<&jcode_sdk::WorkerMeta>,
        cx: &mut Context<Self>,
    ) {
        if self.worker_record.as_ref() != record {
            self.set_worker_record(record.cloned(), cx);
        }
        if !self.swarm_strip_matches(workers) {
            self.set_swarm_workers(workers.to_vec(), cx);
        }
    }

    pub(crate) fn swarm_strip_matches(&self, workers: &[Worker]) -> bool {
        self.swarm_workers.len() == workers.len()
            && self
                .swarm_workers
                .iter()
                .zip(workers)
                .all(|(a, b)| a.same_strip_row(b))
    }

    pub(crate) fn worker_record_matches(&self, record: Option<&jcode_sdk::WorkerMeta>) -> bool {
        self.worker_record.as_ref() == record
    }

    /// This panel's own session record, when the workspace read one for it.
    /// Only swarm workers have one; an ordinary chat learns its identity from
    /// the runtime and ignores this.
    pub(crate) fn set_worker_record(
        &mut self,
        record: Option<jcode_sdk::WorkerMeta>,
        cx: &mut Context<Self>,
    ) {
        if self.worker_record != record {
            self.worker_record = record;
            cx.notify();
        }
    }

    pub(crate) fn set_swarm_workers(&mut self, workers: Vec<Worker>, cx: &mut Context<Self>) {
        if self.swarm_workers != workers {
            self.swarm_workers = workers;
            if self.swarm_workers.is_empty() && self.background_jobs.tasks.is_empty() {
                self.swarm_list_open = false;
            }
            cx.notify();
        }
    }

    /// The awaits this coordinator is parked on. They outlive the turn that
    /// registered them, so they are what keeps the agent from reading as idle.
    pub(crate) fn set_pending_awaits(
        &mut self,
        mut awaits: Vec<jcode_sdk::PendingAwait>,
        cx: &mut Context<Self>,
    ) {
        let now = await_now_ms();
        awaits.retain(|await_| await_.deadline_unix_ms > now);
        if self.pending_awaits != awaits {
            self.pending_awaits = awaits;
            cx.notify();
        }
    }

    pub(crate) fn refresh_local_pending_awaits(&mut self, cx: &mut Context<Self>) {
        if !self.session_id.starts_with("session_")
            || crate::harness::remote_host(&self.session_id).is_some()
        {
            return;
        }
        match &mut self.pending_await_refresh {
            Some(AwaitRefresh::Reading { again, .. }) => *again = true,
            Some(AwaitRefresh::Waiting { poll: false, .. }) => {}
            _ => self.schedule_pending_await_refresh(AWAIT_REFRESH_DEBOUNCE, false, cx),
        }
    }

    fn schedule_pending_await_refresh(
        &mut self,
        delay: Duration,
        poll: bool,
        cx: &mut Context<Self>,
    ) {
        let task = cx.spawn(async move |panel, cx| {
            cx.background_executor().timer(delay).await;
            let _ = panel.update(cx, |panel, cx| panel.read_pending_awaits(cx));
        });
        self.pending_await_refresh = Some(AwaitRefresh::Waiting { _task: task, poll });
    }

    fn read_pending_awaits(&mut self, cx: &mut Context<Self>) {
        let session_id = self.session_id.clone();
        let task = cx.spawn(async move |panel, cx| {
            let awaits = cx
                .background_executor()
                .spawn(async move { jcode_sdk::pending_awaits_for_session(&session_id) })
                .await;
            let _ = panel.update(cx, |panel, cx| {
                let again = matches!(
                    panel.pending_await_refresh.take(),
                    Some(AwaitRefresh::Reading { again: true, .. })
                );
                panel.set_pending_awaits(awaits, cx);
                if again {
                    panel.refresh_local_pending_awaits(cx);
                } else if let Some(deadline) = panel
                    .pending_awaits
                    .iter()
                    .map(|a| a.deadline_unix_ms)
                    .min()
                {
                    // Unknown members need no live subscription. Poll only while
                    // an actual registration exists, stopping at its deadline.
                    let delay = Duration::from_millis(
                        deadline
                            .saturating_sub(await_now_ms())
                            .min(AWAIT_RECHECK_MS),
                    );
                    panel.schedule_pending_await_refresh(delay, true, cx);
                }
            });
        });
        self.pending_await_refresh = Some(AwaitRefresh::Reading {
            _task: task,
            again: false,
        });
    }

    /// Ids this coordinator is still waiting for, in request order,
    /// deduplicated. A worker that already finished (ready, stopped, failed)
    /// owes nothing more, so it drops out at once instead of lingering until
    /// the daemon resolves the whole await. Ids the worker list does not know
    /// stay: nothing says they are done.
    pub(crate) fn awaiting_ids(&self) -> Vec<String> {
        if self.pending_awaits.is_empty() {
            return Vec::new();
        }
        let finished = |id: &str| {
            self.swarm_workers
                .iter()
                .any(|worker| worker.session_id == id && worker.is_finished())
        };
        let mut ids = Vec::new();
        let now = await_now_ms();
        for await_ in &self.pending_awaits {
            if await_.deadline_unix_ms <= now {
                continue;
            }
            for id in &await_.requested_ids {
                if !ids.contains(id) && !finished(id) {
                    ids.push(id.clone());
                }
            }
        }
        ids
    }

    /// `Waiting for kangaroo, fox · wakes when they report`, or nothing.
    /// Names come from the live worker list, then the session id.
    pub(crate) fn await_line(&self) -> Option<String> {
        let ids = self.awaiting_ids();
        if ids.is_empty() {
            return None;
        }
        let names = ids
            .iter()
            .map(|id| {
                self.swarm_workers
                    .iter()
                    .find(|worker| &worker.session_id == id)
                    .map(|worker| worker.name.clone())
                    .or_else(|| crate::swarm_view::friendly_name(id).map(str::to_owned))
                    .unwrap_or_else(|| id.clone())
            })
            .collect::<Vec<_>>()
            .join(", ");
        Some(format!("Waiting: {names}"))
    }

    #[cfg(test)]
    pub(crate) fn test_swarm_indicator_count(&self) -> usize {
        self.swarm_workers
            .iter()
            .filter(|worker| worker.is_live())
            .count()
    }

    /// The worker cluster and count of live workers and jobs. Finished
    /// workers stay available in the picker and the tooltip.
    pub(super) fn render_swarm_indicator(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let tally = crate::swarm_view::SwarmTally::of(&self.swarm_workers);
        let jobs = self.background_jobs.active();
        let job_total = self.background_jobs.tasks.len();
        if self.swarm_workers.is_empty() && job_total == 0 {
            return None;
        }
        let theme = Theme::global();
        let panel = cx.weak_entity();
        let open = self.swarm_list_open;
        let workers = tally.running + tally.waiting;
        // Quiet ink unless something needs a look: a failed worker or a
        // stalled job reads ERROR or WARN.
        let failed = self
            .swarm_workers
            .iter()
            .any(|worker| worker.state == crate::swarm_view::WorkerState::Failed);
        let worker_ink = if failed {
            theme.ERROR
        } else if tally.waiting > 0 {
            theme.WARN
        } else {
            theme.composer_secondary()
        };
        let worker_chip = (workers > 0 || jobs == 0).then(|| {
            let motion = if tally.running > 0 {
                Motion::Pulse(Duration::from_millis(1600))
            } else {
                Motion::Still
            };
            work_count_button("composer-workers-chip", open, worker_ink)
                .child(
                    div()
                        .debug_selector(|| "composer-workers-icon".into())
                        .flex_none()
                        .child(self.swarm_marks.element(
                            "workers-cluster",
                            Mark {
                                icon: Icon::Workers,
                                color: worker_ink,
                                size: WORK_ICON,
                                motion,
                            },
                            cx,
                        )),
                )
                .when(workers > 0, |chip| {
                    chip.child(
                        div()
                            .debug_selector(|| "composer-workers-count".into())
                            .child(workers.to_string()),
                    )
                })
        });
        let job_chip = (jobs > 0).then(|| {
            let stalled = self.background_jobs.tasks[..jobs]
                .iter()
                .any(|job| job.stalled);
            let ink = if stalled {
                theme.WARN
            } else {
                theme.composer_secondary()
            };
            work_count_button("composer-background-chip", open, ink)
                .child(
                    div()
                        .debug_selector(|| "composer-background-icon".into())
                        .flex_none()
                        .child(crate::tool_icon::render_colored("bg", ink)),
                )
                .child(
                    div()
                        .debug_selector(|| "composer-background-count".into())
                        .child(jobs.to_string()),
                )
        });
        Some(
            crate::keyboard::popover_trigger(
                div()
                    .id("composer-workers")
                    .debug_selector(|| "composer-workers".into())
                    .flex_none()
                    .h(px(super::chrome::TAB_HEIGHT))
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    .rounded(Radius::MD)
                    .cursor_pointer(),
                &self.swarm_trigger_focus,
            )
            .tooltip(move |_, cx| {
                cx.new(|cx| {
                    active_work_tooltip::WorkTooltip::new(
                        panel.clone(),
                        |panel| {
                            active_work_tooltip::ActiveWorkRows::of(
                                &panel.swarm_workers,
                                &panel.background_jobs,
                                panel.await_line(),
                            )
                        },
                        cx,
                    )
                })
                .into()
            })
            .on_click(cx.listener(|this, _, window, cx| {
                cx.stop_propagation();
                if this.swarm_list_open {
                    this.close_swarm_to_trigger(window, cx);
                } else {
                    if this.picker_search.take().is_some() {
                        this.model_picker_open = false;
                    }
                    this.composer_popover_trigger = Some(this.swarm_trigger_focus.clone());
                    this.routing_popover = None;
                    this.swarm_list_open = true;
                    this.swarm_finished_open = false;
                    this.background_jobs.finished_open = false;
                    this.swarm_list_scroll
                        .set_offset(gpui::point(px(0.), px(0.)));
                    window.focus(&this.swarm_list_focus, cx);
                }
                cx.notify();
            }))
            .children(crate::fixture_control_targets::marker(
                || "swarm-status".into(),
                || Some(self.session_id.clone()),
            ))
            .children(worker_chip)
            .children(job_chip)
            .into_any_element(),
        )
    }

    pub(super) fn close_swarm_to_trigger(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_composer_popover(&self.swarm_list_focus.clone(), false, window, cx);
        window.focus(&self.swarm_trigger_focus, cx);
    }

    /// The list opened by the count: worker chats and session background tasks.
    pub(super) fn render_swarm_list(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        if !self.swarm_list_open {
            return None;
        }
        let picker_tree::Rows {
            workers,
            primary_count,
            active_count,
            finished_count,
        } = picker_tree::rows(&self.swarm_workers, self.swarm_finished_open);
        if active_count + finished_count == 0 && self.background_jobs.tasks.is_empty() {
            return None;
        }
        let theme = Theme::global();
        let (running_jobs, finished_jobs) = self.background_jobs.sections();
        let running_jobs = running_jobs.to_vec();
        let finished_count_jobs = finished_jobs.len();
        let finished_jobs = self
            .background_jobs
            .finished_open
            .then(|| finished_jobs.to_vec());
        let owner = cx.weak_entity();
        let focus = self.swarm_list_focus.clone();
        let key_focus = focus.clone();
        self.swarm_picker_rows
            .resize_with(workers.len(), || cx.focus_handle());
        let mut worker_rows = workers
            .iter()
            .enumerate()
            .map(|(index, worker)| {
                let id = worker.session_id.clone();
                let label = worker
                    .row_title()
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ");
                let mark = worker.glyph().map(|glyph| {
                    self.swarm_marks.element(
                        &format!("worker:{}", worker.session_id),
                        Mark::glyph(glyph, 11.0),
                        cx,
                    )
                });
                // One line carries the identity: the animal stands in for the
                // name, the row's tooltip spells the name out, then the model,
                // what it has spent and what it is doing.
                let tooltip = worker.tooltip();
                let tooltip_name = worker.name.clone();
                let model = worker.model_label();
                let effort = worker
                    .effort_level()
                    .and_then(|effort| crate::effort_icon::icon(&effort, 11.0));
                let provider = worker.provider_mark(11.0, theme.composer_secondary());
                let isolation = crate::worker_isolation::mark(
                    worker,
                    format!("swarm-list-isolation-{index}"),
                    11.0,
                    theme.composer_secondary(),
                );
                let tokens = worker.tokens_text();
                let cost = worker.cost_text();
                let indent = (worker.depth() - 1) as f32 * 12.0;
                let row = crate::keyboard::tracked_button(
                    div().id(("swarm-list-worker", index)),
                    &self.swarm_picker_rows[index],
                )
                .debug_selector(move || format!("swarm-list-worker-{index}"))
                .flex_none()
                .min_h(px(24.0))
                .w_full()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .px(px(8.0))
                .when(worker.depth() > 1, |el| el.pl(px(8.0 + indent)))
                .flex()
                .items_center()
                .gap(px(6.0))
                .rounded(Radius::SM)
                .cursor_pointer()
                .hover(|el| el.bg(hover_bg()))
                .text_size(TextSize::XSmall.px())
                .text_color(theme.TEXT_DIM)
                .tooltip(move |_, cx| {
                    cx.new(|_| {
                        super::meter::RowsTooltip::separated(
                            tooltip_name.clone(),
                            tooltip
                                .strip_prefix(&format!("{} · ", tooltip_name))
                                .unwrap_or(&tooltip),
                        )
                    })
                    .into()
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.dismiss_composer_popover(&this.swarm_list_focus.clone(), true, window, cx);
                    cx.emit(OpenSwarmWorker(id.clone()));
                }))
                .children(crate::fixture_control_targets::marker(
                    || format!("status-worker:{}", worker.session_id),
                    || Some(self.session_id.clone()),
                ))
                .child(
                    div()
                        .debug_selector(move || format!("swarm-list-mark-{index}"))
                        .flex_none()
                        .size(px(11.0))
                        .children(mark),
                )
                .child(
                    div()
                        .flex_none()
                        .text_size(px(11.5))
                        .children(worker.icon_text()),
                )
                .child(
                    div()
                        .debug_selector(move || format!("swarm-list-title-{index}"))
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(theme.TEXT)
                        .child(label),
                )
                .children(isolation)
                .children(model.map(|model| {
                    div()
                        .debug_selector(move || format!("swarm-list-model-{index}"))
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(3.0))
                        .child(provider)
                        .child(div().min_w_0().truncate().child(model))
                        // Same circle as the composer pill, right after the
                        // model it applies to.
                        .children(effort.map(|effort| {
                            div()
                                .debug_selector(move || format!("swarm-list-effort-{index}"))
                                .flex_none()
                                // A drawn rung in its own heat tint.
                                .child(effort)
                        }))
                }))
                .children(tokens.map(|tokens| {
                    div()
                        .debug_selector(move || format!("swarm-list-tokens-{index}"))
                        .flex_none()
                        .child(tokens)
                }))
                .children(cost.map(|cost| {
                    div()
                        .debug_selector(move || format!("swarm-list-cost-{index}"))
                        .flex_none()
                        .child(cost)
                }))
                .child(
                    div()
                        .debug_selector(move || format!("swarm-list-state-{index}"))
                        .flex_none()
                        .max_w(gpui::relative(0.3))
                        .truncate()
                        .child(worker.status_text()),
                );
                row.into_any_element()
            })
            .collect::<Vec<_>>();
        let mut rows = Vec::new();
        let mut row_focus = Vec::new();
        let mut scroll_indices = Vec::new();
        let has_workers = active_count + finished_count > 0;
        let has_jobs = !running_jobs.is_empty() || finished_count_jobs > 0;
        if has_workers {
            rows.push(work_section_header("Workers", "Workers", active_count).into_any_element());
            scroll_indices.extend(rows.len()..rows.len() + primary_count);
            row_focus.extend_from_slice(&self.swarm_picker_rows[..primary_count]);
            rows.extend(worker_rows.drain(..primary_count));
        }
        if finished_count > 0 {
            scroll_indices.push(rows.len());
            row_focus.push(self.swarm_finished_focus.clone());
            rows.push(
                work_section_toggle(
                    "swarm-finished-toggle",
                    "Finished workers",
                    self.swarm_finished_open,
                    finished_count,
                    &self.swarm_finished_focus,
                )
                .when(active_count > 0, |el| el.mt(px(2.0)))
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.swarm_finished_open = !this.swarm_finished_open;
                    cx.notify();
                }))
                .children(crate::fixture_control_targets::marker(
                    || "finished-workers".into(),
                    || Some(self.session_id.clone()),
                ))
                .into_any_element(),
            );
            scroll_indices.extend(rows.len()..rows.len() + worker_rows.len());
            row_focus.extend_from_slice(&self.swarm_picker_rows[primary_count..]);
            rows.extend(worker_rows);
        }
        if has_workers && has_jobs {
            rows.push(
                div()
                    .flex_none()
                    .py(px(3.0))
                    .child(Divider::horizontal())
                    .into_any_element(),
            );
        }
        if !running_jobs.is_empty() {
            rows.push(
                work_section_header("Background tasks", "Background tasks", running_jobs.len())
                    .into_any_element(),
            );
        }
        for (index, job) in running_jobs.iter().enumerate() {
            scroll_indices.push(rows.len());
            let (entry, focus) = self.render_background_job_entry(index, rows.len(), job, cx);
            rows.push(entry);
            row_focus.push(focus);
        }
        if finished_count_jobs > 0 {
            let focus = self
                .background_jobs
                .finished_focus
                .get_or_insert_with(|| cx.focus_handle())
                .clone();
            scroll_indices.push(rows.len());
            row_focus.push(focus.clone());
            rows.push(
                work_section_toggle(
                    "finished-tasks-toggle",
                    "Finished tasks",
                    self.background_jobs.finished_open,
                    finished_count_jobs,
                    &focus,
                )
                .when(!running_jobs.is_empty(), |el| el.mt(px(2.0)))
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.toggle_finished_background_jobs(cx);
                }))
                .children(crate::fixture_control_targets::marker(
                    || "finished-tasks".into(),
                    || Some(self.session_id.clone()),
                ))
                .into_any_element(),
            );
            if let Some(finished) = finished_jobs {
                for (index, job) in finished.into_iter().enumerate() {
                    scroll_indices.push(rows.len());
                    let (entry, focus) = self.render_background_job_entry(
                        running_jobs.len() + index,
                        rows.len(),
                        &job,
                        cx,
                    );
                    rows.push(entry);
                    row_focus.push(focus);
                }
            }
        }
        let scroll = self.swarm_list_scroll.clone();
        let measure = scroll.clone();
        let viewport = window.viewport_size().height;
        let automatic = popup::scroll_height(viewport, false);
        let resize_bounds = px(80.).min(automatic)..=(viewport * 0.8).max(automatic);
        let limit = self
            .swarm_list_resize
            .content_cap(automatic, &resize_bounds);
        let row_focus = std::rc::Rc::new(row_focus);
        let focus_row: std::rc::Rc<dyn Fn(&FocusHandle, &mut Window, &mut App)> = {
            let rows = row_focus.clone();
            std::rc::Rc::new(move |next, window, cx| {
                if let Some(index) = rows.iter().position(|row| row == next) {
                    scroll.scroll_to_item(if index == 0 { 0 } else { scroll_indices[index] });
                }
                window.focus(next, cx);
            })
        };
        let row_focus_for_arrows = row_focus.clone();
        let focus_row_for_arrows = focus_row.clone();
        Some(
            gpui::deferred(
                Popup::new(
                    div()
                        .id("swarm-list")
                        .debug_selector(|| "swarm-list".into())
                        .track_focus(&self.swarm_list_focus)
                        .on_key_down(cx.listener(
                            move |panel, event: &gpui::KeyDownEvent, window, cx| {
                                if key_focus.is_focused(window)
                                    && event.keystroke.modifiers == gpui::Modifiers::default()
                                    && matches!(event.keystroke.key.as_str(), "enter" | "space")
                                {
                                    panel.close_swarm_to_trigger(window, cx);
                                    cx.stop_propagation();
                                    return;
                                }
                                let tab_peer = crate::keyboard::tab_direction(event)
                                    .and_then(|reverse| {
                                        if key_focus.is_focused(window) {
                                            return if reverse {
                                                row_focus.last()
                                            } else {
                                                row_focus.first()
                                            };
                                        }
                                        let current = row_focus
                                            .iter()
                                            .position(|row| row.is_focused(window))?;
                                        let peer = if reverse {
                                            current.checked_sub(1)?
                                        } else {
                                            current + 1
                                        };
                                        row_focus.get(peer)
                                    })
                                    .cloned();
                                if let Some(next) = tab_peer {
                                    focus_row(&next, window, cx);
                                    cx.stop_propagation();
                                }
                            },
                        ))
                        .key_context(crate::menu::CONTEXT)
                        .on_action({
                            let row_focus = row_focus_for_arrows.clone();
                            let focus_row = focus_row_for_arrows.clone();
                            move |_: &crate::menu::SelectNext, window, cx| {
                                match crate::keyboard::row_peer(&row_focus, true, window, cx) {
                                    Some(next) => focus_row(&next, window, cx),
                                    None => cx.propagate(),
                                }
                            }
                        })
                        .on_action({
                            let row_focus = row_focus_for_arrows;
                            let focus_row = focus_row_for_arrows;
                            move |_: &crate::menu::SelectPrevious, window, cx| {
                                match crate::keyboard::row_peer(&row_focus, false, window, cx) {
                                    Some(next) => focus_row(&next, window, cx),
                                    None => cx.propagate(),
                                }
                            }
                        })
                        .w_full()
                        .min_w_0()
                        .max_h_full()
                        .p(px(4.0))
                        .flex()
                        .flex_col()
                        .rounded(Radius::LG)
                        .bg(Elevation::Elevated.bg(theme))
                        .border_1()
                        .border_color(Elevation::Elevated.border(theme))
                        .shadow(Elevation::Elevated.shadow())
                        .text_color(theme.TEXT)
                        .occlude()
                        .child(self.swarm_list_resize.handle(
                            "active-work-resize",
                            "active-work-resize",
                            move || measure.bounds().size.height,
                            resize_bounds,
                            cx,
                        ))
                        .child(
                            div()
                                .id("swarm-list-scroll")
                                .debug_selector(|| "swarm-list-scroll".into())
                                .track_scroll(&self.swarm_list_scroll)
                                .max_h(limit)
                                .min_h_0()
                                .overflow_y_scroll()
                                .flex()
                                .flex_col()
                                .children(rows),
                        ),
                    px(5.),
                )
                .at_composer()
                .dismiss_outside(Some(std::rc::Rc::new(move |window, cx| {
                    let _ = owner.update(cx, |panel, cx| {
                        panel.dismiss_composer_popover(&focus, true, window, cx);
                    });
                }))),
            )
            .with_priority(1)
            .into_any_element(),
        )
    }
}

/// Icon size inside the workers and background-task buttons.
const WORK_ICON: f32 = 14.;
/// Tabular figures, so a ticking count never shifts the icon beside it.
/// Built once: the bar re-renders on every streamed token.
static TABULAR_NUMBERS: std::sync::LazyLock<gpui::FontFeatures> =
    std::sync::LazyLock::new(|| gpui::FontFeatures(std::sync::Arc::new(vec![("tnum".into(), 1)])));

/// One kind of live work in the bar, Delta's Background Terminals button: a
/// small icon and its count on a subtle fill, accent-tinted while the list is
/// open. Both kinds open the same list, so the click lives on their row.
fn work_count_button(selector: &'static str, open: bool, ink: gpui::Rgba) -> gpui::Div {
    div()
        .debug_selector(move || selector.into())
        .h_full()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(2.0))
        .px(px(4.0))
        .rounded(Radius::MD)
        .text_size(px(11.0))
        .font_features(TABULAR_NUMBERS.clone())
        .text_color(if open { Theme::global().ACCENT } else { ink })
        .bg(if open { accent_tint_bg() } else { hover_bg() })
        .when(!open, |el| el.hover(|el| el.bg(selected_bg())))
}

fn work_section_header(label: &'static str, title: &'static str, count: usize) -> gpui::Div {
    let theme = Theme::global();
    div()
        .debug_selector(move || format!("work-section-{label}"))
        .flex_none()
        .min_w_0()
        .child(
            ListHeader::new(title).end_slot(
                div()
                    .text_size(TextSize::XSmall.px())
                    .text_color(theme.TEXT_FAINT)
                    .child(count.to_string()),
            ),
        )
}

fn work_section_toggle(
    id: &'static str,
    label: &'static str,
    open: bool,
    count: usize,
    focus: &FocusHandle,
) -> gpui::Stateful<gpui::Div> {
    let theme = Theme::global();
    let arrow = if open { '▾' } else { '▸' };
    crate::keyboard::tracked_button(div().id(id), focus)
        .debug_selector(move || format!("work-section-{label}"))
        .flex_none()
        .w_full()
        .min_w_0()
        .px(px(8.0))
        .py(px(4.0))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(6.0))
        .rounded(Radius::SM)
        .cursor_pointer()
        .text_size(TextSize::XSmall.px())
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(theme.TEXT_DIM)
        .hover(|el| el.bg(hover_bg()).text_color(theme.TEXT))
        .child(div().min_w_0().truncate().child(format!("{arrow} {label}")))
        .child(
            div()
                .flex_none()
                .text_color(theme.TEXT_FAINT)
                .child(count.to_string()),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup(cx: &mut gpui::TestAppContext) -> (Entity<Panel>, &mut gpui::VisualTestContext) {
        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            let mut workspace =
                crate::workspace::Workspace::for_test(crate::learning::Coach::new(), cx);
            workspace.push_test_panel("activity-bar", cx);
            workspace
        });
        let panel = workspace.update(vcx, |workspace, _| workspace.test_panel(0).unwrap());
        (panel, vcx)
    }

    fn worker(name: &str, status: &str) -> Worker {
        let session: jcode_sdk::SessionInfo = serde_json::from_value(serde_json::json!({
            "session_id": format!("session_{name}_1_a"), "status": "idle",
            "parent_session_id": "lead", "swarm_status": status,
        }))
        .unwrap();
        Worker::from_session(&session, None, 0)
    }

    fn worker_with_grant(name: &str, status: &str) -> Worker {
        let session: jcode_sdk::SessionInfo = serde_json::from_value(serde_json::json!({
            "session_id": format!("session_{name}_1_a"), "status": "idle",
            "parent_session_id": "lead", "swarm_status": status,
            "spawn_grant": {
                "spawn": {"depth": 1, "max_agents": 32},
                "limits": {"tool_calls": 600, "runtime_secs": 28}
            }
        }))
        .unwrap();
        Worker::from_session(&session, None, 0)
    }

    fn event(value: serde_json::Value) -> ApiEvent {
        let mut value = value;
        value["session_id"] = serde_json::json!("activity-bar");
        serde_json::from_value(value).unwrap()
    }

    fn press(vcx: &mut gpui::VisualTestContext, key: &str) {
        let keystroke = gpui::Keystroke::parse(key).unwrap();
        vcx.simulate_event(gpui::KeyDownEvent {
            keystroke: keystroke.clone(),
            is_held: false,
            prefer_character_input: false,
        });
        vcx.simulate_event(gpui::KeyUpEvent { keystroke });
        vcx.run_until_parked();
    }

    #[gpui::test]
    fn footer_status_tracks_idle_work_tools_and_final(cx: &mut gpui::TestAppContext) {
        let (panel, vcx) = setup(cx);
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("session-status-idle").is_some());
        let bar = px(super::super::chrome::TAB_HEIGHT);
        for (frame, expected) in [
            (
                serde_json::json!({"ev":"reasoning_delta","text":"hm"}),
                "session-status-working",
            ),
            (
                serde_json::json!({"ev":"tool_start","call_id":"c1","name":"swarm"}),
                "session-status-tools",
            ),
            (
                serde_json::json!({"ev":"tool_input_delta","call_id":"c1","delta":"{\"action\":\"await_members\"}"}),
                "session-status-waiting",
            ),
            (
                serde_json::json!({"ev":"tool_done","call_id":"c1","name":"swarm","output":"timed out"}),
                "session-status-working",
            ),
            (serde_json::json!({"ev":"turn_done"}), "session-status-done"),
            (
                serde_json::json!({"ev":"session_status","status":"idle"}),
                "session-status-done",
            ),
            (
                serde_json::json!({"ev":"message_accepted"}),
                "session-status-working",
            ),
            (
                serde_json::json!({"ev":"error","code":"internal","message":"Failed"}),
                "session-status-error",
            ),
            (
                serde_json::json!({"ev":"session_status","status":"idle"}),
                "session-status-error",
            ),
        ] {
            let before = vcx.debug_bounds("session-status").expect("footer slot");
            panel.update(vcx, |panel, cx| panel.apply(&event(frame.clone()), cx));
            vcx.run_until_parked();
            assert!(vcx.debug_bounds(expected).is_some(), "{frame}");
            let after = vcx.debug_bounds("session-status").unwrap();
            assert_eq!(after.size.height, bar, "{expected} keeps the bar height");
            assert_eq!(after.top(), before.top());
            // Every state is a square mark; the words live in the tooltip.
            assert!(vcx.debug_bounds("session-status-label").is_none());
            assert_eq!(after.size.width, bar, "{expected} is a square mark");
        }
    }

    #[gpui::test]
    fn a_cancelled_tool_only_turn_is_stopped_but_a_later_final_is_done(
        cx: &mut gpui::TestAppContext,
    ) {
        let (panel, vcx) = setup(cx);
        for (case, events, expected) in [
            (
                "turn cancelled",
                vec![
                    serde_json::json!({"ev":"tool_start","call_id":"ask","name":"ask"}),
                    serde_json::json!({"ev":"tool_done","call_id":"ask","name":"ask","output":"[Tool 'ask' cancelled by the user after 1.0s]","error":"cancelled by the user"}),
                    serde_json::json!({"ev":"turn_done"}),
                ],
                "session-status-stopped",
            ),
            (
                "next turn",
                vec![serde_json::json!({"ev":"message_accepted"})],
                "session-status-working",
            ),
            (
                "assistant continues after a single cancelled tool",
                vec![
                    serde_json::json!({"ev":"tool_start","call_id":"bash","name":"bash"}),
                    serde_json::json!({"ev":"tool_done","call_id":"bash","name":"bash","output":"Tool cancelled","error":"cancelled by the user"}),
                    serde_json::json!({"ev":"text_delta","text":"Completed without that tool."}),
                    serde_json::json!({"ev":"turn_done"}),
                ],
                "session-status-done",
            ),
        ] {
            panel.update(vcx, |panel, cx| {
                for frame in &events {
                    panel.apply(&event(frame.clone()), cx);
                }
            });
            vcx.run_until_parked();
            assert!(vcx.debug_bounds(expected).is_some(), "{case}");
        }
    }

    #[gpui::test]
    fn workers_running_independently_do_not_mean_the_session_is_waiting(
        cx: &mut gpui::TestAppContext,
    ) {
        let (panel, vcx) = setup(cx);
        panel.update(vcx, |panel, cx| {
            panel.set_swarm_workers(vec![worker("rose", "running")], cx);
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("session-status-idle").is_some());
        assert!(vcx.debug_bounds("session-status-waiting").is_none());
        assert!(vcx.debug_bounds("composer-workers").is_some());
        assert!(vcx.debug_bounds("composer-workers-count").is_some());

        panel.update(vcx, |panel, cx| {
            panel.set_swarm_workers(vec![worker("rose", "ready")], cx)
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("session-status-idle").is_some());
        assert!(vcx.debug_bounds("composer-workers-count").is_none());
        assert!(vcx.debug_bounds("composer-workers-awaiting").is_none());
    }

    #[gpui::test]
    fn active_work_shows_only_the_live_kinds_and_keeps_an_idle_history_trigger(
        cx: &mut gpui::TestAppContext,
    ) {
        let (panel, vcx) = setup(cx);
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("composer-workers").is_none());

        panel.update(vcx, |panel, cx| panel.seed_active_work_fixture(2, cx));
        vcx.run_until_parked();
        let workers = vcx.debug_bounds("composer-workers-count").unwrap();
        let jobs = vcx.debug_bounds("composer-background-icon").unwrap();
        assert!(vcx.debug_bounds("composer-background-count").is_some());
        assert!(jobs.left() > workers.right());

        panel.update(vcx, |panel, cx| panel.set_swarm_workers(Vec::new(), cx));
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("composer-workers-icon").is_none());
        assert!(vcx.debug_bounds("composer-workers-count").is_none());
        assert!(vcx.debug_bounds("composer-background-count").is_some());

        panel.update(vcx, |panel, cx| {
            panel.apply(
                &event(serde_json::json!({
                    "ev": "background_tasks",
                    "snapshot": {"tasks": [{
                        "task_id": "finished", "label": "Finished", "status": "completed",
                        "started_at": "2026-11-20T13:00:00Z", "stalled": false, "can_cancel": false
                    }]}
                })),
                cx,
            );
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("composer-workers-icon").is_some());
        assert!(vcx.debug_bounds("composer-workers-count").is_none());
        assert!(vcx.debug_bounds("composer-background-icon").is_none());
    }

    #[gpui::test]
    fn active_work_hover_orders_live_rows_and_caps_them_before_finished_summary(
        cx: &mut gpui::TestAppContext,
    ) {
        let (panel, vcx) = setup(cx);
        panel.update(vcx, |panel, cx| panel.seed_active_work_fixture(8, cx));
        vcx.run_until_parked();
        let pill = vcx.debug_bounds("composer-workers").unwrap();
        vcx.simulate_mouse_move(pill.center(), None, Default::default());
        vcx.run_until_parked();
        vcx.executor().advance_clock(Duration::from_secs(1));
        vcx.run_until_parked();

        let worker = vcx.debug_bounds("active-work-tooltip-worker-1").unwrap();
        let first_job = vcx.debug_bounds("active-work-tooltip-job-0").unwrap();
        let last_job = vcx.debug_bounds("active-work-tooltip-job-5").unwrap();
        let more = vcx.debug_bounds("active-work-tooltip-more").unwrap();
        let summary = vcx.debug_bounds("active-work-tooltip-finished").unwrap();
        assert!(worker.bottom() <= first_job.top());
        assert!(last_job.bottom() <= more.top());
        assert!(more.bottom() <= summary.top());
        assert!(vcx.debug_bounds("active-work-tooltip-worker-2").is_none());
        assert!(vcx.debug_bounds("active-work-tooltip-job-6").is_none());
    }

    #[gpui::test]
    fn swarm_popover_dismisses_with_escape_and_outside_click(cx: &mut gpui::TestAppContext) {
        cx.update(crate::bind_workspace_keys);
        let (panel, vcx) = setup(cx);
        panel.update(vcx, |panel, cx| {
            panel.set_swarm_workers(vec![worker("rose", "running")], cx);
        });
        vcx.run_until_parked();
        for escape in [true, false] {
            let pill = vcx.debug_bounds("composer-workers").expect("workers pill");
            vcx.simulate_click(pill.center(), gpui::Modifiers::default());
            vcx.run_until_parked();
            assert!(vcx.debug_bounds("swarm-list").is_some());
            if escape {
                vcx.simulate_keystrokes("escape");
            } else {
                let input = vcx.debug_bounds("prompt-input").expect("composer");
                vcx.simulate_click(input.center(), gpui::Modifiers::default());
            }
            vcx.run_until_parked();
            assert!(vcx.debug_bounds("swarm-list").is_none());
        }
    }

    /// The Workers panel used to spend a second line under each worker on its
    /// spawn grant. The row is one line with or without a grant.
    #[gpui::test]
    fn spawn_grant_adds_no_second_line_to_a_worker_row(cx: &mut gpui::TestAppContext) {
        let (panel, vcx) = setup(cx);
        panel.update(vcx, |panel, cx| {
            panel.set_swarm_workers(
                vec![
                    worker_with_grant("rose", "running"),
                    worker_with_grant("tulip", "running"),
                ],
                cx,
            );
            panel.swarm_list_open = true;
            cx.notify();
        });
        vcx.run_until_parked();
        let first_with = vcx
            .debug_bounds("swarm-list-worker-0")
            .expect("worker row paints")
            .bottom();
        let gap_with = vcx
            .debug_bounds("swarm-list-worker-1")
            .expect("second worker row paints")
            .top()
            - first_with;

        panel.update(vcx, |panel, cx| {
            panel.set_swarm_workers(
                vec![worker("rose", "running"), worker("tulip", "running")],
                cx,
            );
            cx.notify();
        });
        vcx.run_until_parked();
        let first_without = vcx
            .debug_bounds("swarm-list-worker-0")
            .expect("worker row paints")
            .bottom();
        let gap_without = vcx
            .debug_bounds("swarm-list-worker-1")
            .expect("second worker row paints")
            .top()
            - first_without;
        assert_eq!(
            gap_with, gap_without,
            "a spawn grant must not add a second line under a worker row"
        );
    }

    #[gpui::test]
    fn swarm_overlay_preserves_the_transcript_viewport_and_scroll(cx: &mut gpui::TestAppContext) {
        let (panel, vcx) = setup(cx);
        panel.update(vcx, |panel, cx| {
            *panel.items = (0..80)
                .map(|n| Item::Assistant(format!("History {n}")))
                .collect();
            panel.set_swarm_workers(vec![worker("rose", "running")], cx);
        });
        vcx.run_until_parked();
        scroll_momentum_tests::settle(vcx);
        panel.update(vcx, |panel, cx| panel.scroll_transcript_direct(400.0, cx));
        vcx.run_until_parked();
        scroll_momentum_tests::settle(vcx);
        let geometry = |panel: &Panel, _app: &App| {
            let top = panel.transcript_list.logical_scroll_top();
            (
                panel.transcript_list.viewport_bounds(),
                top.item_ix,
                top.offset_in_item,
                panel.transcript_end_pad,
            )
        };
        let before = panel.read_with(vcx, geometry);
        let composer_before = vcx.debug_bounds("composer").unwrap();
        for open in [true, false] {
            let pill = vcx.debug_bounds("composer-workers").unwrap();
            vcx.simulate_click(pill.center(), Default::default());
            vcx.run_until_parked();
            scroll_momentum_tests::settle(vcx);
            assert_eq!(panel.read_with(vcx, geometry), before);
            assert_eq!(vcx.debug_bounds("composer").unwrap(), composer_before);
            assert_eq!(vcx.debug_bounds("swarm-list").is_some(), open);
        }
    }

    #[gpui::test]
    fn swarm_background_spans_the_composer_without_covering_it(cx: &mut gpui::TestAppContext) {
        let (panel, vcx) = setup(cx);
        let window = vcx.update(|window, _| window.window_handle());
        vcx.simulate_window_resize(window, gpui::size(px(1100.), px(650.)));
        panel.update(vcx, |panel, cx| {
            panel.set_swarm_workers(vec![worker("rose", "running")], cx);
        });
        vcx.run_until_parked();
        let pill = vcx.debug_bounds("composer-workers").unwrap();
        vcx.simulate_click(pill.center(), Default::default());
        vcx.run_until_parked();
        let card = vcx.debug_bounds("swarm-list").unwrap();
        let composer = vcx.debug_bounds("composer").unwrap();
        assert_eq!(card.left(), composer.left(), "{card:?} vs {composer:?}");
        assert_eq!(card.right(), composer.right(), "{card:?} vs {composer:?}");
        assert!(card.bottom() < composer.top(), "{card:?} vs {composer:?}");
        assert!(pill.center().x >= card.left() && pill.center().x <= card.right());
        let outside = gpui::point(card.left() - px(5.), card.center().y);
        vcx.simulate_click(outside, Default::default());
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("swarm-list").is_none());
    }

    #[gpui::test]
    fn swarm_trigger_toggles_on_release_without_closing_on_press(cx: &mut gpui::TestAppContext) {
        let (panel, vcx) = setup(cx);
        panel.update(vcx, |panel, cx| {
            panel.set_swarm_workers(vec![worker("rose", "running")], cx);
        });
        vcx.run_until_parked();
        let pill = vcx.debug_bounds("composer-workers").unwrap();
        vcx.simulate_click(pill.center(), Default::default());
        vcx.run_until_parked();
        let pill = vcx.debug_bounds("composer-workers").unwrap();
        vcx.simulate_mouse_down(pill.center(), gpui::MouseButton::Left, Default::default());
        vcx.run_until_parked();
        assert!(
            vcx.debug_bounds("swarm-list").is_some(),
            "still open on press"
        );
        vcx.simulate_mouse_up(pill.center(), gpui::MouseButton::Left, Default::default());
        vcx.run_until_parked();
        assert!(
            vcx.debug_bounds("swarm-list").is_none(),
            "closed on release"
        );
        let trigger = panel.read_with(vcx, |panel, _| panel.swarm_trigger_focus.clone());
        assert!(
            vcx.update(|window, _| trigger.is_focused(window)),
            "focus returns to trigger"
        );
        for key in ["space", "enter"] {
            press(vcx, key);
            assert!(vcx.debug_bounds("swarm-list").is_some(), "{key} opens");
            press(vcx, key);
            assert!(vcx.debug_bounds("swarm-list").is_none(), "{key} closes");
            assert!(vcx.update(|window, _| trigger.is_focused(window)));
        }
    }

    #[gpui::test]
    fn effort_and_mode_pills_toggle_with_mouse_and_can_open_with_enter_or_space(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(crate::bind_workspace_keys);
        let (panel, vcx) = setup(cx);
        panel.update(vcx, |panel, cx| {
            panel.apply(
                &event(serde_json::json!({
                    "ev":"runtime_info", "provider":"openai", "model":"gpt-5.6-sol",
                    "reasoning_effort":"high", "routes":[]
                })),
                cx,
            );
            panel.active_skill = Some("test-mode".into());
            cx.notify();
        });
        vcx.run_until_parked();
        for (selector, kind) in [
            ("panel-model-effort", PickerKind::Effort),
            ("panel-mode", PickerKind::Context),
        ] {
            // Effort opens its Thinking Effort menu; mode opens a search.
            let is_open = |panel: &Panel, _app: &App| {
                if kind == PickerKind::Effort {
                    panel.effort_menu.is_some()
                } else {
                    panel
                        .picker_search
                        .as_ref()
                        .is_some_and(|(open, _)| *open == kind)
                }
            };
            let pill = vcx.debug_bounds(selector).unwrap();
            vcx.simulate_click(pill.center(), Default::default());
            vcx.run_until_parked();
            assert!(panel.read_with(vcx, is_open), "{selector} opens");
            let pill = vcx.debug_bounds(selector).unwrap();
            vcx.simulate_mouse_down(pill.center(), gpui::MouseButton::Left, Default::default());
            vcx.run_until_parked();
            assert!(
                panel.read_with(vcx, is_open),
                "{selector}: still open on press"
            );
            vcx.simulate_mouse_up(pill.center(), gpui::MouseButton::Left, Default::default());
            vcx.run_until_parked();
            assert!(
                !panel.read_with(vcx, is_open),
                "{selector}: closes on release"
            );
            let trigger =
                panel.read_with(vcx, |panel, _| panel.picker_triggers[kind as usize].clone());
            for key in ["enter", "space"] {
                vcx.update(|window, cx| window.focus(&trigger, cx));
                vcx.run_until_parked();
                press(vcx, key);
                assert!(panel.read_with(vcx, is_open), "{selector}: {key} opens");
                press(vcx, "escape");
                assert!(!panel.read_with(vcx, is_open));
                assert!(vcx.update(|window, _| trigger.is_focused(window)));
            }
        }
    }

    #[gpui::test]
    fn finished_workers_are_collapsed_and_use_the_lane_label(cx: &mut gpui::TestAppContext) {
        let (panel, vcx) = setup(cx);
        let session = serde_json::from_value(serde_json::json!({
            "session_id": "session_fox_1_a", "status": "closed", "parent_session_id": "activity-bar",
            "swarm_status": "stopped", "title": "Retry this lane after the previous worker failed",
            "agent_label": "tab-status"
        }))
        .unwrap();
        let finished = Worker::from_session(&session, None, 0);
        panel.update(vcx, |panel, cx| {
            panel.set_swarm_workers(vec![finished.clone(), worker("rose", "running")], cx);
        });
        vcx.run_until_parked();
        let pill = vcx.debug_bounds("composer-workers").unwrap();
        vcx.simulate_click(pill.center(), Default::default());
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("work-section-Workers").is_some());
        assert!(vcx.debug_bounds("swarm-list-worker-0").is_some());
        assert!(
            vcx.debug_bounds("swarm-list-worker-1").is_none(),
            "history starts collapsed"
        );
        let history = vcx.debug_bounds("work-section-Finished workers").unwrap();
        vcx.simulate_click(history.center(), Default::default());
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("swarm-list-worker-1").is_some());
        assert_eq!(finished.row_title(), "tab-status");
    }

    #[gpui::test]
    fn a_long_swarm_list_scrolls_without_moving_the_transcript(cx: &mut gpui::TestAppContext) {
        cx.update(crate::bind_workspace_keys);
        let (panel, vcx) = setup(cx);
        let window = vcx.update(|window, _| window.window_handle());
        vcx.simulate_window_resize(window, gpui::size(px(1060.), px(590.)));
        panel.update(vcx, |panel, cx| {
            *panel.items = (0..80)
                .map(|n| Item::Assistant(format!("History {n}")))
                .collect();
            panel.set_swarm_workers(
                (0..30)
                    .map(|n| worker(&format!("rose{n}"), "running"))
                    .collect(),
                cx,
            );
        });
        vcx.run_until_parked();
        scroll_momentum_tests::settle(vcx);
        panel.update(vcx, |panel, cx| panel.scroll_transcript_direct(400.0, cx));
        vcx.run_until_parked();
        scroll_momentum_tests::settle(vcx);
        let pill = vcx.debug_bounds("composer-workers").unwrap();
        vcx.simulate_click(pill.center(), Default::default());
        vcx.run_until_parked();
        let bounds = vcx.debug_bounds("swarm-list-scroll").unwrap();
        assert!(bounds.size.height <= px(280.));
        let offset = |panel: &Panel, _app: &App| panel.swarm_list_scroll.offset().y;
        let transcript = |panel: &Panel, _app: &App| {
            let top = panel.transcript_list.logical_scroll_top();
            (top.item_ix, top.offset_in_item)
        };
        let before = panel.read_with(vcx, transcript);
        let first = panel.read_with(vcx, |panel, _| panel.swarm_picker_rows[0].clone());
        press(vcx, "tab");
        assert!(vcx.update(|window, _| first.is_focused(window)));
        for _ in 0..29 {
            press(vcx, "tab");
        }
        assert!(panel.read_with(vcx, offset) < px(0.));
        press(vcx, "down");
        assert_eq!(panel.read_with(vcx, offset), px(0.));
        press(vcx, "up"); // wrap to the last worker and reveal it
        let last = panel.read_with(vcx, |panel, _| panel.swarm_picker_rows[29].clone());
        assert!(vcx.update(|window, _| last.is_focused(window)));
        assert!(panel.read_with(vcx, offset) < px(0.));
        press(vcx, "down");
        assert_eq!(panel.read_with(vcx, offset), px(0.));
        vcx.simulate_event(gpui::ScrollWheelEvent {
            position: bounds.center(),
            delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(-150.))),
            modifiers: Default::default(),
            touch_phase: gpui::TouchPhase::Moved,
        });
        vcx.run_until_parked();
        scroll_momentum_tests::settle(vcx);
        assert!(panel.read_with(vcx, offset) < px(0.));
        assert_eq!(panel.read_with(vcx, transcript), before);
    }

    #[gpui::test]
    fn auto_lane_row_can_be_opened_with_mouse_enter_or_space(cx: &mut gpui::TestAppContext) {
        let (panel, vcx) = setup(cx);
        let id = "session_puppy_1795159580000_abc";
        let session: jcode_sdk::SessionInfo = serde_json::from_value(serde_json::json!({
            "session_id": id, "status": "Active", "parent_session_id": "activity-bar",
            "swarm_status": "running", "title": "btw-enter"
        }))
        .unwrap();
        let opened = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        vcx.update(|_, cx| {
            let opened = opened.clone();
            cx.subscribe(&panel, move |_, event: &OpenSwarmWorker, _| {
                opened.borrow_mut().push(event.0.clone());
            })
            .detach();
        });
        panel.update(vcx, |panel, cx| {
            panel.set_swarm_workers(vec![Worker::from_session(&session, None, 0)], cx);
        });
        vcx.run_until_parked();
        for key in [None, Some("enter"), Some("space")] {
            let pill = vcx.debug_bounds("composer-workers").unwrap();
            vcx.simulate_click(pill.center(), gpui::Modifiers::default());
            vcx.run_until_parked();
            let label = vcx.debug_bounds("swarm-list-title-0").unwrap();
            let row = vcx.debug_bounds("swarm-list-worker-0").unwrap();
            assert!(label.size.width > px(0.0) && inside(label, row));
            if let Some(key) = key {
                vcx.simulate_keystrokes("tab");
                let keystroke = gpui::Keystroke::parse(key).unwrap();
                vcx.simulate_event(gpui::KeyDownEvent {
                    keystroke: keystroke.clone(),
                    is_held: false,
                    prefer_character_input: false,
                });
                vcx.simulate_event(gpui::KeyUpEvent { keystroke });
            } else {
                vcx.simulate_click(label.center(), gpui::Modifiers::default());
            }
            vcx.run_until_parked();
            assert_eq!(opened.borrow_mut().pop().as_deref(), Some(id), "{key:?}");
            assert!(vcx.debug_bounds("swarm-list").is_none());
        }
    }

    #[gpui::test]
    fn resizing_active_work_keeps_the_composer_and_transcript_in_place(
        cx: &mut gpui::TestAppContext,
    ) {
        let (panel, vcx) = setup(cx);
        panel.update(vcx, |panel, cx| {
            panel.apply(
                &event(serde_json::json!({"ev":"text_delta","text":"Transcript before resizing."})),
                cx,
            );
            panel.seed_active_work_fixture(2, cx);
        });
        vcx.run_until_parked();
        let pill = vcx.debug_bounds("composer-workers").unwrap().center();
        vcx.simulate_click(pill, Default::default());
        vcx.run_until_parked();
        let history = vcx
            .debug_bounds("work-section-Finished tasks")
            .unwrap()
            .center();
        vcx.simulate_click(history, Default::default());
        vcx.run_until_parked();

        let overlay = vcx.debug_bounds("swarm-list").unwrap();
        let composer = vcx.debug_bounds("composer").unwrap();
        let transcript = panel.update(vcx, |panel, _| panel.transcript_list.viewport_bounds());
        let start = vcx.debug_bounds("active-work-resize").unwrap().center();
        let end = start - gpui::point(px(0.), px(140.));
        vcx.simulate_mouse_down(start, gpui::MouseButton::Left, Default::default());
        vcx.simulate_mouse_move(end, Some(gpui::MouseButton::Left), Default::default());
        vcx.simulate_mouse_up(end, gpui::MouseButton::Left, Default::default());
        vcx.run_until_parked();

        let taller = vcx.debug_bounds("swarm-list").unwrap();
        assert!(taller.top() < overlay.top());
        assert_eq!(taller.bottom(), overlay.bottom());
        assert_eq!(composer, vcx.debug_bounds("composer").unwrap());
        assert_eq!(
            transcript,
            panel.update(vcx, |panel, _| panel.transcript_list.viewport_bounds())
        );

        vcx.simulate_click(pill, Default::default());
        vcx.run_until_parked();
        vcx.simulate_click(pill, Default::default());
        vcx.run_until_parked();
        let history = vcx
            .debug_bounds("work-section-Finished tasks")
            .unwrap()
            .center();
        vcx.simulate_click(history, Default::default());
        vcx.run_until_parked();
        assert_eq!(taller, vcx.debug_bounds("swarm-list").unwrap());
    }

    #[gpui::test]
    fn work_overlay_keeps_job_metadata_on_one_row_and_wraps_the_hover(
        cx: &mut gpui::TestAppContext,
    ) {
        let (panel, vcx) = setup(cx);
        let window = vcx.update(|window, _| window.window_handle());
        let title = "A task name long enough to need more than one tooltip line ".repeat(6);
        panel.update(vcx, |panel, cx| {
            panel.set_swarm_workers(vec![worker("rose", "ready")], cx);
            panel.apply(&event(serde_json::json!({
                "ev": "background_tasks",
                "snapshot": {"tasks": [
                    {"task_id":"active", "label":title, "status":"running", "last_output_line":"Compiling renderer", "started_at":"2026-11-20T13:00:00Z", "stalled":false, "can_cancel":true},
                    {"task_id":"failed", "label":"Check API", "status":"failed", "exit_code":17, "duration_secs":4.0, "started_at":"2026-11-20T13:00:00Z", "stalled":false, "can_cancel":false},
                    {"task_id":"cancelled", "label":"Stop watcher", "status":"failed", "cancelled":true, "duration_secs":1.0, "started_at":"2026-11-20T13:00:00Z", "stalled":false, "can_cancel":false},
                    {"task_id":"done", "label":"Run tests", "status":"completed", "duration_secs":2.0, "started_at":"2026-11-20T13:00:00Z", "stalled":false, "can_cancel":false}
                ]}
            })), cx);
        });
        vcx.run_until_parked();
        let pill = vcx.debug_bounds("composer-workers").unwrap();
        vcx.simulate_click(pill.center(), Default::default());
        vcx.run_until_parked();
        let history = vcx.debug_bounds("work-section-Finished tasks").unwrap();
        assert!(vcx.debug_bounds("background-job-row-1").is_none());
        vcx.simulate_click(history.center(), Default::default());
        for width in [1100., 430.] {
            vcx.simulate_window_resize(window, gpui::size(px(width), px(700.)));
            vcx.run_until_parked();
            let workers = vcx.debug_bounds("work-section-Workers").unwrap();
            let jobs = vcx.debug_bounds("work-section-Background tasks").unwrap();
            assert!(workers.bottom() <= jobs.top());
            assert!(vcx.debug_bounds("background-job-status-3").is_none());
            for (index, selectors) in [
                (
                    0,
                    ["mark", "title", "progress", "status", "duration"].as_slice(),
                ),
                (
                    1,
                    ["mark", "title", "status", "exit", "duration"].as_slice(),
                ),
                (2, ["mark", "title", "status", "duration"].as_slice()),
                (3, ["mark", "title", "duration"].as_slice()),
            ] {
                let mut bounds = |field| {
                    let selector = format!("background-job-{field}-{index}");
                    vcx.debug_bounds(Box::leak(selector.into_boxed_str()))
                        .unwrap()
                };
                let row = bounds("row");
                assert_eq!(row.size.height, px(22.0));
                let mut right = row.left();
                for field in selectors {
                    let field = bounds(field);
                    assert!(inside(field, row));
                    assert!(field.left() >= right);
                    right = field.right();
                }
            }
        }
        let row = vcx.debug_bounds("background-job-row-0").unwrap();
        vcx.simulate_mouse_move(row.center(), None, Default::default());
        vcx.run_until_parked();
        vcx.executor().advance_clock(Duration::from_secs(1));
        vcx.run_until_parked();
        let hover = vcx
            .debug_bounds("rows-tooltip-title")
            .expect("job title on hover");
        assert!(
            hover.size.height > row.size.height,
            "tooltip title must wrap"
        );
    }

    #[gpui::test]
    fn background_job_row_opens_live_output(cx: &mut gpui::TestAppContext) {
        let (panel, vcx) = setup(cx);
        let snapshot = |status: &str, tail: Option<&str>| {
            let frame = serde_json::json!({
                "ev": "background_tasks", "session_id": "activity-bar",
                "snapshot": {"tasks": [{"task_id":"job123","label":"Compile","status":status,
                    "started_at":"2026-11-20T13:00:00Z","stalled":false,"can_cancel": status == "running"},
                    {"task_id":"next","label":"Watch logs","status":"running",
                    "started_at":"2026-11-20T13:00:00Z","stalled":false,"can_cancel":true}],
                "output": tail.map(|tail| serde_json::json!({"task_id":"job123","tail":tail,"truncated":false}))},
            });
            serde_json::from_value::<jcode_sdk::ApiEvent>(frame).unwrap()
        };
        panel.update(vcx, |panel, cx| panel.apply(&snapshot("running", None), cx));
        vcx.run_until_parked();
        for key in [None, Some("enter"), Some("space")] {
            let pill = vcx.debug_bounds("composer-workers").expect("tasks pill");
            vcx.simulate_click(pill.center(), gpui::Modifiers::default());
            vcx.run_until_parked();
            assert!(
                vcx.debug_bounds("swarm-list").is_some(),
                "opened list: {key:?}"
            );
            let row = vcx
                .debug_bounds("background-job-row-0")
                .unwrap_or_else(|| panic!("background job row: {key:?}"));
            if let Some(key) = key {
                vcx.simulate_keystrokes("tab");
                let keystroke = gpui::Keystroke::parse(key).unwrap();
                vcx.simulate_event(gpui::KeyDownEvent {
                    keystroke: keystroke.clone(),
                    is_held: false,
                    prefer_character_input: false,
                });
                vcx.simulate_event(gpui::KeyUpEvent { keystroke });
            } else {
                vcx.simulate_click(row.center(), gpui::Modifiers::default());
            }
            vcx.run_until_parked();
            assert!(
                vcx.debug_bounds("background-job-detail").is_some(),
                "{key:?}"
            );
            let row = vcx.debug_bounds("background-job-row-0").unwrap();
            let detail = vcx.debug_bounds("background-job-detail").unwrap();
            let following = vcx.debug_bounds("background-job-row-1").unwrap();
            assert!(row.bottom() <= detail.top() && detail.bottom() <= following.top());
            assert!(inside(
                detail,
                vcx.debug_bounds("swarm-list-scroll").unwrap()
            ));
            panel.update(vcx, |panel, cx| {
                panel.apply(&snapshot("completed", Some("last line")), cx)
            });
            vcx.run_until_parked();
            assert!(vcx.debug_bounds("background-job-log").is_some());
            assert!(vcx.debug_bounds("background-job-cancel").is_none());
            vcx.simulate_click(pill.center(), gpui::Modifiers::default());
            vcx.run_until_parked();
            assert!(
                vcx.debug_bounds("swarm-list").is_none(),
                "dismissed list: {key:?}"
            );
            panel.update(vcx, |panel, cx| panel.apply(&snapshot("running", None), cx));
            vcx.run_until_parked();
        }
    }

    #[gpui::test]
    fn stalled_worker_is_visible_in_the_live_swarm_list(cx: &mut gpui::TestAppContext) {
        let (panel, vcx) = setup(cx);
        let dir = tempfile::tempdir().unwrap();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64;
        std::fs::write(dir.path().join("swarm.json"), serde_json::json!({
            "updated_at_unix_ms": now,
            "members": [{"session_id":"session_rose_1_a", "status":"running", "stalled_secs":601, "report_back_to_session_id":"lead"}]
        }).to_string()).unwrap();
        let mut sessions: Vec<jcode_sdk::SessionInfo> =
            serde_json::from_value(serde_json::json!([{
                "session_id":"session_rose_1_a", "status":"idle"
            }]))
            .unwrap();
        jcode_sdk::enrich_sessions_from_swarm_state(&mut sessions, dir.path());
        let stalled = Worker::from_session(&sessions[0], None, now);
        assert_eq!(stalled.state_text(), "stalled");
        assert!(
            stalled.state.is_live(),
            "a stalled worker still belongs to the live swarm"
        );
        panel.update(vcx, |panel, cx| {
            panel.set_swarm_workers(vec![stalled], cx);
            panel.swarm_list_open = true;
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("swarm-list-state-0").is_some());
        assert!(vcx.debug_bounds("composer-workers-count").is_some());
    }

    #[gpui::test]
    fn finishing_the_last_worker_moves_its_status_into_history(cx: &mut gpui::TestAppContext) {
        let (panel, vcx) = setup(cx);
        panel.update(vcx, |panel, cx| {
            panel.set_swarm_workers(vec![worker("rose", "running")], cx);
            panel.swarm_list_open = true;
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("swarm-list").is_some());
        panel.update(vcx, |panel, cx| {
            panel.set_swarm_workers(vec![worker("rose", "ready")], cx)
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("composer-workers-count").is_none());
        assert!(vcx.debug_bounds("swarm-list-state-0").is_none());
        let history = vcx.debug_bounds("work-section-Finished workers").unwrap();
        vcx.simulate_click(history.center(), Default::default());
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("swarm-list-state-0").is_some());
        assert!(vcx.debug_bounds("swarm-list-mark-0").is_some());
        panel.update(vcx, |panel, cx| panel.set_swarm_workers(Vec::new(), cx));
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("swarm-list").is_none());
    }

    /// The reload sequence: every worker row still carries the pre-reload word
    /// (`ready`), so nothing is live by state and the coordinator would read
    /// idle. The persisted await is what says it is waiting, and for whom.
    #[gpui::test]
    fn a_pending_background_await_names_the_workers_and_keeps_the_agent_waiting(
        cx: &mut gpui::TestAppContext,
    ) {
        let (panel, vcx) = setup(cx);
        assert!(
            vcx.debug_bounds("session-status-waiting").is_none(),
            "no await, no waiting status"
        );
        // kangaroo is not in the reloaded worker list at all, so nothing says
        // it finished; fox finished before the reload.
        panel.update(vcx, |panel, cx| {
            panel.set_swarm_workers(vec![worker("fox", "ready")], cx);
            panel.set_pending_awaits(
                vec![jcode_sdk::PendingAwait {
                    requested_ids: vec!["session_kangaroo_1_a".into()],
                    deadline_unix_ms: u64::MAX,
                }],
                cx,
            );
        });
        vcx.run_until_parked();
        assert_eq!(
            panel
                .read_with(vcx, |panel, _| panel.await_line())
                .as_deref(),
            Some("Waiting: kangaroo")
        );
        assert!(
            vcx.debug_bounds("session-status-waiting").is_some(),
            "the footer says the coordinator is waiting"
        );
        assert!(
            vcx.debug_bounds("composer-workers").is_some(),
            "no live worker, but the await still earns a pill"
        );
        assert!(
            vcx.debug_bounds("session-status-idle").is_none(),
            "a parked coordinator is waiting, not idle"
        );

        // The wake delivered: the mark goes away with the registration.
        panel.update(vcx, |panel, cx| panel.set_pending_awaits(Vec::new(), cx));
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("session-status-waiting").is_none());
        assert!(vcx.debug_bounds("session-status-idle").is_some());
    }

    #[gpui::test]
    fn an_expired_await_cannot_keep_an_idle_tab_waiting(cx: &mut gpui::TestAppContext) {
        let (panel, vcx) = setup(cx);
        let requested_ids = vec!["session_hog_1_a".into(), "session_dromedary_2_b".into()];
        let mode = |panel: &Panel| panel.tab_ring().map(|ring| ring.mode.label());
        panel.update(vcx, |panel, cx| {
            panel.set_pending_awaits(
                vec![jcode_sdk::PendingAwait {
                    requested_ids: requested_ids.clone(),
                    deadline_unix_ms: u64::MAX,
                }],
                cx,
            );
            assert_eq!(mode(panel), Some("waiting"));
            panel.set_pending_awaits(
                vec![jcode_sdk::PendingAwait {
                    requested_ids,
                    deadline_unix_ms: 1,
                }],
                cx,
            );
            assert_eq!(mode(panel), None, "an elapsed registration is not a wait");
            assert!(panel.awaiting_ids().is_empty());
        });
    }

    /// "Waiting for kangaroo, hedgehog, calf, sunflower" kept naming kangaroo
    /// and hedgehog after both had finished and stopped. A finished member
    /// drops out of the wait at once; when every member is finished, the
    /// coordinator is no longer waiting at all.
    #[gpui::test]
    fn finished_workers_drop_out_of_a_pending_await(cx: &mut gpui::TestAppContext) {
        let (panel, vcx) = setup(cx);
        let ids = ["kangaroo", "hedgehog", "calf", "sunflower"]
            .map(|name| format!("session_{name}_1_a"))
            .to_vec();
        panel.update(vcx, |panel, cx| {
            panel.set_swarm_workers(
                vec![
                    worker("kangaroo", "ready"),
                    worker("hedgehog", "stopped"),
                    worker("calf", "running"),
                    worker("sunflower", "running"),
                ],
                cx,
            );
            panel.set_pending_awaits(
                vec![jcode_sdk::PendingAwait {
                    requested_ids: ids.clone(),
                    deadline_unix_ms: u64::MAX,
                }],
                cx,
            );
        });
        vcx.run_until_parked();
        assert_eq!(
            panel
                .read_with(vcx, |panel, _| panel.await_line())
                .as_deref(),
            Some("Waiting: calf, sunflower")
        );
        assert_eq!(
            panel.read_with(vcx, |panel, _| panel.tab_ring().map(|r| r.mode.label())),
            Some("waiting")
        );
        panel.update(vcx, |panel, cx| {
            panel.set_swarm_workers(
                vec![
                    worker("kangaroo", "ready"),
                    worker("hedgehog", "stopped"),
                    worker("calf", "failed"),
                    worker("sunflower", "ready"),
                ],
                cx,
            )
        });
        vcx.run_until_parked();
        assert_eq!(panel.read_with(vcx, |panel, _| panel.await_line()), None);
        assert!(vcx.debug_bounds("session-status-waiting").is_none());
        assert_ne!(
            panel.read_with(vcx, |panel, _| panel.tab_ring().map(|r| r.mode.label())),
            Some("waiting")
        );
    }

    /// The row the user reported as "poodle compact-div… running 23m": the
    /// animal stands in for the name, then the task, the model, what the
    /// worker has spent and what it is doing right now.
    #[gpui::test]
    fn worker_rows_carry_the_model_spend_and_live_state(cx: &mut gpui::TestAppContext) {
        let (panel, vcx) = setup(cx);
        let mut row = worker("poodle", "running");
        row.label = Some("compact-divider".into());
        row.meta = jcode_sdk::WorkerMeta {
            model: Some("deepseek-v4.1-flash".into()),
            provider: Some("opencode-go".into()),
            effort: Some("high".into()),
            input_tokens: Some(12_400),
            output_tokens: Some(3_100),
            phase: Some(jcode_sdk::WorkerPhase::Tool),
            tool: Some("bash".into()),
            last_activity_ms: Some(0),
            ..jcode_sdk::WorkerMeta::default()
        };
        panel.update(vcx, |panel, cx| {
            panel.set_swarm_workers(vec![row], cx);
            panel.swarm_list_open = true;
        });
        vcx.run_until_parked();
        for selector in [
            "swarm-list-worker-0",
            "swarm-list-model-0",
            "swarm-list-effort-0",
            "swarm-list-tokens-0",
            "swarm-list-state-0",
        ] {
            assert!(vcx.debug_bounds(selector).is_some(), "{selector}");
        }
        // The cost cell appears exactly when the route is priced: a machine
        // with no models.dev cache shows tokens and no dollars, never "$0.00".
        let priced =
            jcode_base::model_pricing::lookup("opencode-go", "deepseek-v4.1-flash").is_some();
        assert_eq!(vcx.debug_bounds("swarm-list-cost-0").is_some(), priced);
        // The row is one line: the model is to the right of the task label and
        // the state is the last cell.
        let label = vcx.debug_bounds("swarm-list-model-0").unwrap();
        let state = vcx.debug_bounds("swarm-list-state-0").unwrap();
        assert!(label.right() <= state.left(), "model sits before the state");
        // The reasoning rung rides directly after the model it belongs to.
        let effort = vcx.debug_bounds("swarm-list-effort-0").unwrap();
        assert!(
            label.left() < effort.left() && effort.right() <= state.left(),
            "effort sits after the model and before the state: {label:?} {effort:?} {state:?}"
        );
    }

    /// A worker whose record names no effort shows no circle; the row must not
    /// claim the default rung.
    #[gpui::test]
    fn worker_rows_without_effort_show_no_circle(cx: &mut gpui::TestAppContext) {
        let (panel, vcx) = setup(cx);
        let mut row = worker("poodle", "running");
        row.meta = jcode_sdk::WorkerMeta {
            model: Some("deepseek-v4.1-flash".into()),
            provider: Some("opencode-go".into()),
            ..jcode_sdk::WorkerMeta::default()
        };
        panel.update(vcx, |panel, cx| {
            panel.set_swarm_workers(vec![row], cx);
            panel.swarm_list_open = true;
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("swarm-list-model-0").is_some());
        assert!(vcx.debug_bounds("swarm-list-effort-0").is_none());
    }

    fn inside(inner: gpui::Bounds<gpui::Pixels>, outer: gpui::Bounds<gpui::Pixels>) -> bool {
        inner.left() >= outer.left()
            && inner.right() <= outer.right()
            && inner.top() >= outer.top()
            && inner.bottom() <= outer.bottom()
    }

    /// The `38 ◦ ▮` report: finished workers inflated the count and the pill
    /// had no worker icon. The number is live workers only (running plus
    /// waiting), the drawn swarm mark leads, and the done ones live in the
    /// hover.
    #[gpui::test]
    fn the_pill_counts_live_workers_only_behind_a_drawn_swarm_icon(cx: &mut gpui::TestAppContext) {
        let (panel, vcx) = setup(cx);
        let mut workers = vec![
            worker("rose", "running"),
            worker("tulip", "running"),
            worker("fox", "blocked"),
        ];
        for index in 0..35 {
            workers.push(worker(&format!("done{index}"), "ready"));
        }
        panel.update(vcx, |panel, cx| panel.set_swarm_workers(workers, cx));
        vcx.run_until_parked();
        let pill = vcx.debug_bounds("composer-workers").expect("pill");
        let icon = vcx.debug_bounds("composer-workers-icon").expect("icon");
        let count = vcx.debug_bounds("composer-workers-count").expect("count");
        assert!(inside(icon, pill) && inside(count, pill));
        assert!(icon.right() <= count.left(), "the icon leads the count");
        assert_eq!(
            panel.read_with(vcx, |panel, _| {
                let tally = crate::swarm_view::SwarmTally::of(&panel.swarm_workers);
                tally.running + tally.waiting
            }),
            3
        );
        assert_eq!(
            panel.read_with(vcx, |panel, _| panel.test_swarm_indicator_count()),
            3
        );
        // The old segment bar is gone: no text-ish blocks after the number.
        for gone in [
            "composer-workers-bar",
            "composer-workers-done",
            "composer-workers-waiting",
        ] {
            assert!(vcx.debug_bounds(gone).is_none(), "{gone} must not render");
        }
    }

    #[gpui::test]
    fn a_parked_session_keeps_its_footer_status_and_worker_picker(cx: &mut gpui::TestAppContext) {
        let (panel, vcx) = setup(cx);
        panel.update(vcx, |panel, cx| {
            panel.set_swarm_workers(vec![worker("rose", "running")], cx);
            panel.set_pending_awaits(
                vec![jcode_sdk::PendingAwait {
                    requested_ids: vec!["session_rose_1_a".into()],
                    deadline_unix_ms: u64::MAX,
                }],
                cx,
            );
        });
        vcx.run_until_parked();
        let pill = vcx.debug_bounds("composer-workers").expect("pill");
        let count = vcx.debug_bounds("composer-workers-count").expect("count");
        let status = vcx
            .debug_bounds("session-status-waiting")
            .expect("waiting status");
        assert!(inside(count, pill));
        assert!(pill.right() <= status.left() || status.right() <= pill.left());
        assert!(vcx.debug_bounds("composer-workers-awaiting").is_none());
        vcx.simulate_click(pill.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("swarm-list").is_some());
    }
}
