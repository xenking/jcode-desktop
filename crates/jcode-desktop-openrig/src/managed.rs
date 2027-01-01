//! Typed Core operations for managed Jcode seats. Keep bearer and binding in Rust.
use crate::{HostTarget, encode, request_typed, sections::section_get};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
pub struct Message {
    pub role: String,
    pub text: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Conversation {
    pub state: String,
    pub model: Option<String>,
    pub endpoint: Option<String>,
    pub messages: Vec<Message>,
    machine: Option<String>,
    attachment_binding: Option<String>,
    binding: String,
    can_send: bool,
    #[serde(default)]
    can_attach: bool,
    pub why: Option<String>,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Recipient {
    target: HostTarget,
    path: String,
    binding: String,
    endpoint: Option<String>,
    attachment_binding: Option<String>,
    can_attach: bool,
}

fn valid_binding(key: &str) -> bool {
    key.len() == 64
        && key
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

fn route(machine: &str, seat: &str) -> Result<String, String> {
    let valid = |id: &str| {
        !id.is_empty()
            && id.len() <= 120
            && id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
            && !matches!(id, "." | "..")
    };
    if !valid(machine)
        || !seat
            .split_once('@')
            .is_some_and(|(a, b)| valid(a) && valid(b))
    {
        return Err("Invalid machine or seat".into());
    }
    let prefix = if machine == "local" {
        String::new()
    } else {
        format!("paired/{}/", encode(machine))
    };
    Ok(format!("/api/jcode-conversations/{prefix}{}", encode(seat)))
}

pub fn conversation(
    base: &str,
    machine: &str,
    seat: &str,
) -> Result<(Conversation, Option<Recipient>), String> {
    let target = HostTarget::primary(base, "local");
    let path = route(machine, seat)?;
    let mut conversation: Conversation = section_get(&target, &path)?;
    if conversation
        .machine
        .as_deref()
        .is_some_and(|id| id != machine)
    {
        return Err("The selected machine changed. Reopen the conversation.".into());
    }
    let visible = matches!(
        conversation.state.as_str(),
        "working" | "idle" | "needs_input" | "waiting" | "blocked"
    );
    if !visible {
        conversation.messages.clear();
    }
    let recipient = (matches!(conversation.state.as_str(), "working" | "idle")
        && conversation.can_send
        && valid_binding(&conversation.binding))
    .then(|| Recipient {
        can_attach: conversation.can_attach
            && target.is_local_machine()
            && conversation.endpoint.as_ref().is_none_or(|name| {
                !name.trim().is_empty() && name.len() <= 256 && !name.chars().any(char::is_control)
            })
            && (machine == "local"
                || (conversation.machine.as_deref() == Some(machine)
                    && conversation
                        .attachment_binding
                        .as_deref()
                        .is_some_and(valid_binding))),
        endpoint: conversation.endpoint.clone(),
        attachment_binding: (machine != "local")
            .then(|| conversation.attachment_binding.clone())
            .flatten(),
        target,
        path,
        binding: conversation.binding.clone(),
    });
    Ok((conversation, recipient))
}

impl Recipient {
    pub fn can_attach(&self) -> bool {
        self.can_attach
    }

    pub fn send(self, text: &str) -> Result<(), String> {
        self.send_with_files(text, Vec::new())
    }

    pub fn send_with_files(self, text: &str, files: Vec<Value>) -> Result<(), String> {
        if text.trim().is_empty()
            || text.trim() == "/abort"
            || text.contains('\0')
            || text.encode_utf16().count() > 4000
        {
            return Err("Enter a message up to 4,000 characters, without seat commands.".into());
        }
        let count = files.len();
        let mut path = self.path;
        let mut body = json!({"text":text,"binding":self.binding});
        if count > 0 {
            if !self.can_attach {
                return Err("This seat cannot receive attachments.".into());
            }
            path.push_str("/with-files");
            body["files"] = Value::Array(files);
            if let Some(endpoint) = self.endpoint {
                body["endpoint"] = Value::String(endpoint);
            }
            if let Some(proof) = self.attachment_binding {
                body["attachmentBinding"] = Value::String(proof);
            }
        }
        // File uploads include paired seat verification and up to 90s for the relay.
        let timeout = if count > 0 { 110 } else { 20 };
        let reply =
            request_typed(&self.target, &path, Some(body), false, timeout).map_err(|e| {
                if e.status == Some(409) {
                    "Seat changed or refused the prompt. Reopen the conversation.".to_owned()
                } else if count > 0 {
                    "Delivery unconfirmed. Check the conversation.".to_owned()
                } else {
                    e.error
                }
            })?;
        if reply["delivered"] == true
            && reply["unknown"] != true
            && reply["ok"] != false
            && (count == 0 || reply["files"] == count)
        {
            Ok(())
        } else {
            Err("Delivery is unconfirmed. Check the conversation before sending again.".into())
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct ModelChoice {
    target: HostTarget,
    node: String,
    pub saved: Option<String>,
}

pub fn model_choice(target: &HostTarget, node: &str) -> Result<ModelChoice, String> {
    if node.is_empty() || matches!(node, "." | "..") || node.chars().any(char::is_control) {
        return Err("Invalid seat".into());
    }
    let reply: Value = section_get(
        target,
        &format!("/api/seat/model-catalog/node/{}", encode(node)),
    )?;
    if reply["ok"] != true
        || reply["seat"]["nodeId"] != node
        || reply["runtime"] != "jcode"
        || !reply["saved"].is_object()
    {
        return Err("This seat has no supported model settings.".into());
    }
    Ok(ModelChoice {
        target: target.clone(),
        node: node.into(),
        saved: reply["saved"]["model"].as_str().map(str::to_owned),
    })
}

impl ModelChoice {
    pub fn set(self, model: &str) -> Result<&'static str, String> {
        let model = model.trim();
        if model.is_empty() || model.len() > 512 || model.chars().any(char::is_control) {
            return Err("Enter a valid model ID.".into());
        }
        let reply = request_typed(
            &self.target,
            &format!("/api/seat/set-model/node/{}", encode(&self.node)),
            Some(json!({"model":model,"reason":"User requested model change in Astra"})),
            false,
            20,
        )
        .map_err(|e| e.error)?;
        if reply["ok"] != true || reply["seat"]["nodeId"] != self.node || reply["to"] != model {
            return Err("Model change was not confirmed.".into());
        }
        match reply["applied"].as_str() {
            Some("now") => Ok("Core confirmed the running model and saved setting."),
            Some("next_launch") => Ok("Saved for next launch. The running model may differ."),
            // Some daemons acknowledge only the stored setting. Verify it again,
            // without inferring the runtime model or retrying the write.
            None if reply.get("applied").is_none() && reply["changed"].is_boolean() => {
                let saved = model_choice(&self.target, &self.node)?.saved;
                if saved.as_deref() != Some(model) {
                    return Err("Could not verify the saved model.".into());
                }
                Ok("Verified the saved model. Check the running model separately.")
            }
            _ => Err("Core did not report when this setting takes effect.".into()),
        }
    }
}

#[derive(Deserialize, Clone, PartialEq, Eq)]
#[serde(transparent)]
pub struct Binding(String);

impl std::fmt::Debug for Binding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[binding]")
    }
}

impl Conversation {
    pub fn matches(&self, binding: &Binding) -> bool {
        self.binding == binding.0
    }
}

#[derive(Deserialize)]
struct Presence {
    seat: String,
    state: String,
    endpoint: Option<String>,
    model: Option<String>,
    binding: Binding,
}

#[derive(Deserialize)]
struct Summary {
    seats: Vec<Presence>,
}

/// The node inventory may omit a separate executor. Read presence without fetching messages.
pub fn resolve_executors(fleet: &mut crate::fleet::Fleet) {
    for host in &mut fleet.hosts {
        let mut seats = host
            .rigs
            .iter_mut()
            .flatten()
            .flat_map(|r| r.pods.iter_mut().flatten())
            .flat_map(|p| p.seats.iter_mut())
            .filter(|s| {
                s.jcode_session_id.is_some() && s.session_status.as_deref() == Some("running")
            })
            .peekable();
        if seats.peek().is_none() {
            continue;
        }
        let summary = section_get::<Summary>(&host.target, "/api/jcode-conversations");
        for seat in seats {
            let Ok(model) = &summary else {
                seat.route_error = Some("Core did not verify the execution route.");
                continue;
            };
            let mut found = model
                .seats
                .iter()
                .filter(|p| Some(&p.seat) == seat.canonical_session_name.as_ref());
            let Some(entry) = found.next().filter(|_| found.next().is_none()) else {
                seat.route_error = Some("Missing or ambiguous execution route.");
                continue;
            };
            if !matches!(entry.state.as_str(), "working" | "waiting" | "idle")
                || entry.binding.0.len() != 64
                || !entry.binding.0.bytes().all(|b| b.is_ascii_hexdigit())
                || seat.jcode_endpoint.is_some() && seat.jcode_endpoint != entry.endpoint
            {
                seat.route_error = Some("Detached or changed conversation.");
                continue;
            }
            seat.jcode_endpoint = entry.endpoint.clone();
            seat.running_model = entry.model.clone();
            seat.binding = Some(entry.binding.clone());
        }
    }
}
