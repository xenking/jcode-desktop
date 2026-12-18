//! Read-only conversation preview for a session on a paired machine.
//!
//! PeekSession reads stored messages without taking runtime ownership.

use jcode_sdk::{HistoryMessage, JcodeClient, RenderedImage};

use crate::harness::remote::SessionAddress;

pub type PairedPreview = (Vec<HistoryMessage>, Vec<RenderedImage>);

const UNAVAILABLE: &str = "Preview unavailable for this session. Resume to load its conversation.";

pub(in crate::harness) fn preview_paired_history(
    session_id: &str,
    connect: impl FnOnce(&str) -> jcode_sdk::Result<JcodeClient>,
) -> Result<PairedPreview, String> {
    let address = SessionAddress::parse(session_id).map_err(|_| UNAVAILABLE.to_owned())?;
    let host = address
        .host
        .filter(|host| crate::remote_targets::paired_id(host).is_some())
        .ok_or_else(|| UNAVAILABLE.to_owned())?;
    let client = connect(&host).map_err(|error| {
        let label = crate::paired::find(&host)
            .map(|destination| destination.label)
            .unwrap_or_else(|_| "this machine".into());
        crate::connect_failure::ConnectFailure::from_error(&error).summary(&label)
    })?;
    let messages = client
        .peek_session(&address.session_id, Some(12))
        .map_err(|_| UNAVAILABLE.to_owned())?;
    Ok((messages, Vec::new()))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use jcode_sdk::api::{ApiRequest, ClientFrame, ServerFrame, read_frame, write_frame};
    use jcode_sdk::{ApiEvent, ConnectOptions};
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixStream;
    use std::sync::mpsc::{Receiver, channel};
    use std::time::Duration;

    const MACHINE: &str = "0123456789abcdef0123456789abcdef";

    struct Transport(UnixStream);
    impl jcode_sdk::Transport for Transport {
        fn split(
            self: Box<Self>,
        ) -> jcode_sdk::Result<(Box<dyn BufRead + Send>, Box<dyn Write + Send>)> {
            let writer = self.0.try_clone().unwrap();
            Ok((Box::new(BufReader::new(self.0)), Box::new(writer)))
        }
    }

    fn message(role: &str, content: &str) -> HistoryMessage {
        HistoryMessage {
            id: None,
            attachments: Vec::new(),
            response_stats: None,
            timestamp_ms: None,
            tool: None,
            author: None,
            role: role.into(),
            content: content.into(),
            ask: None,
            memory: None,
        }
    }

    /// A paired daemon that has older history behind the cursor it returns.
    /// The receiver yields every non-handshake request and closes when the
    /// client disconnects.
    fn daemon(capabilities: Vec<String>) -> (JcodeClient, Receiver<ApiRequest>) {
        let (socket, server) = UnixStream::pair().unwrap();
        let mut reader = BufReader::new(server.try_clone().unwrap());
        let mut writer = server;
        let (seen, requests) = channel();
        std::thread::spawn(move || {
            while let Ok(frame) = read_frame::<_, ClientFrame>(&mut reader) {
                let event = match &frame.request {
                    ApiRequest::Hello { .. } => ApiEvent::HelloOk {
                        runtime_identity: None,
                        version: jcode_sdk::api::API_VERSION_MAJOR,
                        server: "paired-test".into(),
                        capabilities: capabilities.clone(),
                    },
                    ApiRequest::Ping => ApiEvent::Pong,
                    ApiRequest::PeekSession { session_id, .. } => ApiEvent::History {
                        session_id: session_id.clone(),
                        messages: vec![
                            message("user", "newest question"),
                            message("assistant", "newest answer"),
                        ],
                        images: Vec::new(),
                    },
                    _ => ApiEvent::Ok,
                };
                if !matches!(frame.request, ApiRequest::Hello { .. } | ApiRequest::Ping) {
                    let _ = seen.send(frame.request.clone());
                }
                if write_frame(&mut writer, &ServerFrame::reply(frame.id, event)).is_err() {
                    break;
                }
            }
        });
        let client = JcodeClient::connect_with(
            Box::new(Transport(socket)),
            ConnectOptions {
                ensure_runtime: false,
                request_timeout: Some(Duration::from_secs(2)),
                ..Default::default()
            },
        )
        .unwrap();
        (client, requests)
    }

    fn paired_id() -> String {
        crate::harness::remote::namespace(&format!("paired:{MACHINE}"), "same-id")
    }

    fn drain(requests: Receiver<ApiRequest>) -> Vec<ApiRequest> {
        let mut all = Vec::new();
        while let Ok(request) = requests.recv_timeout(Duration::from_secs(2)) {
            all.push(request);
        }
        all
    }

    #[test]
    fn reads_one_newest_page_without_attaching_or_following_the_cursor() {
        let (client, requests) = daemon(vec![]);
        let (messages, images) = preview_paired_history(&paired_id(), |host| {
            assert_eq!(host, format!("paired:{MACHINE}"));
            Ok(client)
        })
        .unwrap();
        assert!(images.is_empty());
        assert_eq!(
            messages
                .iter()
                .map(|m| (m.role.as_str(), m.content.as_str()))
                .collect::<Vec<_>>(),
            [("user", "newest question"), ("assistant", "newest answer")]
        );
        let seen = drain(requests);
        assert!(
            matches!(&seen[..], [ApiRequest::PeekSession { session_id, limit:Some(12) }]
                if session_id == "same-id"),
            "{seen:?}"
        );
    }

    #[test]
    fn only_paired_sessions_ever_connect() {
        for id in [
            "session_fox_1_abc",
            "ssh://desktop/same-id",
            "cloud://ai-core/same-id",
            "paired://broken/same-id",
        ] {
            let result = preview_paired_history(id, |_| panic!("{id} reached a transport"));
            assert_eq!(result.unwrap_err(), UNAVAILABLE, "{id}");
        }
    }

    #[test]
    fn an_unreachable_machine_is_named_without_its_id() {
        crate::paired::with_home(|_| {
            let error = preview_paired_history(&paired_id(), |_| {
                Err(jcode_sdk::Error::new(
                    jcode_sdk::ErrorKind::ConnectFailed,
                    "refused",
                ))
            })
            .unwrap_err();
            assert_eq!(error, "Can't connect to this machine. Try again.");
            assert!(!error.contains(MACHINE));
        });
    }
}
