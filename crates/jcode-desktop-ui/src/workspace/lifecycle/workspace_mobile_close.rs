use super::*;
use crate::harness::MobileSessionClose;

#[cfg(test)]
#[path = "workspace_mobile_close_tests.rs"]
mod tests;

impl Workspace {
    fn mobile_close_target(&self, request: &MobileSessionClose, cx: &App) -> Option<usize> {
        let id = request.target(&self.bridge)?;
        let mut matches = self
            .slots
            .iter()
            .enumerate()
            .filter(|(_, slot)| !slot.closing)
            .filter_map(|(index, slot)| slot.panel.chat().map(|panel| (index, panel)))
            .filter(|(_, panel)| panel.read(cx).session_id == id);
        let (index, panel) = matches.next()?;
        let entity = panel.entity_id();
        if matches.next().is_some()
            || self.daemon_running.contains_key(id)
            || self
                .active_modal::<FolderPicker>(cx)
                .is_some_and(|picker| picker.read(cx).source == Some(entity))
            || self
                .active_modal::<rename::Rename>(cx)
                .is_some_and(|editor| editor.read(cx).targets(panel))
            || self.global_voice.pending_for(entity)
            || !panel.read(cx).can_close_from_mobile(cx)
        {
            return None;
        }
        if self.single_panel
            && (index != 0
                || self.active != index
                || self.slots.iter().skip(1).any(|slot| !slot.closing)
                || self.sidebar_view == SidebarView::Settings
                || self.account_sign_in_visible
                || self.resume.is_some())
        {
            return None;
        }
        Some(index)
    }

    pub(super) fn request_mobile_close(&self, request: MobileSessionClose, cx: &mut Context<Self>) {
        let Some(handle) = self.bridge_window else {
            return;
        };
        let Some(index) = self.mobile_close_target(&request, cx) else {
            return;
        };
        let target = self.slots[index].panel.entity_id();
        let workspace = cx.entity_id();
        cx.defer(move |cx| {
            let _ = handle.update(cx, |root, window, cx| {
                let Ok(root) = root.downcast::<Workspace>() else {
                    return;
                };
                if root.entity_id() != workspace {
                    return;
                }
                root.update(cx, |this, cx| {
                    let Some(index) = this.mobile_close_target(&request, cx) else {
                        return;
                    };
                    if this.slots[index].panel.entity_id() != target {
                        return;
                    }
                    let Some(panel) = this.slots[index].panel.read_chat(cx) else {
                        return;
                    };
                    let refocus = panel.owns_keyboard_focus(window, cx);
                    this.sidebar_selection.remove(&panel.session_id);
                    this.begin_panel_close(index, cx);
                    if this.single_panel {
                        window.remove_window();
                    } else if refocus {
                        this.focus_active(window, cx);
                    }
                });
            });
        });
    }
}
