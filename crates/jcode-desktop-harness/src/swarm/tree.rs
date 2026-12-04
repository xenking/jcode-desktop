use jcode_sdk::SessionInfo;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

pub struct SwarmForest<'a> {
    roots: Vec<&'a str>,
    children: HashMap<&'a str, Vec<&'a SessionInfo>>,
}

impl<'a> SwarmForest<'a> {
    pub fn new(
        sessions: &'a [SessionInfo],
        sibling_order: impl Fn(&SessionInfo, &SessionInfo) -> Ordering,
    ) -> Self {
        let mut forest = Self {
            roots: Vec::new(),
            children: HashMap::new(),
        };
        let ids: HashSet<_> = sessions.iter().map(|row| row.session_id.as_str()).collect();
        for session in sessions {
            let parent = session.parent_session_id.as_deref();
            if let Some(parent) = parent {
                forest.children.entry(parent).or_default().push(session);
            }
            if parent.is_none_or(|parent| !ids.contains(parent)) {
                forest.roots.push(&session.session_id);
            }
        }
        for siblings in forest.children.values_mut() {
            siblings.sort_by(|a, b| sibling_order(a, b));
        }
        forest
    }

    pub fn roots(&self) -> impl Iterator<Item = &'a str> + '_ {
        self.roots.iter().copied()
    }

    pub fn descendants(&self, root: &str) -> Vec<(usize, &'a SessionInfo)> {
        let mut rows = Vec::new();
        let mut seen = HashSet::from([root]);
        let mut stack: Vec<_> = self
            .children
            .get(root)
            .into_iter()
            .flatten()
            .rev()
            .map(|child| (1, *child))
            .collect();
        while let Some((depth, child)) = stack.pop() {
            if !seen.insert(child.session_id.as_str()) {
                continue;
            }
            rows.push((depth, child));
            if let Some(children) = self.children.get(child.session_id.as_str()) {
                stack.extend(children.iter().rev().map(|child| (depth + 1, *child)));
            }
        }
        rows
    }
}

pub fn include_ancestors(rows: impl DoubleEndedIterator<Item = (usize, bool)>) -> Vec<bool> {
    let mut child_depth = 0;
    let mut visible: Vec<_> = rows
        .rev()
        .map(|(depth, selected)| {
            let show = selected || depth < child_depth;
            if show {
                child_depth = depth;
            }
            show
        })
        .collect();
    visible.reverse();
    visible
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(id: &str, parent: Option<&str>, status: &str) -> SessionInfo {
        serde_json::from_value(serde_json::json!({
            "session_id": id, "parent_session_id": parent, "status": status,
        }))
        .unwrap()
    }

    fn branch<'a>(forest: &SwarmForest<'a>, id: &str) -> Vec<(usize, &'a str)> {
        forest
            .descendants(id)
            .iter()
            .map(|(depth, session)| (*depth, session.session_id.as_str()))
            .collect()
    }

    #[test]
    fn status_sort_moves_entire_branches_without_reordering_their_ancestry() {
        let mut sessions = [
            session("leaf", Some("middle"), "running"),
            session("middle", Some("agent"), "running"),
            session("root", None, "idle"),
            session("sibling", Some("root"), "ready"),
            session("agent", Some("root"), "running"),
        ];
        let active_first = |a: &SessionInfo, b: &SessionInfo| b.status.cmp(&a.status);
        assert_eq!(
            branch(&SwarmForest::new(&sessions, active_first), "root"),
            [(1, "agent"), (2, "middle"), (3, "leaf"), (1, "sibling")]
        );
        sessions[3].status = "running".into();
        sessions[4].status = "ready".into();
        assert_eq!(
            branch(&SwarmForest::new(&sessions, active_first), "root"),
            [(1, "sibling"), (1, "agent"), (2, "middle"), (3, "leaf")]
        );
    }

    #[test]
    fn a_missing_parent_leaves_an_orphan_at_the_top_of_its_own_branch() {
        let sessions = [
            session("root", None, "idle"),
            session("orphan", Some("gone"), "ready"),
            session("child", Some("orphan"), "running"),
        ];
        let forest = SwarmForest::new(&sessions, |_, _| Ordering::Equal);
        assert_eq!(forest.roots().collect::<Vec<_>>(), ["root", "orphan"]);
        assert!(branch(&forest, "root").is_empty());
        assert_eq!(branch(&forest, "orphan"), [(1, "child")]);
    }

    #[test]
    fn keeping_a_live_leaf_does_not_hide_its_finished_ancestors() {
        assert_eq!(
            include_ancestors(
                [(1, false), (1, false), (2, false), (3, true), (1, false)].into_iter()
            ),
            [false, true, true, true, false]
        );
    }
}
