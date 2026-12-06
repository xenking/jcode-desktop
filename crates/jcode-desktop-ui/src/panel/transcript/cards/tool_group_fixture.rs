use jcode_sdk::HistoryMessage;

/// History rows of the `operation-groups` fixture exactly as the bridge sent
/// them to Desktop in a live isolated session (scenarios standalone, cm1, cm3,
/// cm12, batch, spawn and reads of the memcards acceptance run), so the
/// fixture shows only what core really records for inner calls.
pub(in crate::panel) fn history() -> Vec<HistoryMessage> {
    serde_json::from_str(include_str!("fixtures/operation_groups.json"))
        .expect("operation groups fixture")
}

/// The fixture row of the call whose id starts with `prefix`.
#[cfg(test)]
pub(in crate::panel) fn row(prefix: &str) -> HistoryMessage {
    history()
        .into_iter()
        .find(|message| {
            message
                .tool
                .as_ref()
                .is_some_and(|tool| tool.id.starts_with(prefix))
        })
        .expect("fixture row")
}
