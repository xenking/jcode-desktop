//! The User Message Rail's index of every owner turn, and jumps to a turn
//! that may still lie in older, not yet paged in, history.
use super::*;
use crate::message_rail::{JumpStep, RailIndex, RailTurn};

/// Ordered owner turns among the current transcript render rows: prompts and
/// answered asks, the same turns the daemon counts in a page's prompt offset.
pub(in crate::panel) fn turn_anchors(
    rows: &[TranscriptRenderRow],
    items: &[Item],
) -> Vec<RailTurn> {
    rows.iter()
        .enumerate()
        .filter_map(|(row_index, row)| match row.source {
            TranscriptRowSource::Settled(item_index)
                if items.get(item_index).is_some_and(classify::is_user_turn) =>
            {
                Some(RailTurn::new(row_index, item_index))
            }
            _ => None,
        })
        .collect()
}

impl Panel {
    /// Every owner turn of this session: those before the loaded window by
    /// the daemon's count, then the loaded ones. Older daemons send no count,
    /// so their rail covers only the loaded turns.
    pub(in crate::panel) fn rail_index(&self, rows: &[TranscriptRenderRow]) -> RailIndex {
        let unloaded = self
            .history_paging
            .as_ref()
            .and_then(HistoryPaging::prompt_offset)
            .unwrap_or(0);
        RailIndex::new(unloaded, turn_anchors(rows, &self.items))
    }

    pub(in crate::panel) fn scroll_to_user_turn(
        &mut self,
        row_index: usize,
        cx: &mut Context<Self>,
    ) {
        if row_index >= self.transcript_list.item_count() {
            return;
        }
        self.cancel_transcript_momentum();
        self.release_startup_preview();
        self.stick_to_bottom = false;
        self.transcript_list.scroll_to(gpui::ListOffset {
            item_ix: row_index,
            offset_in_item: px(0.0),
        });
        cx.notify();
    }

    /// Scroll to the turn with session-wide `ordinal`, paging older history
    /// in first when it is not loaded. Each arriving page resumes the jump.
    pub(in crate::panel) fn jump_to_rail_turn(&mut self, ordinal: usize, cx: &mut Context<Self>) {
        let rows = self.transcript_render_rows();
        let index = self.rail_index(&rows);
        let has_older = self
            .history_paging
            .as_ref()
            .is_some_and(HistoryPaging::has_older);
        let step = index.jump_step(ordinal, has_older);
        if let Some(paging) = &mut self.history_paging {
            paging.rail_jump = (step == JumpStep::LoadOlder).then_some(ordinal);
        }
        match step {
            JumpStep::Scroll(row) => self.scroll_to_user_turn(row, cx),
            JumpStep::LoadOlder => self.request_older_history(),
            JumpStep::Abandon => {}
        }
    }

    /// Resume a rail jump after older history was prepended.
    pub(super) fn continue_rail_jump(&mut self, cx: &mut Context<Self>) {
        if let Some(ordinal) = self
            .history_paging
            .as_ref()
            .and_then(|paging| paging.rail_jump)
        {
            self.jump_to_rail_turn(ordinal, cx);
        }
    }
}
