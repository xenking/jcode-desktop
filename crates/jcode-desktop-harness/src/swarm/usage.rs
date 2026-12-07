use jcode_sdk::{JcodeClient, UsageStatsQuery, WorkerMeta};
use std::collections::HashMap;

/// Routing and lifecycle still come from worker metadata. Historical token and
/// cost fields come only from the runtime that served the worker.
pub(crate) fn attach_usage(
    client: Option<&JcodeClient>,
    workers: &mut HashMap<String, WorkerMeta>,
) {
    for worker in workers.values_mut() {
        worker.input_tokens = None;
        worker.output_tokens = None;
        worker.cache_read_tokens = None;
        worker.cache_creation_tokens = None;
        worker.usage_stats = None;
    }
    let Some(client) = client.filter(|client| client.supports(jcode_sdk::USAGE_STATS_CAPABILITY))
    else {
        return;
    };
    let ids: Vec<_> = workers.keys().cloned().collect();
    for batch in ids.chunks(256) {
        match client.usage_stats(UsageStatsQuery {
            session_ids: batch.to_vec(),
            group_by_session: true,
            ..UsageStatsQuery::default()
        }) {
            Ok(stats) => {
                for row in stats.by_session {
                    if let Some(worker) = workers.get_mut(&row.session_id) {
                        worker.usage_stats = Some(row.totals);
                    }
                }
            }
            Err(error) => {
                log::debug!("jcode desktop: worker usage unavailable: {error}");
                break;
            }
        }
    }
}

/// `7.7M`, `319k`, `842`: short enough for a one-line worker row.
pub fn format_tokens(count: u64) -> String {
    match count {
        1_000_000.. => format!("{:.1}M", count as f64 / 1e6),
        10_000.. => format!("{}k", count / 1000),
        1_000.. => format!("{:.1}k", count as f64 / 1e3),
        _ => count.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_old_daemon_does_not_fall_back_to_reconstructed_usage() {
        let mut workers = HashMap::from([(
            "s".into(),
            WorkerMeta {
                model: Some("model".into()),
                input_tokens: Some(20),
                output_tokens: Some(5),
                cache_read_tokens: Some(10),
                cache_creation_tokens: Some(3),
                ..Default::default()
            },
        )]);
        attach_usage(None, &mut workers);
        let worker = &workers["s"];
        assert_eq!(worker.model.as_deref(), Some("model"));
        assert!(worker.input_tokens.is_none());
        assert!(worker.output_tokens.is_none());
        assert!(worker.cache_read_tokens.is_none());
        assert!(worker.cache_creation_tokens.is_none());
        assert!(worker.usage_stats.is_none());
    }
}
