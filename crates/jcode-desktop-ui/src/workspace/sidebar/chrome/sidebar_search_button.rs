use super::*;
use crate::components::{IconButton, Tooltip};

impl Workspace {
    pub(super) fn render_sidebar_search_icon(&self, cx: &mut Context<Self>) -> IconButton {
        IconButton::new("sidebar-search-icon", "Search all sessions")
            .relative()
            .children(crate::fixture_control_targets::marker(
                || "sidebar-search-icon".into(),
                || None,
            ))
            .icon(
                include_bytes!("../../../../../../assets/icons/tools/session_search.svg"),
                13.0,
            )
            .tooltip(Tooltip::text("Search all sessions").key_hint("Cmd+Shift+F"))
            .on_click(cx.listener(|this, _, window, cx| {
                cx.stop_propagation();
                this.open_session_search(&GlobalSearch, window, cx);
            }))
    }
}
