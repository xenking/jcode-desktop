use crate::swarm_view::Worker;
use jcode_desktop_harness::swarm_tree::include_ancestors;

pub(super) struct Rows<'a> {
    pub workers: Vec<&'a Worker>,
    pub primary_count: usize,
    pub active_count: usize,
    pub finished_count: usize,
}

pub(super) fn rows(workers: &[Worker], show_finished: bool) -> Rows<'_> {
    let active_count = workers.iter().filter(|worker| worker.is_live()).count();
    if workers.iter().all(|worker| worker.depth() == 1) {
        let mut primary: Vec<_> = workers.iter().filter(|worker| worker.is_live()).collect();
        primary.sort_by_key(|worker| !worker.is_active());
        let finished = workers.iter().filter(|worker| worker.is_finished());
        let finished_count = finished.clone().count();
        if show_finished {
            primary.extend(finished);
        }
        return Rows {
            workers: primary,
            primary_count: active_count,
            active_count,
            finished_count,
        };
    }
    let live = include_ancestors(
        workers
            .iter()
            .map(|worker| (worker.depth(), worker.is_live())),
    );
    let finished_count = workers
        .iter()
        .zip(&live)
        .filter(|(worker, visible)| !**visible && worker.is_finished())
        .count();
    let visible = if show_finished {
        include_ancestors(
            workers
                .iter()
                .map(|worker| (worker.depth(), worker.is_live() || worker.is_finished())),
        )
    } else {
        live
    };
    let workers: Vec<_> = workers
        .iter()
        .zip(visible)
        .filter_map(|(worker, visible)| visible.then_some(worker))
        .collect();
    Rows {
        primary_count: workers.len(),
        workers,
        active_count,
        finished_count,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn worker(id: &str, parent: Option<&str>, state: &str) -> jcode_sdk::SessionInfo {
        serde_json::from_value(serde_json::json!({
            "session_id": id, "status": "idle", "swarm_status": state,
            "parent_session_id": parent,
        }))
        .unwrap()
    }

    fn branch(sessions: &[jcode_sdk::SessionInfo]) -> Vec<Worker> {
        let forest = crate::swarm_view::worker_forest(sessions);
        crate::swarm_view::worker_branch(&forest, "root", &Default::default(), 0)
    }

    fn names<'a>(rows: &Rows<'a>) -> Vec<&'a str> {
        rows.workers
            .iter()
            .map(|worker| worker.name.as_str())
            .collect()
    }

    #[test]
    fn flat_workers_keep_active_first_and_finished_in_a_separate_section() {
        let workers = branch(&[
            worker("paused", Some("root"), "blocked"),
            worker("done", Some("root"), "ready"),
            worker("active", Some("root"), "running"),
        ]);
        let closed = rows(&workers, false);
        assert_eq!(names(&closed), ["active", "paused"]);
        let open = rows(&workers, true);
        assert_eq!(names(&open), ["active", "paused", "done"]);
        assert_eq!((open.primary_count, open.finished_count), (2, 1));
    }

    #[test]
    fn nested_workers_keep_finished_ancestors_and_only_fold_unrelated_finished_branches() {
        let workers = branch(&[
            worker("a-parent", Some("root"), "ready"),
            worker("child", Some("a-parent"), "ready"),
            worker("leaf", Some("child"), "running"),
            worker("other", Some("root"), "ready"),
        ]);
        let closed = rows(&workers, false);
        assert_eq!(names(&closed), ["a-parent", "child", "leaf"]);
        let open = rows(&workers, true);
        assert_eq!(names(&open), ["a-parent", "child", "leaf", "other"]);
        assert_eq!(
            (open.primary_count, open.active_count, open.finished_count),
            (4, 1, 1)
        );
    }
}
