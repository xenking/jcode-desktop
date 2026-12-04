use super::*;
use crate::harness::protocol::{Command, ContextBreakdownTarget, ContextInspection, Update};
use crate::harness::updates::{UpdateReceiver, update_channel};
use std::time::Instant;

fn next<T>(mut poll: impl FnMut() -> Option<T>) -> Option<T> {
    let deadline = Instant::now() + Duration::from_secs(8);
    while Instant::now() < deadline {
        if let Some(result) = poll() {
            return Some(result);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    None
}

fn updates<T>(inbox: &UpdateReceiver, mut select: impl FnMut(Update) -> Option<T>) -> Option<T> {
    next(|| {
        while let Ok(update) = inbox.try_recv() {
            if let Some(result) = select(update) {
                return Some(result);
            }
        }
        None
    })
}

fn percent(breakdown: Option<jcode_sdk::api::ContextBreakdown>) -> Option<u64> {
    let meter = breakdown?.meter?;
    let denominator = meter
        .compaction_threshold_tokens
        .or(meter.effective_budget_tokens)
        .or(meter.model_window_tokens)?;
    let occupied = meter.occupied_tokens?;
    (denominator > 0).then(|| (occupied * 100 + denominator / 2) / denominator)
}

#[test]
#[ignore = "needs scripts/check-paired-status.py and its isolated daemon"]
fn paired_status_matches_local() {
    let env = |name| std::env::var(name).unwrap_or_else(|_| panic!("{name} is required"));
    assert_eq!(env("JCODE_TEST_SESSION"), "1");
    let real_id = env("JCODE_PAIRED_PARITY_SESSION");
    let local = JcodeClient::connect(ConnectOptions {
        socket_path: Some(env("JCODE_PAIRED_PARITY_API").into()),
        ensure_runtime: false,
        ..Default::default()
    })
    .expect("private local bridge");
    local.attach_session(&real_id).expect("local attach");
    let local_account = local.get_runtime_info(&real_id).unwrap().account_label;
    let local_context = match local
        .request(jcode_sdk::ApiRequest::SessionContextBreakdown {
            session_id: Some(real_id.clone()),
            model: None,
            cwd: None,
            summary_only: true,
            include_snapcompact: false,
        })
        .unwrap()
        .event
    {
        ApiEvent::ContextBreakdown { breakdown } => percent(Some(breakdown)),
        event => panic!("local context reply was {event:?}"),
    };
    let mut local_workers = local
        .list_sessions()
        .unwrap()
        .into_iter()
        .filter(|session| session.parent_session_id.as_deref() == Some(real_id.as_str()))
        .filter_map(|session| session.agent_label)
        .collect::<Vec<_>>();
    local_workers.sort();

    crate::paired::with_home(|_| {
        crate::paired::enable_debug_loopback();
        let destination = crate::paired::Destination::with_id(
            "cd".repeat(16),
            &env("JCODE_PAIRED_PARITY_ENDPOINT"),
            "WORK",
            "/tmp",
        )
        .unwrap();
        crate::paired::set_test_token(&destination.id, &env("JCODE_PAIRED_PARITY_TOKEN"));
        crate::paired::write_all(std::slice::from_ref(&destination)).unwrap();
        let host = destination.host();
        let id = remote::remote_session_id(&host, &real_id);
        let (sender, inbox) = update_channel();
        let (commands, rx) = std::sync::mpsc::channel();
        let internal = commands.clone();
        let hub = std::thread::spawn(move || {
            run_with_transports(sender, rx, internal, transport::RemoteTransports::default());
        });
        commands
            .send(Command::Watch {
                session_id: id.clone(),
            })
            .unwrap();
        updates(&inbox, |update| {
            matches!(update, Update::SessionConnected { session_id } if session_id == id)
                .then_some(())
        })
        .expect("paired session did not attach");

        let (reply, context) = async_channel::bounded::<ContextInspection>(1);
        commands
            .send(Command::ReadContextBreakdown {
                target: ContextBreakdownTarget::SessionMeter(id.clone()),
                reply,
            })
            .unwrap();
        let remote_context =
            next(|| context.try_recv().ok()).and_then(|inspection| percent(inspection.breakdown));

        let mut remote_workers = None;
        let mut remote_account = None;
        updates(&inbox, |update| {
            if let Update::Event { event, .. } = update {
                match event {
                    ApiEvent::RuntimeInfo {
                        session_id,
                        account_label: Some(label),
                        ..
                    } if session_id == id => {
                        remote_account = Some(label);
                    }
                    ApiEvent::SwarmStatus {
                        session_id,
                        members,
                        ..
                    } if session_id == id => {
                        let mut labels = members
                            .into_iter()
                            .filter(|member| {
                                member.parent_session_id.as_deref() == Some(id.as_str())
                            })
                            .filter_map(|member| member.agent_label)
                            .collect::<Vec<_>>();
                        labels.sort();
                        remote_workers = Some(labels);
                    }
                    _ => {}
                }
            }
            (remote_workers.is_some() && remote_account.is_some()).then_some(())
        });
        commands.send(Command::Shutdown).unwrap();
        hub.join().unwrap();
        eprintln!(
            "local workers={local_workers:?} context={local_context:?}% account={local_account:?}"
        );
        eprintln!(
            "paired workers={remote_workers:?} context={remote_context:?}% account={remote_account:?}"
        );
        assert_eq!(local_workers, ["PARITY-WORKER-A", "PARITY-WORKER-B"]);
        assert_eq!(local_context, Some(41));
        assert_eq!(local_account.as_deref(), Some("parity-account"));
        assert_eq!(
            (remote_workers, remote_context, remote_account),
            (Some(local_workers), local_context, local_account)
        );
    });
}
