use super::*;
use crate::swarm_glyph::Marks;
use crate::swarm_view::SwarmTally;

const ROW_LIMIT: usize = 8;

pub(super) struct ActiveWorkRows {
    title: &'static str,
    awaiting: Option<String>,
    workers: Vec<Worker>,
    jobs: Vec<JobRow>,
    more: usize,
    finished_workers: usize,
    finished_jobs: usize,
}

struct JobRow {
    id: String,
    title: String,
    started_at: Option<Instant>,
}

impl ActiveWorkRows {
    pub(super) fn of(
        workers: &[Worker],
        jobs: &background_jobs::BackgroundJobs,
        awaiting: Option<String>,
    ) -> Self {
        let (running, finished) = jobs.sections();
        let tally = SwarmTally::of(workers);
        let workers: Vec<_> = workers
            .iter()
            .filter(|worker| worker.is_live())
            .take(ROW_LIMIT)
            .cloned()
            .collect();
        let visible_jobs: Vec<_> = running
            .iter()
            .take(ROW_LIMIT - workers.len())
            .map(|job| JobRow {
                id: job.task_id.clone(),
                title: job.label.split_whitespace().collect::<Vec<_>>().join(" "),
                started_at: jobs.started_at(&job.task_id),
            })
            .collect();
        Self {
            title: if running.is_empty() && finished.is_empty() {
                "Workers"
            } else {
                "Active work"
            },
            awaiting,
            more: tally.running + tally.waiting + running.len()
                - workers.len()
                - visible_jobs.len(),
            workers,
            jobs: visible_jobs,
            finished_workers: tally.done,
            finished_jobs: finished.len(),
        }
    }
}

type ReadActiveWork = Box<dyn Fn(&App) -> Option<ActiveWorkRows>>;

pub(super) struct WorkTooltip {
    rows: ReadActiveWork,
    marks: Marks,
    clocks: crate::pulse_text::Tickers,
    _live: Option<gpui::Subscription>,
}

impl WorkTooltip {
    pub(super) fn new<T: 'static>(
        source: gpui::WeakEntity<T>,
        project: impl Fn(&T) -> ActiveWorkRows + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        let live = source
            .upgrade()
            .map(|source| cx.observe(&source, |_, _, cx| cx.notify()));
        Self {
            rows: Box::new(move |cx| source.upgrade().map(|source| project(source.read(cx)))),
            marks: Marks::default(),
            clocks: crate::pulse_text::Tickers::default(),
            _live: live,
        }
    }

    fn worker_row(&mut self, index: usize, worker: &Worker, cx: &mut Context<Self>) -> gpui::Div {
        let theme = Theme::global();
        let mark = worker.glyph().map(|glyph| {
            self.marks
                .element(&worker.session_id, Mark::glyph(glyph, 11.), cx)
        });
        let model = worker.model_label().map(|name| {
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(3.))
                .child(worker.provider_mark(11., theme.composer_secondary()))
                .child(name)
        });
        let effort = worker
            .effort_level()
            .and_then(|effort| crate::effort_icon::icon(&effort, 11.));
        row()
            .debug_selector(move || format!("active-work-tooltip-worker-{index}"))
            .child(div().flex_none().size(px(11.)).children(mark))
            .children(worker.icon_text())
            .child(label(worker.name.clone()))
            .children(model)
            .children(effort)
            .child(
                div()
                    .flex_none()
                    .max_w(gpui::relative(0.32))
                    .truncate()
                    .child(worker.status_text()),
            )
    }
}

impl Render for WorkTooltip {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::global();
        let mut card = div()
            .debug_selector(|| "active-work-tooltip".into())
            .w(px(320.).min(window.viewport_size().width - px(24.)))
            .px_3()
            .py_2()
            .rounded_xl()
            .bg(theme.HEADER_BG)
            .border_1()
            .border_color(theme.PANEL_BORDER)
            .text_size(px(11.))
            .text_color(theme.composer_secondary())
            .flex()
            .flex_col()
            .gap(px(3.));
        let Some(ActiveWorkRows {
            title,
            awaiting,
            workers,
            jobs,
            more,
            finished_workers,
            finished_jobs,
        }) = (self.rows)(cx)
        else {
            return card;
        };
        card = card.child(
            div()
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme.TEXT)
                .child(title),
        );
        if let Some(awaiting) = awaiting {
            card = card.child(div().truncate().child(awaiting));
        }
        self.marks
            .retain(|key| workers.iter().any(|worker| worker.session_id == key));
        self.clocks
            .retain(|key| jobs.iter().any(|job| job.id == key));
        let mut rows = Vec::with_capacity(workers.len() + jobs.len());
        for (index, worker) in workers.iter().enumerate() {
            rows.push(self.worker_row(index, worker, cx));
        }
        for (index, job) in jobs.into_iter().enumerate() {
            let clock = job.started_at.map(|since| {
                self.clocks.get(
                    &job.id,
                    crate::pulse_text::Kind::Elapsed {
                        since,
                        format: format_tool_elapsed,
                    },
                    cx,
                )
            });
            rows.push(
                row()
                    .debug_selector(move || format!("active-work-tooltip-job-{index}"))
                    .child(crate::tool_icon::render("bg"))
                    .child(label(job.title))
                    .child(div().flex_none().children(clock)),
            );
        }
        card.children(rows)
            .when(more > 0, |card| {
                card.child(
                    div()
                        .debug_selector(|| "active-work-tooltip-more".into())
                        .child(format!("+{more} more")),
                )
            })
            .children(
                finished_summary(finished_workers, finished_jobs).map(|summary| {
                    div()
                        .debug_selector(|| "active-work-tooltip-finished".into())
                        .border_t_1()
                        .border_color(theme.PANEL_BORDER)
                        .pt_1()
                        .child(summary)
                }),
            )
    }
}

fn finished_summary(workers: usize, tasks: usize) -> Option<String> {
    let count = |n, singular, plural| {
        (n > 0).then(|| format!("{n} {}", if n == 1 { singular } else { plural }))
    };
    match (
        count(workers, "worker", "workers"),
        count(tasks, "task", "tasks"),
    ) {
        (Some(workers), Some(tasks)) => Some(format!("Finished · {workers} · {tasks}")),
        (Some(kind), None) | (None, Some(kind)) => Some(format!("Finished · {kind}")),
        (None, None) => None,
    }
}

#[test]
fn finished_summary_only_names_kinds_present() {
    assert_eq!(finished_summary(0, 0), None);
    assert_eq!(
        finished_summary(0, 12).as_deref(),
        Some("Finished · 12 tasks")
    );
    assert_eq!(
        finished_summary(1, 0).as_deref(),
        Some("Finished · 1 worker")
    );
    assert_eq!(
        finished_summary(3, 1).as_deref(),
        Some("Finished · 3 workers · 1 task")
    );
}

fn row() -> gpui::Div {
    div()
        .min_w_0()
        .flex()
        .items_center()
        .gap(px(4.))
        .whitespace_nowrap()
}

fn label(text: String) -> gpui::Div {
    div()
        .flex_1()
        .min_w_0()
        .truncate()
        .text_color(Theme::global().TEXT)
        .child(text)
}
