//! Real owner prompt text for rail markers of history not paged in yet.
//! The daemon serves bounded text-only windows by ordinal; the transcript
//! pages themselves load only when a marker is clicked.
use super::*;
use jcode_desktop_model::rail_prompts::{RailPrompt, RailPromptRequest};

impl Panel {
    /// The prompt of owner turn `ordinal`, if known. Otherwise asks the
    /// daemon for its window (once) and returns `None`; the answer repaints.
    /// The rail's unloaded-marker card calls this.
    pub(super) fn unloaded_rail_prompt(&mut self, ordinal: usize) -> Option<&RailPrompt> {
        if self.rail_prompts.get(ordinal).is_none() {
            if let Some(request) = self.rail_prompts.want(ordinal) {
                self.send_rail_prompt_request(request);
            }
            return None;
        }
        self.rail_prompts.get(ordinal)
    }

    /// Fetch text for every marker below `unloaded` so hover never waits.
    pub(super) fn preload_rail_prompts(&mut self, unloaded: usize) {
        for request in self.rail_prompts.preload(unloaded) {
            self.send_rail_prompt_request(request);
        }
    }

    /// Ordinals may now name other turns (rewind or a fresh attach).
    pub(super) fn reset_rail_prompts(&mut self) {
        self.rail_prompts.reset();
    }

    fn send_rail_prompt_request(&self, request: RailPromptRequest) {
        self.bridge.send(Command::GetPromptPreviews {
            session_id: self.session_id.clone(),
            generation: request.generation,
            from: request.from,
            limit: request.limit,
        });
    }

    pub(crate) fn load_rail_prompts(
        &mut self,
        generation: u64,
        from: usize,
        result: Result<crate::harness::PromptPreviewPage, String>,
        cx: &mut Context<Self>,
    ) {
        if let Err(error) = &result {
            eprintln!("jcode desktop: prompt previews failed: {error}");
        }
        let result = result.map(|page| {
            let prompts = page
                .previews
                .into_iter()
                .map(|preview| {
                    let prompt = RailPrompt {
                        text: preview.text,
                        truncated: preview.truncated,
                        ask: preview.ask,
                    };
                    (preview.ordinal, prompt)
                })
                .collect();
            (page.total, prompts)
        });
        if self.rail_prompts.apply(generation, from, result) {
            self.preload_rail_prompts(0);
            cx.notify();
        }
    }
}

#[cfg(test)]
#[path = "panel_rail_prompts_tests.rs"]
mod tests;
