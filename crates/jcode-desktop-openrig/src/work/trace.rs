//! Read an instance on the same Core that supplied its Work row.
//! No writer token, packet bodies, free-form closure evidence or client-supplied URL.
use super::{DateTime, Deserialize, Utc, Work, Workflow, fetch_host_work, read_hosts, section_get};
use crate::{HostTarget, sections::host_target};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Health {
    self_host_id: String,
}

fn identity(target: &HostTarget) -> Result<String, String> {
    let id = section_get::<Health>(target, "/healthz")?.self_host_id;
    if id.is_empty() || id.trim() != id || id.len() > 256 || id.chars().any(char::is_control) {
        return Err("Invalid Core host identity".into());
    }
    Ok(id)
}

#[derive(Clone, PartialEq, Eq)]
pub struct Origin {
    pub target: HostTarget,
    pub id: String,
}

/// A missing identity suppresses Trace links on one host without dropping its ordinary Work rows.
pub fn catalog(base: &str) -> (Work, Vec<Origin>) {
    let (pairs, discovery_issue) = read_hosts(base, |target| {
        let before = identity(target).ok();
        let work = fetch_host_work(target);
        let origin = before
            .filter(|id| identity(target).as_ref().ok() == Some(id))
            .map(|id| Origin {
                target: target.clone(),
                id,
            });
        (work, origin)
    });
    let (hosts, origins): (Vec<_>, Vec<_>) = pairs.into_iter().unzip();
    (
        Work {
            hosts,
            discovery_issue,
        },
        origins.into_iter().flatten().collect(),
    )
}

pub fn instance_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 256
        && !matches!(id, "." | "..")
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

impl Origin {
    /// A seat-specific HUD should not read the Work catalogs of unrelated peers.
    pub fn one_host(base: &str, alias: &str, id: &str) -> Result<(Work, Origin), String> {
        let origin = Origin {
            target: host_target(base, alias)?,
            id: id.to_owned(),
        };
        origin.verify(base)?;
        let host = fetch_host_work(&origin.target);
        origin.verify(base)?;
        Ok((
            Work {
                hosts: vec![host],
                discovery_issue: None,
            },
            origin,
        ))
    }

    fn verify(&self, base: &str) -> Result<(), String> {
        if host_target(base, self.target.alias())? != self.target
            || identity(&self.target)? != self.id
        {
            return Err("Core host changed. Reopen Work.".into());
        }
        Ok(())
    }

    /// A Core without trace history may still expose authoritative current
    /// packet bindings and failure occurrences. Never retry denied reads.
    fn inspect(&self, id: &str) -> Result<Snapshot, String> {
        let path = format!("/api/workflow/{id}");
        match section_get::<Inspection>(&self.target, &path) {
            Ok(detail) => Ok(Snapshot {
                instance: detail.instance,
                frontier: detail.frontier_packets,
                failures: detail.failure_occurrences,
                unknowns: detail.unknowns,
                trail: vec![],
                trail_completeness: None,
                execution_history: None,
                queue_window: vec![],
            }),
            Err(e) if e == "HTTP 404" || e == "HTTP 405" => {
                let mut rows = super::workflow_list(&self.target)?
                    .items
                    .into_iter()
                    .filter(|row| row.instance_id == id);
                let workflow = rows
                    .next()
                    .filter(|_| rows.next().is_none())
                    .ok_or("Workflow no longer available")?;
                Ok(Snapshot::index(workflow))
            }
            Err(e) => Err(e),
        }
    }

    pub fn trace(&self, base: &str, instance: &str) -> Result<Snapshot, String> {
        if !instance_id(instance) {
            return Err("Invalid workflow instance ID".into());
        }
        self.verify(base)?;
        let route = format!("/api/workflow/{instance}/trace?full=true&executions=1");
        let mut data = match section_get::<Snapshot>(&self.target, &route) {
            Ok(data) => data,
            Err(e) if e == "HTTP 404" || e == "HTTP 405" => self.inspect(instance)?,
            Err(e) => return Err(e),
        };
        if data.instance.workflow.instance_id != instance {
            return Err("Core returned a different workflow instance".into());
        }
        if data.execution_history.is_none() {
            // The list ties queuedAt to a concrete packet, never to an actor.
            // It cannot establish a claim time or execution identity.
            if let Ok(rows) = super::queue(&self.target) {
                for item in rows.items {
                    data.queue_window.push(Packet {
                        packet_id: item.qitem_id,
                        source_session: item.source_session,
                        destination_session: item.destination_session,
                        queued_at: item.ts_created,
                        claimed_at: None,
                        reply_to: None,
                    });
                }
            }
        }
        self.verify(base)?;
        Ok(data)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Inspection {
    #[serde(flatten)]
    instance: Instance,
    #[serde(default)]
    frontier_packets: Vec<Frontier>,
    #[serde(default)]
    failure_occurrences: Vec<Failure>,
    #[serde(default)]
    unknowns: Vec<serde::de::IgnoredAny>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub instance: Instance,
    #[serde(default)]
    pub trail: Vec<Closure>,
    pub trail_completeness: Option<String>,
    #[serde(default)]
    pub frontier: Vec<Frontier>,
    #[serde(default)]
    pub failures: Vec<Failure>,
    #[serde(default)]
    pub unknowns: Vec<serde::de::IgnoredAny>,
    #[serde(default, deserialize_with = "history")]
    pub execution_history: Option<History>,
    #[serde(skip)]
    pub queue_window: Vec<Packet>,
}

impl Snapshot {
    fn index(workflow: Workflow) -> Self {
        Self {
            instance: Instance {
                workflow,
                bound_rig: None,
                started_spec: None,
                version: None,
            },
            trail: vec![],
            trail_completeness: None,
            frontier: vec![],
            failures: vec![],
            unknowns: vec![],
            execution_history: None,
            queue_window: vec![],
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Instance {
    #[serde(flatten)]
    pub workflow: Workflow,
    pub bound_rig: Option<String>,
    pub version: Option<u64>,
    pub started_spec: Option<Started>,
}

#[derive(Deserialize)]
pub struct Started {
    pub spec: Spec,
}

#[derive(Deserialize)]
pub struct Spec {
    pub steps: Vec<Step>,
}

#[derive(Deserialize)]
pub struct Step {
    pub id: String,
    #[serde(default)]
    pub depends_on: Vec<String>,
}

#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Frontier {
    pub packet_id: String,
    pub step_id: Option<String>,
    pub owner_session: Option<String>,
    pub queue_state: Option<String>,
    pub blocked_on: Option<String>,
    #[serde(default)]
    pub depends_on: Vec<String>,
    pub gate: Option<serde::de::IgnoredAny>,
    pub waiting: Option<Waiting>,
}

#[derive(Deserialize, PartialEq)]
pub struct Waiting {
    pub owner: Option<String>,
    pub state: Option<String>,
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Closure {
    pub trail_id: String,
    pub instance_id: String,
    pub step_id: String,
    pub step_role: Option<String>,
    pub prior_qitem_id: String,
    pub next_qitem_id: Option<String>,
    pub closure_reason: String,
    pub actor_session: Option<String>,
    #[serde(default, deserialize_with = "super::timestamp")]
    pub closed_at: Option<DateTime<Utc>>,
    #[serde(default, deserialize_with = "next_packets", rename = "closureEvidence")]
    pub next_packets: Vec<String>,
}

// Arbitrary user evidence must never block decoding or become a session binding.
fn next_packets<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    #[derive(Deserialize)]
    struct Projection {
        next_qitem_ids: Vec<String>,
    }
    let value = serde_json::Value::deserialize(d)?;
    Ok(serde_json::from_value::<Projection>(value)
        .map(|p| p.next_qitem_ids)
        .unwrap_or_default())
}

#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Failure {
    pub occurrence_id: String,
    pub instance_id: String,
    pub step_id: String,
    pub failed_packet_id: String,
    pub redrive_packet_id: Option<String>,
    pub status: String,
    #[serde(default, deserialize_with = "super::timestamp")]
    pub failed_at: Option<DateTime<Utc>>,
}

// Only accept the typed, server-generated extension when the capability is exactly v1.
fn history<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<History>, D::Error> {
    let value = serde_json::Value::deserialize(d)?;
    Ok(serde_json::from_value::<History>(value)
        .ok()
        .filter(|v| v.version == 1))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct History {
    pub version: u64,
    pub packets: Vec<Packet>,
    pub actors: Vec<Actor>,
    #[serde(default)]
    pub transitions: Vec<Transition>,
    #[serde(default)]
    pub decisions: Vec<Decision>,
    #[serde(default)]
    pub truncated: bool,
}

#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Packet {
    pub packet_id: String,
    pub destination_session: Option<String>,
    pub source_session: Option<String>,
    pub reply_to: Option<String>,
    #[serde(default, deserialize_with = "super::timestamp")]
    pub queued_at: Option<DateTime<Utc>>,
    #[serde(default, deserialize_with = "super::timestamp")]
    pub claimed_at: Option<DateTime<Utc>>,
}

#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Actor {
    pub trail_id: String,
    pub packet_id: String,
    pub session: String,
    pub binding: crate::managed::Binding,
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Transition {
    pub transition_id: u64,
    pub packet_id: String,
    pub state: String,
    #[serde(default, deserialize_with = "super::timestamp")]
    pub ts: Option<DateTime<Utc>>,
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Decision {
    pub action_id: String,
    pub packet_id: String,
    pub actor_session: Option<String>,
    pub verb: String,
    #[serde(default, deserialize_with = "super::timestamp")]
    pub acted_at: Option<DateTime<Utc>>,
}
