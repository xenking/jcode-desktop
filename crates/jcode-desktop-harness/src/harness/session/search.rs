//! Global session search: one request per debounced keystroke.
//!
//! Search runs on its own short-lived connections rather than on the panel
//! connections. A query is a read of each daemon's index: it needs no
//! attachment, and a slow first query (a cold backfill over every stored
//! session) must not stall the turn traffic of a session the user is watching.
//!
//! Only selected devices receive the query. Namespace remote hits so
//! sessions with the same id on two devices open on the right machine.

use crate::harness::local_runtime::connect;
use crate::harness::protocol::Update;
use crate::harness::remote::remote_session_id;
use crate::harness::updates::UpdateSender;

use std::sync::Arc;
use std::time::Duration;

/// The daemon sections result cap. Titles and messages are each capped at this,
/// which is more than one screen of rows but keeps a common word from
/// materialising tens of thousands of hits in the UI thread.
pub const SEARCH_LIMIT: u32 = 50;

/// How long a slow machine may hold back the answer of the others.
const SEARCH_DEADLINE: Duration = Duration::from_secs(4);

type SearchResult = Result<jcode_sdk::SessionSearchResults, String>;
/// Search one source: `None` is this machine, `Some` a paired host.
type Searcher = Arc<dyn Fn(Option<&str>, &str) -> SearchResult + Send + Sync>;

/// Issue a search on a background thread.
///
/// `generation` lets the UI drop an answer for a query the user has already
/// typed past: results arrive out of order because they are separate threads,
/// and the newest query is the only one worth showing.
pub(crate) fn spawn_search(
    updates: UpdateSender,
    query: String,
    generation: u64,
    sources: Vec<Option<String>>,
    remote: super::super::remote::transport::RemoteTransports,
) {
    let searcher: Searcher = Arc::new(move |host, query| {
        let client = match host {
            None => connect("search"),
            Some(host) => remote.connect(host),
        };
        client
            .and_then(|client| client.search_sessions(query, Some(SEARCH_LIMIT)))
            .map_err(|error| error.to_string())
    });
    // Generations belong to the requesting picker. Searches in other
    // windows or a reopened picker must never suppress its reply.
    let on_error = updates.clone();
    let failed_query = query.clone();
    if let Err(error) = std::thread::Builder::new()
        .name("jcode-bridge-search".into())
        .spawn(move || {
            let started = std::time::Instant::now();
            let result = search_sources(&query, &sources, &searcher, SEARCH_DEADLINE);
            let _ = updates.send(Update::SessionSearch {
                query,
                generation,
                result,
                elapsed_ms: started.elapsed().as_secs_f64() * 1_000.0,
            });
        })
    {
        let _ = on_error.send(Update::SessionSearch {
            query: failed_query,
            generation,
            result: Err(error.to_string()),
            elapsed_ms: 0.,
        });
    }
}

/// Apply one deadline to the whole fan-out, including the local daemon.
fn search_sources(
    query: &str,
    sources: &[Option<String>],
    searcher: &Searcher,
    deadline: Duration,
) -> SearchResult {
    let until = std::time::Instant::now() + deadline;
    let (tx, rx) = std::sync::mpsc::channel();
    for (index, host) in sources.iter().cloned().enumerate() {
        let (tx, query, searcher) = (tx.clone(), query.to_owned(), Arc::clone(searcher));
        let _ = std::thread::Builder::new()
            .name("jcode-bridge-search-device".into())
            .spawn(move || {
                let result = searcher(host.as_deref(), &query);
                let _ = tx.send((index, result));
            });
    }
    drop(tx);
    let mut answers = Vec::new();
    while let Ok(answer) =
        rx.recv_timeout(until.saturating_duration_since(std::time::Instant::now()))
    {
        answers.push(answer);
    }
    answers.sort_by_key(|(index, _)| *index);
    let mut merged: Option<jcode_sdk::SessionSearchResults> = None;
    let mut first_error = None;
    for (index, result) in answers {
        let host = &sources[index];
        let mut results = match result {
            Ok(results) => results,
            Err(error) => {
                first_error.get_or_insert(error);
                continue;
            }
        };
        if let Some(host) = host {
            for hit in results.titles.iter_mut().chain(results.messages.iter_mut()) {
                hit.session_id = remote_session_id(host, &hit.session_id);
            }
        }
        match &mut merged {
            None => {
                results.query = query.to_owned();
                merged = Some(results);
            }
            Some(all) => {
                all.titles.extend(results.titles);
                all.messages.extend(results.messages);
                all.indexed_sessions += results.indexed_sessions;
                all.truncated |= results.truncated;
            }
        }
    }
    merged.ok_or_else(|| first_error.unwrap_or_else(|| "search timed out. Try again".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(id: &str) -> jcode_sdk::SessionSearchHit {
        jcode_sdk::SessionSearchHit {
            session_id: id.into(),
            title: "t".into(),
            role: jcode_sdk::SessionSearchRole::Title,
            model: None,
            snippet: "deploy".into(),
            highlights: Vec::new(),
            timestamp_ms: 0,
            message_id: None,
        }
    }

    fn results(ids: &[&str]) -> jcode_sdk::SessionSearchResults {
        jcode_sdk::SessionSearchResults {
            query: "deploy".into(),
            titles: ids.iter().map(|id| hit(id)).collect(),
            messages: Vec::new(),
            indexed_sessions: ids.len() as u64,
            truncated: false,
        }
    }

    const WORK: &str = "paired:0123456789abcdef0123456789abcdef";
    const HOME: &str = "paired:fedcba9876543210fedcba9876543210";

    #[test]
    fn duplicate_ids_stay_on_their_own_machines() {
        let searcher: Searcher = Arc::new(|host, _| match host {
            None => Ok(results(&["session_same"])),
            Some(WORK) => Ok(results(&["session_same"])),
            Some(_) => Err("offline".into()),
        });
        let merged = search_sources(
            "deploy",
            &[None, Some(HOME.into()), Some(WORK.into())],
            &searcher,
            Duration::from_secs(5),
        )
        .unwrap();
        let ids: Vec<_> = merged.titles.iter().map(|h| h.session_id.clone()).collect();
        assert_eq!(
            ids,
            vec![
                "session_same".to_owned(),
                remote_session_id(WORK, "session_same")
            ]
        );
        assert_eq!(
            crate::harness::remote_host(&ids[1]).as_deref(),
            Some(WORK),
            "the remote hit routes to its machine"
        );
        assert_eq!(merged.indexed_sessions, 2);
    }

    #[test]
    fn a_failing_local_daemon_still_shows_remote_hits() {
        let searcher: Searcher = Arc::new(|host, _| match host {
            None => Err("local down".into()),
            Some(_) => Ok(results(&["session_r"])),
        });
        let merged = search_sources(
            "deploy",
            &[None, Some(WORK.into())],
            &searcher,
            Duration::from_secs(5),
        )
        .unwrap();
        assert_eq!(merged.titles.len(), 1);
        let none: Searcher = Arc::new(|_, _| Err("down".into()));
        assert_eq!(
            search_sources(
                "deploy",
                &[None, Some(WORK.into())],
                &none,
                Duration::from_secs(5)
            )
            .unwrap_err(),
            "down"
        );
    }

    #[test]
    fn a_hung_machine_does_not_hold_back_the_others() {
        let searcher: Searcher = Arc::new(|host, _| {
            if host.is_some() {
                std::thread::sleep(Duration::from_secs(3));
            }
            Ok(results(&["session_local"]))
        });
        let started = std::time::Instant::now();
        let merged = search_sources(
            "deploy",
            &[None, Some(WORK.into())],
            &searcher,
            Duration::from_millis(100),
        )
        .unwrap();
        assert!(started.elapsed() < Duration::from_secs(2));
        assert_eq!(merged.titles.len(), 1);
    }

    #[test]
    fn remote_only_search_does_not_send_the_query_locally() {
        let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = calls.clone();
        let searcher: Searcher = Arc::new(move |host, _| {
            seen.lock().unwrap().push(host.map(str::to_owned));
            Ok(results(&["s"]))
        });
        let answer = search_sources(
            "youtube",
            &[Some(WORK.into())],
            &searcher,
            Duration::from_secs(3),
        )
        .unwrap();
        assert_eq!(*calls.lock().unwrap(), [Some(WORK.to_owned())]);
        assert_eq!(answer.titles[0].session_id, remote_session_id(WORK, "s"));
    }

    #[test]
    fn slow_local_search_returns_remote_hits_or_a_timeout() {
        let searcher: Searcher = Arc::new(|host, _| {
            if host.is_none() {
                std::thread::sleep(Duration::from_secs(2));
            }
            Ok(results(&["s"]))
        });
        let deadline = Duration::from_millis(100);
        let answer =
            search_sources("youtube", &[None, Some(WORK.into())], &searcher, deadline).unwrap();
        assert_eq!(answer.titles.len(), 1);
        assert_eq!(answer.titles[0].session_id, remote_session_id(WORK, "s"));
        assert!(search_sources("youtube", &[None], &searcher, deadline).is_err());
    }
}
