use chrono::{DateTime, Utc};
use serde::Deserialize;

use crate::{
    attention::{Action, HumanVerb, Kind, Question, SeatReasonClass},
    encode,
    fleet::{Fleet, Host, HostTarget, Rig, Seat},
    get_target,
    sections::section_get,
    util::timestamp,
    waits::{HeldMessage, ParkedSeat, Wait, Waits},
};

const ROUTE: &str = "/api/queue/list?attention=1";

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ItemId {
    Queue {
        host: String,
        item: String,
    },
    Seat {
        host: String,
        rig: String,
        node: String,
    },
    Parked {
        host: String,
        rig: String,
        node: String,
    },
    HeldMessage {
        host: String,
        rig: String,
        node: String,
        message: String,
    },
}

impl ItemId {
    pub fn host_id(&self) -> &str {
        match self {
            Self::Queue { host, .. }
            | Self::Seat { host, .. }
            | Self::Parked { host, .. }
            | Self::HeldMessage { host, .. } => host,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Item {
    pub id: ItemId,
    kind: Kind,
    /// Whether this request is an ordinary unanswered human question.
    /// The UI still needs a single unambiguous question and a versioned offer.
    pub plain_question: bool,
    pub host: String,
    pub source: Option<String>,
    pub destination: Option<String>,
    pub title: Option<String>,
    pub body: Option<String>,
    pub created_at: Option<DateTime<Utc>>,
    pub updated_at: Option<DateTime<Utc>>,
    pub state: Option<String>,
    pub blocked_on: Option<String>,
    pub evidence: Option<String>,
    pub questions: Option<Vec<serde_json::Value>>,
    pub rig: Option<String>,
    pub seat: Option<String>,
    pub reason: Option<String>,
    pub reason_class: Option<SeatReasonClass>,
    pub session: Option<SessionLink>,
    actions: Vec<Action>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SessionLink {
    pub target: HostTarget,
    pub native_id: String,
}

impl Item {
    pub fn kind(&self) -> Kind {
        self.kind
    }
    pub fn actions(&self) -> &[Action] {
        &self.actions
    }

    fn locate(&mut self, host: &Host, rig: &Rig, seat: &Seat) {
        self.rig = Some(rig.name.clone());
        self.seat = seat
            .canonical_session_name
            .clone()
            .or_else(|| Some(seat.logical_id.clone()));
        self.session = seat.jcode_session_id.as_ref().map(|native_id| SessionLink {
            target: host.target.clone(),
            native_id: native_id.clone(),
        });
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct HostRead {
    pub host_id: String,
    pub status: String,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Inbox {
    pub hosts: Vec<HostRead>,
    pub items: Vec<Item>,
    pub issues: Vec<String>,
    pub(crate) waits_loaded: bool,
}

#[derive(Deserialize)]
struct Aggregate {
    hosts: Vec<HostRead>,
    items: Vec<QueueItem>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct QueueItem {
    #[serde(default)]
    host_id: String,
    qitem_id: String,
    source_session: Option<String>,
    destination_session: Option<String>,
    summary: Option<String>,
    body: Option<String>,
    ts_created: Option<String>,
    ts_updated: Option<String>,
    state: Option<String>,
    tier: Option<String>,
    blocked_on: Option<String>,
    evidence_ref: Option<String>,
    human_questions: Option<Vec<serde_json::Value>>,
    human_answers: Option<serde_json::Value>,
    tags: Option<Vec<String>>,
    human_intent: Option<String>,
    handed_off_from: Option<String>,
}

impl QueueItem {
    fn permission_origin(&self) -> Option<(&str, &str)> {
        let tags = self.tags.as_ref()?;
        if !tags.iter().any(|tag| tag == "runner-permission") {
            return None;
        }
        let value = |prefix| {
            tags.iter()
                .find_map(|tag| tag.strip_prefix(prefix).filter(|value| !value.is_empty()))
        };
        Some((value("permission-node:")?, value("permission-generation:")?))
    }

    /// The same row, read from `host_id`'s queue.
    fn on_host(mut self, host_id: &str) -> Self {
        self.host_id = host_id.into();
        self
    }

    fn has_identity(&self) -> bool {
        !self.qitem_id.trim().is_empty()
    }

    /// Whether one of the aggregate's reachable hosts served this row.
    fn is_served_by(&self, hosts: &[HostRead]) -> bool {
        hosts
            .iter()
            .any(|host| host.host_id == self.host_id && host.status == "ok")
    }

    /// A fetched row that is the open request `id`.
    fn is_open_request(&self, id: &str) -> bool {
        self.qitem_id == id
            && matches!(
                self.state.as_deref(),
                Some("pending" | "blocked" | "in-progress")
            )
    }

    fn has_questions(&self) -> bool {
        self.human_questions
            .as_ref()
            .is_some_and(|questions| !questions.is_empty())
    }

    /// The request this one was handed off from, if any.
    fn predecessor(&self) -> Option<String> {
        self.handed_off_from.clone()
    }

    /// Whether `self` is the earlier request `id` of the permission `origin`.
    fn precedes(&self, id: &str, origin: &(String, String)) -> bool {
        self.qitem_id == id && self.permission_origin() == Some((&origin.0, &origin.1))
    }

    /// Take the questions and asker from the request this one was handed off from.
    /// Returns that request's own predecessor.
    fn adopt_questions_of(&mut self, earlier: QueueItem) -> Option<String> {
        self.human_questions = earlier.human_questions;
        self.source_session = earlier.source_session;
        earlier.handed_off_from
    }

    fn into_item(self) -> Item {
        let is_permission = self.permission_origin().is_some();
        let plain_question = matches!(self.state.as_deref(), Some("pending" | "in-progress"))
            && matches!(self.human_intent.as_deref(), None | Some("decision"))
            && self.handed_off_from.is_none()
            && self
                .human_answers
                .as_ref()
                .is_none_or(|a| a.as_object().is_some_and(|m| m.is_empty()))
            && !self.tags.iter().flatten().any(|tag| {
                tag == "runner-permission"
                    || tag.starts_with("permission-node:")
                    || tag.starts_with("permission-generation:")
                    || tag.starts_with("context-repair:")
            });
        let questions: Vec<Question> = self
            .human_questions
            .iter()
            .flatten()
            .filter_map(|question| serde_json::from_value(question.clone()).ok())
            .collect();
        let mut actions = Vec::new();
        if matches!(
            self.state.as_deref(),
            Some("pending" | "in-progress" | "blocked")
        ) && self.human_intent.as_deref() != Some("update")
            && is_permission
            && let Some(question) = questions
                .iter()
                .find(|question| question.id == "permission")
        {
            actions.extend(
                question
                    .options
                    .iter()
                    .filter(|option| !option.id.is_empty() && !option.label.is_empty())
                    .cloned()
                    .map(|option| Action::decide(&self.qitem_id, option)),
            );
        }
        let seat = present(self.source_session.clone());
        let reason = present(self.blocked_on.clone());
        Item {
            plain_question,
            id: ItemId::Queue {
                host: self.host_id.clone(),
                item: self.qitem_id,
            },
            kind: match (self.tier.as_deref(), self.state.as_deref()) {
                _ if is_permission => Kind::Permission,
                (Some("human-gate"), _) => Kind::Approval,
                (_, Some("blocked")) => Kind::Held,
                _ => Kind::HumanTask,
            },
            host: self.host_id,
            source: present(self.source_session),
            destination: present(self.destination_session),
            title: present(self.summary),
            body: present(self.body),
            created_at: timestamp(self.ts_created.as_deref()),
            updated_at: timestamp(self.ts_updated.as_deref()),
            state: present(self.state),
            blocked_on: present(self.blocked_on),
            evidence: present(self.evidence_ref),
            questions: self
                .human_questions
                .filter(|questions| !questions.is_empty()),
            rig: None,
            seat,
            reason,
            reason_class: None,
            session: None,
            actions,
        }
    }
}

#[derive(Deserialize)]
struct FeedRead {
    items: Vec<FeedItem>,
    sources: Vec<FeedSource>,
}

#[derive(Deserialize)]
struct FeedSource {
    source: String,
    state: String,
    detail: String,
}

#[derive(Deserialize)]
struct FeedItem {
    id: String,
    answer: Option<FeedAnswer>,
    revision: Option<String>,
}

#[derive(Deserialize)]
struct FeedAnswer {
    verb: FeedVerb,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum FeedVerb {
    Approve,
    Resolve,
    Answer,
    #[serde(other)]
    Unknown,
}

fn present(value: Option<String>) -> Option<String> {
    value.filter(|s| !s.trim().is_empty())
}

impl Inbox {
    fn parse(value: serde_json::Value) -> Result<Self, String> {
        let Aggregate { hosts, items } =
            serde_json::from_value(value).map_err(|error| format!("{ROUTE}: {error}"))?;
        if !hosts.iter().any(|host| host.host_id == "local")
            || hosts
                .iter()
                .any(|host| host.host_id.trim().is_empty() || host.status.trim().is_empty())
            || items
                .iter()
                .any(|item| !item.has_identity() || !item.is_served_by(&hosts))
        {
            return Err(format!("{ROUTE}: invalid item or host identity"));
        }
        let issues = hosts
            .iter()
            .filter(|host| host.status != "ok")
            .map(|host| match &host.error {
                Some(error) if !error.trim().is_empty() => {
                    format!("{}: {} ({error})", host.host_id, host.status)
                }
                _ => format!("{}: {}", host.host_id, host.status),
            })
            .collect();
        let mut inbox = Self {
            hosts,
            items: items.into_iter().map(QueueItem::into_item).collect(),
            issues,
            waits_loaded: false,
        };
        inbox.sort();
        Ok(inbox)
    }

    pub(crate) fn sort(&mut self) {
        self.items
            .sort_by_key(|item| std::cmp::Reverse(item.updated_at.or(item.created_at)));
    }

    pub(crate) fn include_seat_attention(&mut self, fleet: &Fleet) {
        for host in &fleet.hosts {
            if !self
                .hosts
                .iter()
                .any(|read| read.host_id == host.queue_host_id())
            {
                self.issues.push(format!(
                    "{} · Queue: not included in the attention aggregate",
                    host.name
                ));
            }
        }
        self.locate_queue_items(fleet);
        if fleet.hosts.is_empty() {
            self.issues.push("Seat inventory unavailable".into());
        }
        for host in &fleet.hosts {
            let Some(rigs) = &host.rigs else {
                self.issues
                    .push(format!("Seat inventory unavailable on {}", host.name));
                continue;
            };
            for rig in rigs {
                let Some(pods) = &rig.pods else {
                    self.issues.push(format!(
                        "Seat inventory unavailable on {}/{}",
                        host.name, rig.name
                    ));
                    continue;
                };
                for seat in pods.iter().flat_map(|pod| &pod.seats) {
                    let Some(signal) = &seat.attention else {
                        continue;
                    };
                    let mut item = Item {
                        id: ItemId::Seat {
                            host: host.queue_host_id().to_owned(),
                            rig: rig.id.clone(),
                            node: seat.id.clone(),
                        },
                        kind: signal.kind,
                        plain_question: false,
                        host: host.name.clone(),
                        source: Some(seat.logical_id.clone()),
                        destination: None,
                        title: None,
                        body: signal.reason.clone(),
                        created_at: None,
                        updated_at: signal.observed_at,
                        state: seat.status.clone(),
                        blocked_on: None,
                        evidence: signal.evidence.clone(),
                        questions: None,
                        rig: None,
                        seat: None,
                        reason: signal.reason.clone(),
                        reason_class: Some(signal.class),
                        session: None,
                        actions: match (seat.canonical_session_name.as_deref(), signal.clear) {
                            (Some(session), Some(evidence)) => {
                                vec![Action::clear(session, evidence, signal.observed_at)]
                            }
                            _ => Vec::new(),
                        },
                    };
                    item.locate(host, rig, seat);
                    self.items.push(item);
                }
            }
        }
        self.sort();
    }

    pub(crate) fn locate_queue_items(&mut self, fleet: &Fleet) {
        for item in &mut self.items {
            let ItemId::Queue { host, .. } = &item.id else {
                continue;
            };
            let Some(host) = fleet
                .hosts
                .iter()
                .find(|entry| entry.queue_host_id() == host)
            else {
                continue;
            };
            if let Some((rig, seat)) = host.rigs.iter().flatten().find_map(|rig| {
                let mut seats = rig.pods.iter().flatten().flat_map(|pod| &pod.seats);
                seats
                    .find(|seat| {
                        seat.canonical_session_name.is_some()
                            && seat.canonical_session_name == item.source
                    })
                    .map(|seat| (rig, seat))
            }) {
                item.locate(host, rig, seat);
            }
        }
    }

    pub fn waits_loaded(&self) -> bool {
        self.waits_loaded
    }

    /// Add what the daemon reports as waiting, then put the whole queue back in order.
    pub(crate) fn include_waits(&mut self, found: Waits<'_>) {
        for wait in found.waits {
            match wait {
                Wait::Parked { host, rig, seat } => self.include_parked(host, rig, seat),
                Wait::Held {
                    host,
                    rig,
                    seat,
                    session,
                    message,
                } => self.include_held(host, rig, seat, session, message),
            }
        }
        self.issues.extend(found.issues);
        self.sort();
    }

    fn include_parked(&mut self, host: &Host, rig: &Rig, parked: ParkedSeat) {
        let updated_at = parked.since();
        let mut item = Item {
            id: ItemId::Parked {
                host: host.queue_host_id().to_owned(),
                rig: rig.id.clone(),
                node: parked.seat_node_id.clone(),
            },
            kind: Kind::Parked,
            plain_question: false,
            host: host.name.clone(),
            source: Some(parked.session_name.clone()),
            destination: None,
            title: None,
            body: Some(parked.reason.clone()),
            reason: Some(parked.reason),
            reason_class: None,
            created_at: None,
            updated_at,
            state: Some("parked".into()),
            blocked_on: None,
            evidence: None,
            questions: None,
            rig: Some(rig.name.clone()),
            seat: Some(parked.session_name),
            session: None,
            actions: Vec::new(),
        };
        if let Some(seat) = rig
            .pods
            .iter()
            .flatten()
            .flat_map(|pod| &pod.seats)
            .find(|seat| seat.id == parked.seat_node_id)
        {
            item.locate(host, rig, seat);
        }
        self.items.push(item);
    }

    fn include_held(
        &mut self,
        host: &Host,
        rig: &Rig,
        seat: &Seat,
        session: &str,
        message: HeldMessage,
    ) {
        let reason = message
            .delivery
            .as_ref()
            .and_then(|delivery| present(delivery.reason.clone()));
        let mut item = Item {
            id: ItemId::HeldMessage {
                host: host.queue_host_id().to_owned(),
                rig: rig.id.clone(),
                node: seat.id.clone(),
                message: message.outbox_id.clone(),
            },
            kind: Kind::Held,
            plain_question: false,
            host: host.name.clone(),
            source: present(Some(message.sender_session)),
            destination: present(Some(message.destination_session)),
            title: Some("Held message".into()),
            body: present(Some(message.body)),
            reason,
            reason_class: None,
            created_at: timestamp(Some(&message.ts_dispatched)),
            updated_at: None,
            state: Some(message.delivery_state),
            blocked_on: None,
            evidence: None,
            questions: None,
            rig: None,
            seat: None,
            session: None,
            actions: vec![Action::retire(session, message.outbox_id)],
        };
        item.locate(host, rig, seat);
        self.items.push(item);
    }

    fn apply_feed(&mut self, host_id: &str, feed: FeedRead) {
        self.issues.extend(
            feed.sources
                .into_iter()
                .filter(|source| source.source == "queue" && source.state != "available")
                .map(|source| format!("{host_id} · Human actions: {}", source.detail)),
        );
        for item in &mut self.items {
            let ItemId::Queue { host, item: id } = &item.id else {
                continue;
            };
            if host != host_id
                || item
                    .evidence
                    .as_deref()
                    .is_some_and(|value| value.starts_with("pair-request:"))
            {
                continue;
            }
            let feed_id = format!("queue:{id}");
            let mut matching = feed.items.iter().filter(|row| row.id == feed_id);
            let Some(FeedItem {
                answer: Some(answer),
                revision,
                ..
            }) = matching.next().filter(|_| matching.next().is_none())
            else {
                continue;
            };
            let action = |verb| Action::human(id, revision.as_deref(), verb);
            match answer.verb {
                FeedVerb::Approve if item.questions.is_none() => {
                    item.actions.push(action(HumanVerb::Approve))
                }
                FeedVerb::Resolve => item.actions.push(action(HumanVerb::Resolve)),
                FeedVerb::Answer => {
                    if item.kind == Kind::Permission && !item.actions.is_empty() {
                        continue;
                    }
                    for question in item.questions.iter().flatten().filter_map(|question| {
                        serde_json::from_value::<Question>(question.clone()).ok()
                    }) {
                        for option in question.options {
                            if !question.id.is_empty()
                                && !option.id.is_empty()
                                && !option.label.is_empty()
                            {
                                item.actions.push(action(HumanVerb::Answer {
                                    question_id: question.id.clone(),
                                    question: question.question.clone(),
                                    option,
                                }));
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }

    pub(crate) fn load_human_actions(&mut self, host: &Host) {
        let host_id = host.queue_host_id();
        const FEED: &str = "/api/attention?kind=action";
        match get_target(&host.target, FEED).and_then(|value| {
            serde_json::from_value::<FeedRead>(value).map_err(|error| format!("{FEED}: {error}"))
        }) {
            Ok(feed) => {
                let missing: Vec<_> = feed.items.iter().filter_map(|row| row.id.strip_prefix("queue:")).filter(|id| {
                    !self.items.iter().any(|item| matches!(&item.id, ItemId::Queue {host, item} if host == host_id && item == id))
                }).collect();
                if missing.len() > 20 {
                    self.issues.push(format!(
                        "{host_id}: showing details for at most 20 additional requests."
                    ));
                }
                for id in missing.into_iter().take(20) {
                    let route = format!("/api/queue/{}", encode(id));
                    match get_target(&host.target, &route).and_then(|value| {
                        serde_json::from_value::<QueueItem>(value)
                            .map_err(|error| format!("{route}: {error}"))
                    }) {
                        Ok(row) if row.is_open_request(id) => {
                            self.items.push(row.on_host(host_id).into_item());
                        }
                        Ok(_) => {}
                        Err(error) => self.issues.push(error),
                    }
                }
                self.apply_feed(host_id, feed);
            }
            Err(error) => self
                .issues
                .push(format!("{host_id} · Human actions: {error}")),
        }
    }

    pub(crate) fn load_permissions(&mut self, host: &Host) {
        let host_id = host.queue_host_id();
        const ROUTE: &str =
            "/api/queue/list?tag=runner-permission&state=pending,in-progress,blocked&limit=100";
        let rows = get_target(&host.target, ROUTE).and_then(|value| {
            serde_json::from_value::<Vec<QueueItem>>(value)
                .map_err(|error| format!("{ROUTE}: {error}"))
        });
        let rows = match rows {
            Ok(rows) => rows,
            Err(error) => {
                self.issues
                    .push(format!("{host_id} · Runner permissions: {error}"));
                return;
            }
        };
        if rows.len() == 100 {
            self.issues.push(format!(
                "{host_id}: showing up to 100 open runner permissions."
            ));
        }
        for mut row in rows {
            let Some((node, generation)) = row.permission_origin() else {
                continue;
            };
            let origin = (node.to_owned(), generation.to_owned());
            let mut previous = row.predecessor();
            for _ in 0..10 {
                if row.has_questions() {
                    break;
                }
                let Some(id) = previous else { break };
                let route = format!("/api/queue/{}", encode(&id));
                let parent = get_target(&host.target, &route).and_then(|value| {
                    serde_json::from_value::<QueueItem>(value)
                        .map_err(|error| format!("{route}: {error}"))
                });
                match parent {
                    Ok(parent) if parent.precedes(&id, &origin) => {
                        previous = row.adopt_questions_of(parent);
                    }
                    Ok(_) => break,
                    Err(error) => {
                        self.issues
                            .push(format!("{host_id} · Runner permissions: {error}"));
                        break;
                    }
                }
            }
            let item = row.on_host(host_id).into_item();
            if let Some(index) = self.items.iter().position(|current| current.id == item.id) {
                self.items[index] = item;
            } else {
                self.items.push(item);
            }
        }
    }

    pub fn fixture() -> Self {
        let mut inbox = Self::parse(
            serde_json::from_str(include_str!("../tests/fixtures/inbox.json")).unwrap(),
        )
        .unwrap();
        inbox.apply_feed("local", serde_json::from_value(serde_json::json!({"items":[{"id":"queue:q1","answer":{"verb":"answer"},"revision":"fixture-revision"},{"id":"queue:q2","answer":{"verb":"resolve"},"revision":"fixture-revision"}],"sources":[]})).unwrap());
        inbox.waits_loaded = true;
        inbox
    }
}

/// Limit the managed chat read to the selected origin's queue and offered
/// human actions. No runner detail, held messages or other Fleet sections.
pub fn human_decisions(fleet: &Fleet) -> Inbox {
    let mut inbox = fetch_inbox(fleet);
    for host in &fleet.hosts {
        inbox.load_human_actions(host);
    }
    inbox.locate_queue_items(fleet);
    inbox
}

pub(crate) fn fetch_inbox(fleet: &Fleet) -> Inbox {
    let reads = std::thread::scope(|scope| {
        fleet
            .hosts
            .iter()
            .map(|host| {
                scope.spawn(|| {
                    (
                        host.queue_host_id(),
                        section_get::<Vec<QueueItem>>(&host.target, ROUTE),
                    )
                })
            })
            .collect::<Vec<_>>()
            .into_iter()
            .map(|read| read.join().expect("Inbox reader panicked"))
            .collect::<Vec<_>>()
    });
    let mut inbox = Inbox::default();
    for (id, read) in reads {
        let rows = read.and_then(|rows| {
            if rows.iter().any(|row| !row.has_identity()) {
                return Err("Invalid queue item identity".into());
            }
            Ok(rows)
        });
        let error = rows.as_ref().err().cloned();
        if let Some(error) = &error {
            inbox
                .issues
                .push(format!("{id} · Queue unavailable: {error}"));
        }
        inbox.hosts.push(HostRead {
            host_id: id.into(),
            status: if error.is_some() { "unavailable" } else { "ok" }.into(),
            error,
        });
        if let Ok(rows) = rows {
            inbox
                .items
                .extend(rows.into_iter().map(|row| row.on_host(id).into_item()));
        }
    }
    inbox
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn captured_attention_get_offers_confirmable_acknowledgement() {
        let mut inbox = Inbox::parse(json!({
            "hosts":[{"hostId":"local","status":"ok"}],
            "items":[{"hostId":"local","qitemId":"qitem-desktop-isolated-ack","destinationSession":"human@host","state":"pending"}]
        })).unwrap();
        assert!(inbox.items[0].actions().is_empty());
        let feed = serde_json::from_str(include_str!(
            "../tests/fixtures/attention_isolated_get.json"
        ))
        .unwrap();
        inbox.apply_feed("local", feed);
        let [action] = inbox.items[0].actions() else {
            panic!("expected the daemon's acknowledgement action")
        };
        assert_eq!(
            action,
            &Action::human(
                "qitem-desktop-isolated-ack",
                Some("dr1-c2c3a05a96be5d8005096e88"),
                HumanVerb::Approve
            )
        );
    }

    #[test]
    fn inbox_preserves_queue_identity_missing_fields_and_partial_host_failure() {
        let inbox = Inbox::fixture();
        assert_eq!(inbox.items.len(), 3);
        let [approval, task, held] = inbox.items.as_slice() else {
            unreachable!()
        };
        assert_eq!(approval.kind, Kind::Approval);
        assert_eq!(approval.source.as_deref(), Some("advisor-lead@kernel"));
        assert_eq!(
            approval.body.as_deref(),
            Some("The migration passed the staging checks. Can it ship?")
        );
        assert_eq!(approval.questions.as_ref().map(Vec::len), Some(1));
        assert_eq!(task.kind, Kind::HumanTask);
        assert_ne!(task.id, approval.id, "queue IDs may repeat across hosts");
        assert_eq!(held.kind, Kind::Held);
        assert_eq!(held.created_at, None);
        assert_eq!(held.updated_at, None);
        assert_eq!(held.source, None);
        assert_eq!(held.body, None);
        assert_eq!(inbox.issues, ["offline: unreachable (read timed out)"]);
    }

    #[test]
    fn inbox_rejects_malformed_empty_responses() {
        assert!(Inbox::parse(json!({"items": [], "hosts": []})).is_err());
        assert!(Inbox::parse(json!({"hosts": [{"hostId":"local", "status":"ok"}]})).is_err());
        assert!(
            Inbox::parse(json!({"items": [], "hosts": [{"hostId":"local", "status":"ok"}]}))
                .unwrap()
                .items
                .is_empty()
        );
    }

    #[test]
    fn inbox_reads_own_queue_and_offers_actions_per_host() {
        let (remote, remote_server) = crate::sections::serve_fixture(2, |route| {
            match route {
            ROUTE => (200, r#"[{"qitemId":"same","hostId":"local","state":"pending"}]"#.into()),
            "/api/attention?kind=action" => (200, r#"{"sources":[],"items":[{"id":"queue:same","answer":{"verb":"approve"},"revision":"remote-revision"}]}"#.into()),
            _ => panic!("unexpected remote route {route}"),
        }
        });
        let (base, server) = crate::sections::serve_fixture(1, |route| {
            assert_eq!(route, ROUTE);
            (404, "{}".into())
        });
        let health = json!({"selfHostId":"me"});
        crate::host::trust_test_peer("another", &remote);
        let registry = json!({"hosts":[{"id":"another", "url":remote}]});
        let fleet = Fleet::load(
            &base,
            Some(&health),
            Some(&registry),
            Some(&json!([])),
            &mut Vec::new(),
            |_, _| Ok(json!([])),
        );
        let mut inbox = fetch_inbox(&fleet);
        inbox.load_human_actions(&fleet.hosts[1]);
        server.join().unwrap();
        remote_server.join().unwrap();
        assert_eq!(inbox.hosts[0].error.as_deref(), Some("HTTP 404"));
        assert_eq!(inbox.hosts[1].status, "ok");
        let [item] = inbox.items.as_slice() else {
            panic!("expected remote queue item");
        };
        assert_eq!(item.id.host_id(), "another");
        assert_eq!(
            item.actions(),
            &[Action::human(
                "same",
                Some("remote-revision"),
                HumanVerb::Approve
            )]
        );
    }

    #[test]
    #[ignore = "needs a running OpenRig daemon"]
    fn live_daemon_reads_inbox() {
        let base = std::env::var("OPENRIG_LIVE_BASE").expect("set OPENRIG_LIVE_BASE");
        let inbox = crate::fetch_snapshot(&base)
            .inbox
            .expect("load attention queue");
        assert!(
            inbox
                .hosts
                .iter()
                .any(|host| host.host_id == "local" && host.status == "ok")
        );
        let local =
            crate::get(&base, "/api/queue/list?attention=1").expect("read local attention queue");
        let mut local_ids: Vec<_> = local
            .as_array()
            .expect("local attention array")
            .iter()
            .map(|item| item["qitemId"].as_str().expect("queue item ID"))
            .collect();
        let mut aggregate_ids: Vec<_> = inbox
            .items
            .iter()
            .filter_map(|item| match &item.id {
                ItemId::Queue { host, item } if host == "local" => Some(item.as_str()),
                _ => None,
            })
            .collect();
        local_ids.sort_unstable();
        aggregate_ids.sort_unstable();
        assert_eq!(aggregate_ids, local_ids);
        eprintln!(
            "Inbox: {} queue items ({} local); hosts: {}",
            inbox.items.len(),
            local_ids.len(),
            inbox
                .hosts
                .iter()
                .map(|h| format!("{}={}", h.host_id, h.status))
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
}
