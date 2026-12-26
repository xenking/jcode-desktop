//! The model catalog and serving identity reported to a session panel.
use jcode_sdk::{ApiEvent, JcodeClient, RuntimeInfo};

use crate::harness::protocol::Update;
use crate::harness::updates::UpdateSender;

pub(super) fn runtime_info(client: &JcodeClient, real_id: &str) -> jcode_sdk::Result<RuntimeInfo> {
    let mut info = client.get_runtime_info(real_id)?;
    fill_missing_routes(client, &mut info)?;
    Ok(info)
}

fn fill_missing_routes(client: &JcodeClient, info: &mut RuntimeInfo) -> jcode_sdk::Result<()> {
    if info.routes.is_empty() {
        info.routes = client.list_draft_models()?.1;
    }
    Ok(())
}

/// Ask the runtime for this session's identity and model list and hand it to
/// the panel. A failed request is reported, not swallowed: an empty model
/// picker with no explanation is indistinguishable from "no accounts".
///
/// A runtime can answer with identity but no routes: its catalog was too big
/// for the live push and arrived stripped of them. Its default catalog is the
/// same list, so ask for that rather than call the machine empty.
pub(super) fn publish_runtime_info(
    client: &JcodeClient,
    real_id: &str,
    session_id: &str,
    updates: &UpdateSender,
) {
    let report_catalog_failure = |reason| {
        let _ = updates.send(Update::ModelCatalogFailed {
            session_id: session_id.to_owned(),
            reason,
        });
    };
    let mut info = match client.get_runtime_info(real_id) {
        Ok(info) => info,
        Err(error) => return report_catalog_failure(error.to_string()),
    };
    let catalog_error = fill_missing_routes(client, &mut info)
        .err()
        .map(|error| error.to_string())
        .or_else(|| {
            info.routes
                .is_empty()
                .then(|| "the runtime returned no model routes".into())
        });
    let _ = updates.send(Update::Event {
        session_id: session_id.to_owned(),
        event: ApiEvent::RuntimeInfo {
            speed_mode: info.speed_mode,
            speed_options: info.speed_options,
            session_id: session_id.to_owned(),
            provider: info.provider,
            model: info.model,
            routes: info.routes,
            reasoning_effort: info.reasoning_effort,
            auth_method: info.auth_method,
            account_label: info.account_label,
            account_masked_email: info.account_masked_email,
        },
    });
    if let Some(reason) = catalog_error {
        report_catalog_failure(reason);
    }
}

pub(in crate::harness) fn saved_session_identity(
    home: &std::path::Path,
    real_id: &str,
    session_id: &str,
) -> Option<Update> {
    let meta = jcode_sdk::worker_meta(home, real_id)?;
    if meta.model.is_none() && meta.effort.is_none() {
        return None;
    }
    Some(Update::Event {
        session_id: session_id.to_owned(),
        event: ApiEvent::ModelInfo {
            session_id: session_id.to_owned(),
            provider: meta.provider,
            model: meta.model,
            reasoning_effort: meta.effort,
            auth_method: None,
            account_label: None,
            account_masked_email: None,
        },
    })
}
