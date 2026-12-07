//! A worker's checkout isolation as one muted icon in its row. The icon names
//! the kind and its hover gives the checkout path, so the row stays one line.
//! A daemon too old to report isolation leaves the kind unknown: no icon.

use gpui::{AnyElement, IntoElement, Rgba, SharedString, div, prelude::*, px, svg};
use jcode_session_types::WorkerIsolation;

use crate::panel::meter::RowsTooltip;
use crate::swarm_view::Worker;

fn icon(isolation: WorkerIsolation) -> &'static [u8] {
    match isolation {
        WorkerIsolation::Shared => {
            include_bytes!("../../../../../../../assets/icons/modes/layers.svg")
        }
        WorkerIsolation::Worktree => {
            include_bytes!("../../../../../../../assets/icons/worktree.svg")
        }
        WorkerIsolation::ReadOnly => {
            include_bytes!("../../../../../../../assets/icons/tools/read.svg")
        }
    }
}

pub(crate) fn tooltip(worker: &Worker) -> Option<RowsTooltip> {
    let isolation = worker.meta.isolation?;
    Some(RowsTooltip {
        title: format!("Isolation: {isolation}"),
        rows: worker.meta.working_dir.iter().cloned().collect(),
    })
}

/// The icon, keyed by `key` and tagged `{key}-{kind}` so a test or a frame can
/// tell the kinds apart.
pub(crate) fn mark(worker: &Worker, key: String, size: f32, color: Rgba) -> Option<AnyElement> {
    let isolation = worker.meta.isolation?;
    let hover = tooltip(worker)?;
    let selector = format!("{key}-{isolation}");
    Some(
        div()
            .id(SharedString::from(key))
            .debug_selector(move || selector)
            .flex_none()
            .size(px(size))
            .child(svg().data(icon(isolation)).size(px(size)).text_color(color))
            .tooltip(move |_, cx| cx.new(|_| hover.clone()).into())
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_kind_draws_its_own_icon() {
        let kinds = [
            WorkerIsolation::Shared,
            WorkerIsolation::Worktree,
            WorkerIsolation::ReadOnly,
        ];
        for (index, kind) in kinds.iter().enumerate() {
            for other in &kinds[index + 1..] {
                assert_ne!(icon(*kind), icon(*other), "{kind} and {other}");
            }
        }
    }
}
