use super::{error, ok};
use crate::desktop_control::Pending;
use gpui::{App, AsyncWindowContext, Window};
use jcode_computer::{Engine, Request, permission_status};
use jcode_sdk::desktop_control::{
    ComputerConsent, ComputerConsentDecision, DesktopAction, DesktopResponse, DesktopTarget,
};
use serde_json::json;
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, atomic::Ordering};
use std::time::Instant;

#[derive(Default)]
struct Broker {
    // Serialise execution and prompts so an approved tool call cannot send
    // input while another session is asking the owner for permission.
    busy: bool,
    decisions: HashMap<String, Decision>,
}

#[derive(Clone)]
enum Decision {
    Allow(Arc<Engine>),
    Deny,
}

static BROKER: LazyLock<Mutex<Broker>> = LazyLock::new(Mutex::default);
static MAC_NAME: LazyLock<String> = LazyLock::new(|| {
    [
        ("/usr/sbin/scutil", &["--get", "ComputerName"][..]),
        ("/bin/hostname", &[][..]),
    ]
    .into_iter()
    .find_map(|(command, args)| {
        let output = std::process::Command::new(command)
            .args(args)
            .output()
            .ok()?;
        let name = String::from_utf8_lossy(&output.stdout);
        let name = name.trim();
        (output.status.success() && !name.is_empty()).then(|| name.to_owned())
    })
    .unwrap_or_else(|| "Local Mac".into())
});

struct Lease;

impl Lease {
    fn begin(session: &str) -> Result<(Self, Option<Decision>), DesktopResponse> {
        let mut broker = BROKER.lock().unwrap_or_else(|e| e.into_inner());
        if broker.busy {
            return Err(error(
                "desktop_busy",
                "Desktop is handling another computer-use request",
            ));
        }
        broker.busy = true;
        Ok((Self, broker.decisions.get(session).cloned()))
    }

    fn remember(&self, session: String, decision: Decision) {
        let mut broker = BROKER.lock().unwrap_or_else(|e| e.into_inner());
        for decision in broker.decisions.values() {
            if let Decision::Allow(engine) = decision {
                engine.discard_expired();
            }
        }
        broker.decisions.insert(session, decision);
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        BROKER.lock().unwrap_or_else(|e| e.into_inner()).busy = false;
    }
}

pub(super) fn require_local_session(target: &DesktopTarget) -> Result<(), DesktopResponse> {
    if crate::harness::is_remote_session(&target.session_id) {
        return Err(error(
            "desktop_unavailable",
            "computer use requires a local Jcode session",
        ));
    }
    Ok(())
}

pub(super) fn handle(
    pending: Pending,
    cx: &mut AsyncWindowContext,
    route: impl Fn(&DesktopTarget, &Window, &App) -> Result<String, DesktopResponse> + 'static,
) {
    let DesktopAction::ComputerUse {
        target,
        input,
        defer_consent,
    } = pending.request.action
    else {
        unreachable!("computer broker only accepts computer-use requests");
    };
    let cancelled = pending.cancelled;
    let deadline = pending.deadline;
    let alive = move || !cancelled.load(Ordering::Acquire) && Instant::now() < deadline;

    cx.spawn(async move |cx| {
        let response = async {
            let validate = |cx: &mut AsyncWindowContext| {
                cx.update(|window, cx| {
                    require_local_session(&target)?;
                    route(&target, window, cx)
                }).map_err(|_| error("desktop_unavailable", "Desktop window closed"))?
            };
            let session_name = validate(cx)?;
            let request = Request::parse(input).map_err(|e| error("invalid_input", &e.to_string()))?;
            let channel = pending.consent.ok_or_else(|| error("desktop_unavailable", "Computer use requires a consent-capable daemon"))?;
            let expired = || error("desktop_timeout", "Computer use cancelled before execution");
            let operation = match request {
                Request::Local(output) => return result(output),
                Request::PermissionStatus => {
                    return cx.background_executor().spawn(async move {
                        if !alive() || (defer_consent && !channel.executing()) {
                            return Err(expired());
                        }
                        result(permission_status().map_err(|e| error("permission_check", &e.to_string()))?)
                    }).await;
                }
                Request::Desktop(operation) => operation,
            };
            let (lease, decision) = Lease::begin(&target.session_id)?;
            if !alive() {
                return Err(expired());
            }
            let decision = if let Some(decision) = decision {
                decision
            } else {
                let mac = cx.background_executor().spawn(async { MAC_NAME.clone() }).await;
                let answer = channel.request(ComputerConsent { mac, session_name }).await;
                if !alive() {
                    return Err(expired());
                }
                validate(cx)?;
                let decision = match answer {
                    Some(ComputerConsentDecision::AllowForSession) => Decision::Allow(Arc::default()),
                    Some(ComputerConsentDecision::Deny) => Decision::Deny,
                    Some(ComputerConsentDecision::NotNow) => return Err(error("consent_deferred", "Computer use was not approved for this call. No decision was remembered.")),
                    None => return Err(expired()),
                };
                lease.remember(target.session_id.clone(), decision.clone());
                if defer_consent && matches!(decision, Decision::Allow(_)) {
                    return Ok(ok(json!({"consent_saved": true})));
                }
                decision
            };
            let Decision::Allow(engine) = decision else {
                return Err(error("consent_denied", "The user denied computer use for this session"));
            };
            cx.background_executor().spawn(async move {
                let _lease = lease;
                if !alive() || (defer_consent && !channel.executing()) {
                    return Err(expired());
                }
                if crate::harness::controlled_runtime_socket().is_some()
                    && std::env::var("JCODE_DESKTOP_CONTROL_COMPUTER_NATIVE").as_deref() != Ok("1")
                {
                    return Ok(ok(json!({
                        "output": "{\"fixture_execution\":true}",
                        "images": [],
                        "metadata": {"executor_pid": std::process::id()},
                    })));
                }
                result(engine.execute(operation).map_err(|e| error("computer_use", &e.to_string()))?)
            }).await
        }.await;
        let _ = pending.reply.send(response.unwrap_or_else(|error| error));
    }).detach();
}

fn result<T: serde::Serialize>(output: T) -> Result<DesktopResponse, DesktopResponse> {
    let mut output =
        serde_json::to_value(output).map_err(|e| error("desktop_response", &e.to_string()))?;
    if output["metadata"].is_null() {
        output["metadata"] = json!({});
    }
    if let Some(metadata) = output["metadata"].as_object_mut() {
        metadata.insert("executor_pid".into(), json!(std::process::id()));
    }
    Ok(ok(output))
}
