//! A machine's Desktop state as plain data: what this Desktop writes to the
//! machine's daemon, how another Desktop's writes are read back, and how the
//! two meet.
//!
//! The daemon keeps a keyed document per machine (`layout`, `focus`,
//! `panel/<id>`, `draft/<id>`; see its `docs/DESKTOP_STATE.md`) and refuses any
//! field outside that list, so everything written here is built through the
//! daemon's own types. What other Desktops wrote is untrusted: it is read
//! leniently, an entry that does not parse is ignored, and no id or number in
//! it is used before it is checked.

use jcode_session_types::desktop_state::{
    DESKTOP_STATE_SCHEMA, DraftAttachment, DraftDoc, FocusDoc, LayoutDoc, LayoutSlot, PanelDoc,
    PanelKind,
};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

pub use jcode_session_types::desktop_state::{DESKTOP_STATE_CAPABILITY, PanelKind as Kind};

/// Entries by key, as the daemon stores them.
pub type Entries = BTreeMap<String, Value>;

pub const FOCUS: &str = "focus";
pub const LAYOUT: &str = "layout";
const PANEL: &str = "panel/";
const DRAFT: &str = "draft/";

/// Panels are laid out in at most this many rows per machine.
pub const MAX_ROWS: usize = 4;

/// One panel of a machine's space as this Desktop shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct PanelFacts {
    /// Names the panel in the shared state: stable while the panel lives.
    pub id: String,
    pub kind: PanelKind,
    /// The daemon's own id of the session, for a session panel.
    pub session_id: Option<String>,
    pub title: Option<String>,
    /// Row within the machine's space, from 0.
    pub row: usize,
    pub width: f32,
    pub draft: Option<DraftFacts>,
    /// A compose panel's directory: a path on this machine, written only to
    /// this machine's own daemon.
    pub working_dir: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DraftFacts {
    pub text: String,
    /// Byte offset of the caret.
    pub cursor: usize,
    pub attachments: Vec<DraftAttachment>,
    pub model: Option<String>,
    pub reasoning_effort: Option<String>,
}

/// This Desktop's view of one machine's space.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Facts {
    /// In strip order: by row, then left to right.
    pub panels: Vec<PanelFacts>,
    /// Where the user is, when the user is in this space.
    pub focus: Option<(usize, Option<String>)>,
}

/// A name a panel may carry in the shared state.
pub fn valid_id(id: &str, max: usize) -> bool {
    !id.is_empty()
        && id.len() <= max
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// A directory the daemon will accept for a compose panel.
pub fn usable_dir(dir: &str) -> bool {
    dir.starts_with('/')
        && dir.len() <= jcode_session_types::desktop_state::MAX_WORKING_DIR_LEN
        && !dir.chars().any(char::is_control)
}

fn doc<T: serde::Serialize>(value: &T) -> Value {
    serde_json::to_value(value).expect("state documents serialize")
}

fn valid_choice(model: Option<&str>, effort: Option<&str>) -> bool {
    model.is_none_or(|id| {
        !id.is_empty()
            && id.len() <= 512
            && id.trim() == id
            && !id.chars().any(char::is_control)
            && !id.contains("://")
            && !id.starts_with('/')
            && !id.contains("..")
    }) && effort.is_none_or(|level| valid_id(level, 32))
}

fn read_draft(entries: &Entries, id: &str, value: &Value) -> Option<DraftDoc> {
    let mut draft = typed::<DraftDoc>(value).filter(|d| d.v == DESKTOP_STATE_SCHEMA)?;
    if (draft.model.is_some() || draft.reasoning_effort.is_some())
        && (!valid_choice(draft.model.as_deref(), draft.reasoning_effort.as_deref())
            || entries
                .get(&format!("{PANEL}{id}"))
                .and_then(typed::<PanelDoc>)
                .is_none_or(|panel| {
                    panel.v != DESKTOP_STATE_SCHEMA
                        || panel.kind != PanelKind::Compose
                        || panel.session_id.is_some()
                }))
    {
        draft.model = None;
        draft.reasoning_effort = None;
    }
    Some(draft)
}

/// Layout is a permutation of panel ids across all rows. Older clients could
/// publish the same panel twice during session creation and sync.
fn remove_duplicate_slots(layout: &mut LayoutDoc) -> bool {
    let mut seen = BTreeSet::new();
    let mut changed = false;
    for row in &mut layout.rows {
        row.retain(|slot| {
            let first = seen.insert(slot.panel.clone());
            changed |= !first;
            first
        });
    }
    changed
}

pub fn repaired_layout(value: &Value) -> Option<Value> {
    let mut layout = typed::<LayoutDoc>(value).filter(|l| l.v == DESKTOP_STATE_SCHEMA)?;
    remove_duplicate_slots(&mut layout).then(|| doc(&layout))
}

/// What this Desktop would have the daemon hold for `facts`. `keep_focus` is
/// the focus the daemon already holds, left alone when the user is elsewhere.
pub fn entries(facts: &Facts, keep_focus: Option<&Value>) -> Entries {
    let mut out = Entries::new();
    let mut rows: Vec<Vec<LayoutSlot>> = Vec::new();
    for panel in &facts.panels {
        if panel.row >= MAX_ROWS || !valid_id(&panel.id, 64) {
            continue;
        }
        if rows.len() <= panel.row {
            rows.resize_with(panel.row + 1, Vec::new);
        }
        rows[panel.row].push(LayoutSlot {
            panel: panel.id.clone(),
            width: (panel.width.clamp(0.05, 8.0) * 1000.0).round() / 1000.0,
        });
        out.insert(
            format!("{PANEL}{}", panel.id),
            doc(&PanelDoc {
                v: DESKTOP_STATE_SCHEMA,
                kind: panel.kind,
                session_id: panel.session_id.clone(),
                title: panel.title.clone().filter(|title| !title.is_empty()),
                working_dir: panel
                    .working_dir
                    .clone()
                    .filter(|dir| panel.kind == PanelKind::Compose && usable_dir(dir)),
            }),
        );
        if let Some(draft) = &panel.draft {
            let (model, reasoning_effort) = if panel.kind == PanelKind::Compose
                && panel.session_id.is_none()
                && valid_choice(draft.model.as_deref(), draft.reasoning_effort.as_deref())
            {
                (draft.model.clone(), draft.reasoning_effort.clone())
            } else {
                (None, None)
            };
            if draft.text.is_empty()
                && draft.attachments.is_empty()
                && model.is_none()
                && reasoning_effort.is_none()
            {
                continue;
            }
            out.insert(
                format!("{DRAFT}{}", panel.id),
                doc(&DraftDoc {
                    v: DESKTOP_STATE_SCHEMA,
                    text: draft.text.clone(),
                    cursor: draft.cursor.min(draft.text.len()) as u32,
                    model,
                    reasoning_effort,
                    attachments: draft.attachments.clone(),
                }),
            );
        }
    }
    if !rows.is_empty() {
        let mut layout = LayoutDoc {
            v: DESKTOP_STATE_SCHEMA,
            rows,
        };
        remove_duplicate_slots(&mut layout);
        out.insert(LAYOUT.into(), doc(&layout));
    }
    match &facts.focus {
        Some((row, panel)) => {
            out.insert(
                FOCUS.into(),
                doc(&FocusDoc {
                    v: DESKTOP_STATE_SCHEMA,
                    row: *row as u32,
                    panel: panel.clone().filter(|panel| valid_id(panel, 64)),
                }),
            );
        }
        None => {
            if let Some(held) = keep_focus {
                out.insert(FOCUS.into(), held.clone());
            }
        }
    }
    out
}

/// What the daemon holds, read back. Entries that do not parse are dropped.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Remote {
    /// Panel ids and widths by row; rows past [`MAX_ROWS`] are ignored.
    pub rows: Vec<Vec<(String, f32)>>,
    pub panels: BTreeMap<String, PanelDoc>,
    pub drafts: BTreeMap<String, DraftDoc>,
    pub focus: Option<(usize, Option<String>)>,
}

fn typed<T: serde::de::DeserializeOwned>(value: &Value) -> Option<T> {
    serde_json::from_value(value.clone()).ok()
}

/// Read `entries` the way another Desktop wrote them.
pub fn parse(entries: &Entries) -> Remote {
    let mut remote = Remote::default();
    for (key, value) in entries {
        if key == LAYOUT {
            if let Some(mut layout) =
                typed::<LayoutDoc>(value).filter(|l| l.v == DESKTOP_STATE_SCHEMA)
            {
                remove_duplicate_slots(&mut layout);
                remote.rows = layout
                    .rows
                    .into_iter()
                    .take(MAX_ROWS)
                    .map(|row| {
                        row.into_iter()
                            .filter(|slot| valid_id(&slot.panel, 64))
                            .map(|slot| (slot.panel, slot.width.clamp(0.05, 8.0)))
                            .collect()
                    })
                    .collect();
            }
        } else if key == FOCUS {
            if let Some(focus) = typed::<FocusDoc>(value).filter(|f| f.v == DESKTOP_STATE_SCHEMA) {
                remote.focus = Some((
                    (focus.row as usize).min(MAX_ROWS - 1),
                    focus.panel.filter(|panel| valid_id(panel, 64)),
                ));
            }
        } else if let Some(id) = key.strip_prefix(PANEL).filter(|id| valid_id(id, 64)) {
            if let Some(mut panel) =
                typed::<PanelDoc>(value).filter(|p| p.v == DESKTOP_STATE_SCHEMA)
                && panel
                    .session_id
                    .as_deref()
                    .is_none_or(|session| valid_id(session, 128))
            {
                panel.working_dir = panel
                    .working_dir
                    .filter(|dir| panel.kind == PanelKind::Compose && usable_dir(dir));
                remote.panels.insert(id.to_owned(), panel);
            }
        } else if let Some(id) = key.strip_prefix(DRAFT).filter(|id| valid_id(id, 64))
            && let Some(draft) = read_draft(entries, id, value)
        {
            remote.drafts.insert(id.to_owned(), draft);
        }
    }
    remote
}

/// The same entries with every number as the daemon would hand it back, so
/// equal documents compare equal. Entries that do not parse are dropped.
pub fn canonical(entries: &Entries) -> Entries {
    entries
        .iter()
        .filter_map(|(key, value)| {
            let canonical = if key == LAYOUT {
                doc(&typed::<LayoutDoc>(value)?)
            } else if key == FOCUS {
                doc(&typed::<FocusDoc>(value)?)
            } else if key.starts_with(PANEL) {
                doc(&typed::<PanelDoc>(value)?)
            } else {
                doc(&read_draft(entries, key.strip_prefix(DRAFT)?, value)?)
            };
            Some((key.clone(), canonical))
        })
        .collect()
}

/// What each key held when this Desktop and the daemon last agreed, as a
/// fingerprint of its canonical document. Small enough to keep on disk next to
/// the crash-recovery snapshot, where a build that knows nothing about syncing
/// cannot drop it.
pub type Fingerprints = BTreeMap<String, Fingerprint>;

/// A text-only peer can omit the choice on its next edit. Keep enough
/// information to distinguish this from two edits to the prompt itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
pub enum Fingerprint {
    Document(u64),
    Draft { full: u64, prompt: u64 },
}

impl Fingerprint {
    fn full(self) -> u64 {
        match self {
            Self::Document(full) | Self::Draft { full, .. } => full,
        }
    }
}

pub fn fingerprint(value: &Value) -> Fingerprint {
    let full = hash_document(value);
    if let Some(fields) = value.as_object()
        && fields.contains_key("text")
        && (fields.contains_key("model") || fields.contains_key("reasoning_effort"))
    {
        let mut prompt = fields.clone();
        prompt.remove("model");
        prompt.remove("reasoning_effort");
        Fingerprint::Draft {
            full,
            prompt: hash_document(&Value::Object(prompt)),
        }
    } else {
        Fingerprint::Document(full)
    }
}

/// FNV-1a over the canonical JSON.
fn hash_document(value: &Value) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    for byte in value.to_string().bytes() {
        hash = (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3);
    }
    hash
}

pub fn fingerprints(entries: &Entries) -> Fingerprints {
    entries
        .iter()
        .map(|(k, v)| (k.clone(), fingerprint(v)))
        .collect()
}

/// What to do about a difference between this Desktop and the daemon.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plan {
    /// Keys to write; `None` deletes the key.
    pub push: Vec<(String, Option<Value>)>,
    /// Keys whose daemon value (or absence) this Desktop must now show.
    pub adopt: BTreeSet<String>,
    /// Drafts both sides changed: this Desktop keeps its text and writes it,
    /// and the daemon's text goes into the composer's prompt history so it can
    /// be recalled instead of being overwritten.
    pub stash: BTreeSet<String>,
    /// Concurrent edits to the choice and the prompt, combined before syncing back.
    pub merged: BTreeMap<String, DraftDoc>,
}

/// The flag is true only when the merged prompt comes from this Desktop.
fn independent_edits(
    base: Option<&Fingerprint>,
    local: Option<&Value>,
    remote: Option<&Value>,
) -> Option<(DraftDoc, bool)> {
    // Clearing a text-only draft removes its entry. An explicit deletion
    // contributes an empty prompt, never a choice or an unchanged baseline.
    let draft = |value| match value {
        Some(value) => typed::<DraftDoc>(value),
        None => Some(DraftDoc {
            v: DESKTOP_STATE_SCHEMA,
            text: String::new(),
            cursor: 0,
            attachments: Vec::new(),
            model: None,
            reasoning_effort: None,
        }),
    };
    let (mut here, mut there) = (draft(local)?, draft(remote)?);
    if here.model == there.model && here.reasoning_effort == there.reasoning_effort {
        return None;
    }
    let previous = |draft: &DraftDoc| match base {
        Some(Fingerprint::Draft { prompt, .. })
            if draft.model.is_none() && draft.reasoning_effort.is_none() =>
        {
            hash_document(&doc(draft)) == *prompt
        }
        Some(hash) => hash_document(&doc(draft)) == hash.full(),
        None => {
            draft.text.is_empty()
                && draft.attachments.is_empty()
                && draft.model.is_none()
                && draft.reasoning_effort.is_none()
        }
    };
    std::mem::swap(&mut here.model, &mut there.model);
    std::mem::swap(&mut here.reasoning_effort, &mut there.reasoning_effort);
    if local.is_some() && previous(&here) {
        Some((there, false))
    } else if remote.is_some() && previous(&there) {
        Some((here, true))
    } else {
        None
    }
}

/// Three-way merge of this Desktop (`local`), the daemon (`remote`) and what
/// the two last agreed on (`applied`). A change is a difference from `applied`,
/// so an edit made while no daemon was reachable, or by a build that does not
/// sync, is a local change and is never discarded.
///
/// - Changed only here: write it. Changed only there: show it. A key neither
///   side had agreed on is a change on whichever side holds it, so a panel
///   only here is written and one only there is opened.
/// - Changed on both and different: a draft keeps this Desktop's text (written
///   over the daemon's, which is stashed) unless this Desktop deleted it;
///   `focus` is every Desktop's own and is written; anything else takes the
///   daemon's.
/// - A focused composer defers changes to the text, cursor and attachments.
///   A new model or effort can be applied without touching the editor.
/// - Absence here is a deletion only for a key in `tombstones`, one this
///   Desktop saw the user remove. Any other key it lacks but the daemon holds
///   (a lost, truncated, corrupt or refused snapshot) is local state that was
///   lost: it is shown again, never deleted from the daemon. No plan deletes
///   more than its tombstones, and `focus` is never deleted.
/// - `first` (this process has not yet seen this machine): a daemon with no
///   entries at all is a new store, so what was agreed with an earlier one no
///   longer counts and this Desktop seeds it; and the daemon's focus is shown.
pub fn reconcile(
    applied: &Fingerprints,
    remote: &Entries,
    local: &Entries,
    protected: &BTreeSet<String>,
    tombstones: &BTreeSet<String>,
    first: bool,
) -> Plan {
    let mut plan = Plan::default();
    let applied = if first && remote.is_empty() {
        &Fingerprints::new()
    } else {
        applied
    };
    let keys: BTreeSet<&String> = applied
        .keys()
        .chain(remote.keys())
        .chain(local.keys())
        .collect();
    for key in keys {
        let (a, r, l) = (applied.get(key), remote.get(key), local.get(key));
        let (rf, lf) = (r.map(hash_document), l.map(hash_document));
        let agreed = a.copied().map(Fingerprint::full);
        if first && key == FOCUS && r.is_some() && rf != lf {
            plan.adopt.insert(key.clone());
            continue;
        }
        match (lf != agreed, rf != agreed) {
            (false, false) => {}
            (true, false) if l.is_none() && !tombstones.contains(key) => {
                plan.adopt.insert(key.clone());
            }
            (true, false) => plan.push.push((key.clone(), l.cloned())),
            (false, true) => {
                // Focus often lasts through submission. A choice-only change
                // is safe even after the last local edit was acknowledged.
                if !protected.contains(key)
                    || (key.starts_with(DRAFT)
                        && matches!(independent_edits(a, l, r), Some((draft, true))
                            if draft.model.is_some() || draft.reasoning_effort.is_some()))
                {
                    plan.adopt.insert(key.clone());
                }
            }
            (true, true) if lf == rf => {}
            (true, true) if key == FOCUS => plan.push.push((key.clone(), l.cloned())),
            (true, true) if key.starts_with(DRAFT) && (l.is_some() || tombstones.contains(key)) => {
                if let Some((draft, local_prompt)) = independent_edits(a, l, r) {
                    // Applying a remote choice preserves the editor, including
                    // selection and uncommitted input. Remote text must wait.
                    if !protected.contains(key)
                        || (local_prompt
                            && (draft.model.is_some() || draft.reasoning_effort.is_some()))
                    {
                        plan.adopt.insert(key.clone());
                        plan.merged.insert(key.clone(), draft);
                    }
                } else if l.is_some() {
                    plan.push.push((key.clone(), l.cloned()));
                    if r.is_some() {
                        plan.stash.insert(key.clone());
                    }
                } else if !protected.contains(key) {
                    plan.adopt.insert(key.clone());
                }
            }
            (true, true) => {
                plan.adopt.insert(key.clone());
            }
        }
    }
    plan.push
        .retain(|(key, value)| value.is_some() || (key != FOCUS && tombstones.contains(key)));
    plan
}

#[cfg(test)]
mod tests {
    use super::*;
    use jcode_session_types::desktop_state::validate_entry;
    use serde_json::json;

    fn session(id: &str, row: usize, text: &str) -> PanelFacts {
        PanelFacts {
            id: id.into(),
            kind: PanelKind::Session,
            session_id: Some(id.into()),
            title: Some(format!("title {id}")),
            row,
            width: 0.5,
            draft: Some(DraftFacts {
                text: text.into(),
                cursor: text.len(),
                model: None,
                reasoning_effort: None,
                attachments: if text.is_empty() {
                    Vec::new()
                } else {
                    vec![DraftAttachment {
                        media_type: "image/png".into(),
                        label: Some("shot".into()),
                        data: "aGk=".into(),
                    }]
                },
            }),
            working_dir: None,
        }
    }

    #[test]
    fn empty_composers_keep_each_explicit_choice_without_setting_a_session_route() {
        let route = "claude-oauth@claude-fox:claude-opus-5-5";
        for (model, effort) in [
            (Some(route), Some("high")),
            (Some(route), None),
            (None, Some("low")),
        ] {
            let mut chat = session("chat", 0, "existing");
            let draft = chat.draft.as_mut().unwrap();
            draft.model = model.map(str::to_owned);
            draft.reasoning_effort = effort.map(str::to_owned);
            let compose = PanelFacts {
                id: "new".into(),
                kind: PanelKind::Compose,
                session_id: None,
                draft: Some(DraftFacts {
                    text: String::new(),
                    cursor: 0,
                    attachments: vec![],
                    ..draft.clone()
                }),
                ..chat.clone()
            };
            let written = entries(
                &Facts {
                    panels: vec![compose, chat],
                    focus: None,
                },
                None,
            );
            let doc = &written["draft/new"];
            assert_eq!(validate_entry("draft/new", doc).unwrap(), *doc);
            let restored = parse(&written);
            assert_eq!(restored.drafts["new"].model.as_deref(), model);
            assert_eq!(restored.drafts["new"].reasoning_effort.as_deref(), effort);
            assert_eq!(restored.drafts["chat"].model, None);
            assert_eq!(restored.drafts["chat"].reasoning_effort, None);
            assert_eq!(restored.drafts["chat"].text, "existing");
        }
    }

    #[test]
    fn a_foreign_route_or_session_override_cannot_retarget_a_shared_prompt() {
        for (kind, model) in [
            ("session", "gpt-5.4"),
            ("compose", "paired://other/model"),
            ("compose", "broken\nroute"),
        ] {
            let raw = e(&[
                ("panel/p", json!({"v":1,"kind":kind})),
                (
                    "draft/p",
                    json!({"v":1,"text":"unsent","model":model,"reasoning_effort":"max"}),
                ),
            ]);
            let draft = &parse(&raw).drafts["p"];
            assert_eq!(draft.text, "unsent");
            assert_eq!(draft.model, None);
            assert_eq!(draft.reasoning_effort, None);
            assert_eq!(
                canonical(&raw)["draft/p"],
                json!({"v":1,"text":"unsent","cursor":0})
            );
        }
    }

    #[test]
    fn repeated_panel_references_are_repaired_without_moving_other_tabs_or_drafts() {
        let facts = Facts {
            panels: vec![
                session("a", 0, "draft"),
                session("b", 0, ""),
                session("a", 0, ""),
                session("b", 2, ""),
                session("c", 2, ""),
            ],
            ..Default::default()
        };
        let local = entries(&facts, None);
        let slot = |id| json!({"panel":id,"width":0.5});
        let damaged =
            json!({"v":1,"rows":[[slot("a"),slot("b"),slot("a")],[],[slot("b"),slot("c")]]});
        let repaired = repaired_layout(&damaged).unwrap();
        assert_eq!(local[LAYOUT], repaired);
        assert_eq!(local["draft/a"]["text"], "draft");
        assert_eq!(
            repaired["rows"],
            json!([[slot("a"), slot("b")], [], [slot("c")]])
        );
        assert!(repaired_layout(&repaired).is_none());
        let mut remote = local.clone();
        remote.insert(LAYOUT.into(), damaged);
        assert_eq!(parse(&remote).rows, parse(&local).rows);
    }

    #[test]
    fn everything_written_passes_the_daemons_own_allowlist() {
        let facts = Facts {
            panels: vec![
                session("session_a_1", 0, "hello"),
                session("session_b_2", 2, ""),
                PanelFacts {
                    id: "c-9".into(),
                    kind: PanelKind::Compose,
                    session_id: None,
                    title: None,
                    row: 2,
                    width: 1.0,
                    draft: None,
                    working_dir: Some("/home/me/project".into()),
                },
            ],
            focus: Some((2, Some("session_b_2".into()))),
        };
        let written = entries(&facts, None);
        assert_eq!(
            written.keys().map(String::as_str).collect::<Vec<_>>(),
            [
                "draft/session_a_1",
                "focus",
                "layout",
                "panel/c-9",
                "panel/session_a_1",
                "panel/session_b_2"
            ]
        );
        for (key, value) in &written {
            validate_entry(key, value).unwrap_or_else(|v| panic!("{key}: {}", v.message));
        }
        assert_eq!(written["layout"]["rows"][1], json!([]));
    }

    #[test]
    fn only_a_compose_panel_carries_a_directory_and_it_reads_back() {
        let mut compose = PanelFacts {
            id: "c-1".into(),
            kind: PanelKind::Compose,
            session_id: None,
            ..session("x", 0, "")
        };
        compose.working_dir = Some("/srv/app".into());
        let mut with_dir = session("session_a_1", 0, "");
        with_dir.working_dir = Some("/srv/app".into());
        let written = entries(
            &Facts {
                panels: vec![compose, with_dir],
                focus: None,
            },
            None,
        );
        assert_eq!(written["panel/c-1"]["working_dir"], "/srv/app");
        assert!(written["panel/session_a_1"].get("working_dir").is_none());
        let back = parse(&canonical(&written));
        assert_eq!(back.panels["c-1"].working_dir.as_deref(), Some("/srv/app"));
        let mut relative = PanelFacts {
            id: "c-2".into(),
            kind: PanelKind::Compose,
            session_id: None,
            ..session("x", 0, "")
        };
        relative.working_dir = Some("srv/app".into());
        let written = entries(
            &Facts {
                panels: vec![relative],
                focus: None,
            },
            None,
        );
        assert!(written["panel/c-2"].get("working_dir").is_none());
    }

    #[test]
    fn what_is_written_reads_back_the_same_for_another_desktop() {
        let facts = Facts {
            panels: vec![
                session("session_a_1", 1, "héllo"),
                session("session_b_2", 1, ""),
            ],
            focus: Some((1, Some("session_a_1".into()))),
        };
        let remote = parse(&canonical(&entries(&facts, None)));
        assert_eq!(
            remote.rows[1],
            [
                ("session_a_1".to_owned(), 0.5),
                ("session_b_2".to_owned(), 0.5)
            ]
        );
        assert_eq!(remote.drafts["session_a_1"].text, "héllo");
        assert_eq!(remote.drafts["session_a_1"].attachments[0].data, "aGk=");
        assert!(
            !remote.drafts.contains_key("session_b_2"),
            "an empty draft is no entry"
        );
        assert_eq!(remote.focus, Some((1, Some("session_a_1".into()))));
        assert_eq!(
            remote.panels["session_b_2"].session_id.as_deref(),
            Some("session_b_2")
        );
    }

    #[test]
    fn a_focus_held_by_the_daemon_is_kept_while_the_user_is_in_another_space() {
        let held = json!({"v": 1, "row": 3});
        let kept = entries(&Facts::default(), Some(&held));
        assert_eq!(kept[FOCUS], held);
        assert!(entries(&Facts::default(), None).is_empty());
    }

    #[test]
    fn another_desktops_entries_are_read_defensively() {
        let mut hostile = Entries::new();
        hostile.insert("layout".into(), json!({"v": 1, "rows": [[{"panel": "../etc/passwd", "width": 0.5}, {"panel": "ok", "width": 99.0}], [], [], [], [{"panel": "fifth", "width": 1.0}]]}));
        hostile.insert(
            "panel/ok".into(),
            json!({"v": 1, "kind": "session", "session_id": "paired://x/y"}),
        );
        hostile.insert(
            "panel/fine".into(),
            json!({"v": 1, "kind": "session", "session_id": "session_1"}),
        );
        hostile.insert("panel/bad id".into(), json!({"v": 1, "kind": "compose"}));
        hostile.insert("draft/ok".into(), json!({"v": 2, "text": "x"}));
        hostile.insert("focus".into(), json!({"v": 1, "row": 99, "panel": "a b"}));
        let remote = parse(&hostile);
        assert_eq!(
            remote.rows.len(),
            MAX_ROWS,
            "rows past the machine's four are ignored"
        );
        assert_eq!(
            remote.rows[0],
            [("ok".to_owned(), 8.0)],
            "a path is no panel and a width is bounded"
        );
        assert!(
            !remote.panels.contains_key("ok"),
            "a routed session id is refused"
        );
        assert!(remote.panels.contains_key("fine"));
        assert!(!remote.panels.contains_key("bad id"));
        assert!(
            remote.drafts.is_empty(),
            "an unknown schema version is ignored"
        );
        assert_eq!(remote.focus, Some((MAX_ROWS - 1, None)));
    }

    fn e(pairs: &[(&str, Value)]) -> Entries {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), v.clone()))
            .collect()
    }

    fn plan(applied: &Entries, remote: &Entries, local: &Entries, first: bool) -> Plan {
        reconcile(
            &fingerprints(applied),
            remote,
            local,
            &BTreeSet::new(),
            &BTreeSet::new(),
            first,
        )
    }

    #[test]
    fn independent_edits_accept_choice_while_typing_but_defer_remote_text() {
        let key = "draft/a";
        let prompt = e(&[(key, json!({"v":1,"text":"typed","cursor":3}))]);
        let model = e(&[(
            key,
            json!({"v":1,"text":"","cursor":0,"model":"gpt-5.4","reasoning_effort":"high"}),
        )]);
        for (here, there) in [(&prompt, &model), (&model, &prompt)] {
            let waiting = reconcile(
                &Fingerprints::new(),
                there,
                here,
                &[key.to_owned()].into(),
                &BTreeSet::new(),
                false,
            );
            let merged = plan(&Entries::new(), there, here, false);
            if here == &prompt {
                assert_eq!(waiting, merged);
            } else {
                assert_eq!(waiting, Plan::default());
            }
            assert!(merged.stash.is_empty() && merged.push.is_empty());
            assert!(merged.adopt.contains(key));
            let draft = &merged.merged[key];
            assert_eq!(draft.text, "typed");
            assert_eq!(draft.cursor, 3);
            assert_eq!(draft.model.as_deref(), Some("gpt-5.4"));
            assert_eq!(draft.reasoning_effort.as_deref(), Some("high"));
        }
    }

    #[test]
    fn focused_unchanged_draft_accepts_only_a_remote_choice() {
        let key = "draft/a";
        let prompt = json!({"v":1,"text":"typed","cursor":3,"model":"old"});
        let local = e(&[(key, prompt.clone())]);
        let mut remote = prompt;
        remote["model"] = json!("new");
        let during_focus = |value| {
            reconcile(
                &fingerprints(&local),
                &e(&[(key, value)]),
                &local,
                &[key.to_owned()].into(),
                &BTreeSet::new(),
                false,
            )
        };
        assert!(during_focus(remote.clone()).adopt.contains(key));
        for (field, change) in [
            ("text", json!("edited")),
            ("cursor", json!(1)),
            (
                "attachments",
                json!([{"media_type":"image/png","data":"YQ=="}]),
            ),
        ] {
            let mut edited = remote.clone();
            edited[field] = change;
            assert_eq!(during_focus(edited), Plan::default(), "{field}");
        }
    }

    #[test]
    fn simultaneous_choice_and_text_only_edits_preserve_both_after_restart() {
        let key = "draft/a";
        let entry = |text: &str, model: &str| {
            e(&[(
                key,
                json!({
                    "v":1, "text":text, "cursor":2, "model":model
                }),
            )])
        };
        let base = entry("original", "A");
        let choice = entry("original", "B");
        let text = e(&[(key, json!({"v":1,"text":"revised","cursor":5}))]);
        let stored = doc(&fingerprints(&base));
        let applied = typed::<Fingerprints>(&stored).unwrap();
        let empty = BTreeSet::new();
        for (here, there) in [(&choice, &text), (&text, &choice)] {
            let result = reconcile(&applied, there, here, &empty, &empty, false);
            assert!(result.stash.is_empty() && result.push.is_empty());
            let merged = &result.merged[key];
            assert_eq!(merged.text, "revised");
            assert_eq!(merged.cursor, 5);
            assert_eq!(merged.model.as_deref(), Some("B"));
        }

        let cleared = plan(&base, &Entries::new(), &choice, false);
        assert!(cleared.adopt.contains(key) && cleared.push.is_empty());
        let empty_draft = &cleared.merged[key];
        assert_eq!(empty_draft.model.as_deref(), Some("B"));
        assert!(empty_draft.text.is_empty() && empty_draft.attachments.is_empty());
        assert_eq!(empty_draft.cursor, 0);

        // A remote deletion must not erase genuinely new local input.
        let edited = entry("also edited", "B");
        let keep = plan(&base, &Entries::new(), &edited, false);
        assert_eq!(keep.push, vec![(key.to_owned(), Some(edited[key].clone()))]);

        // Two real prompt edits still take the conflict path.
        let conflict = plan(&base, &text, &entry("also edited", "B"), false);
        assert!(conflict.stash.contains(key));
        assert!(conflict.merged.is_empty());
    }

    #[test]
    fn clearing_the_last_character_merges_only_recorded_deletions_with_a_choice() {
        let key = "draft/a";
        let base = fingerprints(&e(&[(key, json!({"v":1, "text":"a", "cursor":1}))]));
        let choice = e(&[(key, json!({"v":1,"text":"a","cursor":1,"model":"B"}))]);
        let deleted = Entries::new();
        let keys = BTreeSet::from([key.to_owned()]);
        let none = BTreeSet::new();
        for (local, remote) in [(&deleted, &choice), (&choice, &deleted)] {
            let merged = reconcile(&base, remote, local, &none, &keys, false);
            assert!(merged.adopt.contains(key));
            let draft = &merged.merged[key];
            assert!(draft.text.is_empty() && draft.attachments.is_empty());
            assert_eq!(draft.model.as_deref(), Some("B"));
            assert_eq!(draft.cursor, 0);
            let typing = reconcile(&base, remote, local, &keys, &keys, false);
            if local.is_empty() {
                assert_eq!(typing, merged);
            } else {
                assert_eq!(typing, Plan::default());
            }
        }
        let lost = reconcile(&base, &choice, &deleted, &none, &none, false);
        assert!(lost.adopt.contains(key) && lost.merged.is_empty());
    }

    #[test]
    fn an_empty_daemon_is_seeded_from_this_desktop() {
        let local = e(&[("layout", json!(1)), ("panel/a", json!(2))]);
        let p = plan(&Entries::new(), &Entries::new(), &local, true);
        assert_eq!(p.push.len(), 2);
        assert!(p.adopt.is_empty());
    }

    #[test]
    fn first_launch_with_both_stores_empty_does_nothing() {
        assert_eq!(
            plan(&Entries::new(), &Entries::new(), &Entries::new(), true),
            Plan::default()
        );
    }

    #[test]
    fn a_daemon_newer_than_an_untouched_desktop_wins() {
        let synced = e(&[("draft/a", json!("agreed")), ("panel/a", json!(1))]);
        let remote = e(&[
            ("draft/a", json!("typed on another Desktop")),
            ("panel/a", json!(1)),
        ]);
        let p = plan(&synced, &remote, &synced, true);
        assert!(p.push.is_empty() && p.stash.is_empty());
        assert_eq!(p.adopt.iter().collect::<Vec<_>>(), ["draft/a"]);
    }

    #[test]
    fn a_draft_edited_by_a_build_that_does_not_sync_is_written_to_the_daemon_not_replaced() {
        let seeded = e(&[("draft/a", json!("seed")), ("draft/b", json!("other seed"))]);
        let edited_by_old_build = e(&[
            ("draft/a", json!("seed, then newer text")),
            ("draft/b", json!("other seed")),
        ]);
        let p = plan(&seeded, &seeded, &edited_by_old_build, true);
        assert_eq!(
            p.push,
            [("draft/a".to_owned(), Some(json!("seed, then newer text")))]
        );
        assert!(p.adopt.is_empty() && p.stash.is_empty());
    }

    #[test]
    fn a_draft_typed_while_the_machine_was_unreachable_is_written_when_it_returns() {
        let agreed = e(&[("draft/a", json!("older, known to the machine"))]);
        let typed_offline = e(&[("draft/a", json!("typed while it was down"))]);
        let p = plan(&agreed, &agreed, &typed_offline, true);
        assert_eq!(
            p.push,
            [("draft/a".to_owned(), Some(json!("typed while it was down")))]
        );
        assert!(p.adopt.is_empty());
    }

    #[test]
    fn a_draft_changed_on_both_sides_keeps_this_text_and_stashes_the_other() {
        let agreed = e(&[("draft/a", json!("base"))]);
        let here = e(&[("draft/a", json!("mine"))]);
        let there = e(&[("draft/a", json!("theirs"))]);
        let p = plan(&agreed, &there, &here, true);
        assert_eq!(p.push, [("draft/a".to_owned(), Some(json!("mine")))]);
        assert_eq!(p.stash.iter().collect::<Vec<_>>(), ["draft/a"]);
        assert!(p.adopt.is_empty());
        // A draft this Desktop sent meanwhile has no text to lose: theirs shows.
        let sent = e(&[]);
        let p = plan(&agreed, &there, &sent, true);
        assert_eq!(p.adopt.iter().collect::<Vec<_>>(), ["draft/a"]);
        assert!(p.push.is_empty() && p.stash.is_empty());
    }

    #[test]
    fn with_nothing_agreed_yet_each_side_keeps_what_only_it_has() {
        let local = e(&[("panel/mine", json!(1)), ("draft/mine", json!("a"))]);
        let remote = e(&[("panel/theirs", json!(2))]);
        let p = plan(&Entries::new(), &remote, &local, true);
        assert_eq!(
            p.push.len(),
            2,
            "nothing of this Desktop's is closed or dropped"
        );
        assert_eq!(p.adopt.iter().collect::<Vec<_>>(), ["panel/theirs"]);
    }

    #[test]
    fn a_wiped_daemon_is_seeded_again_instead_of_emptying_this_desktop() {
        let agreed = e(&[("panel/a", json!(1)), ("draft/a", json!("kept"))]);
        let p = plan(&agreed, &Entries::new(), &agreed, true);
        assert_eq!(p.push.len(), 2);
        assert!(p.adopt.is_empty());
    }

    #[test]
    fn the_daemons_focus_is_shown_on_first_sight_only() {
        let remote = e(&[("focus", json!({"row": 1}))]);
        let local = e(&[("focus", json!({"row": 0}))]);
        assert_eq!(plan(&Entries::new(), &remote, &local, true).adopt.len(), 1);
        let p = plan(&Entries::new(), &remote, &local, false);
        assert_eq!(p.push, [("focus".to_owned(), Some(json!({"row": 0})))]);
    }

    #[test]
    fn a_change_made_on_one_side_only_moves_to_the_other() {
        let base = e(&[("draft/a", json!("one"))]);
        let typed_here = e(&[("draft/a", json!("two"))]);
        let p = plan(&base, &base, &typed_here, false);
        assert_eq!(p.push, [("draft/a".to_owned(), Some(json!("two")))]);
        let p = plan(&base, &typed_here, &base, false);
        assert_eq!(p.adopt.iter().collect::<Vec<_>>(), ["draft/a"]);
        assert!(p.push.is_empty());
        let p = plan(&base, &Entries::new(), &base, false);
        assert_eq!(p.adopt.iter().collect::<Vec<_>>(), ["draft/a"]);
        // Absence here is a deletion only when the user was seen removing it.
        let removed: BTreeSet<String> = ["draft/a".to_owned()].into();
        let p = reconcile(
            &fingerprints(&base),
            &base,
            &Entries::new(),
            &BTreeSet::new(),
            &removed,
            false,
        );
        assert_eq!(p.push, [("draft/a".to_owned(), None)]);
    }

    fn synced_state() -> Entries {
        e(&[
            ("layout", json!({"rows": 1})),
            ("focus", json!({"row": 0})),
            ("panel/a", json!(1)),
            ("panel/b", json!(2)),
            ("draft/a", json!("kept in the daemon")),
        ])
    }

    #[test]
    fn local_state_that_was_lost_is_shown_again_never_deleted_from_the_daemon() {
        // The snapshot is missing, corrupt, refused or empty while the record
        // of what was agreed survived: this Desktop has nothing, the daemon has
        // everything, and nobody removed anything.
        let held = synced_state();
        let p = plan(&held, &held, &Entries::new(), true);
        assert!(p.push.is_empty(), "nothing is deleted: {:?}", p.push);
        assert_eq!(
            p.adopt.iter().map(String::as_str).collect::<Vec<_>>(),
            ["draft/a", "focus", "layout", "panel/a", "panel/b"]
        );
    }

    #[test]
    fn a_truncated_snapshot_loses_only_what_the_user_was_seen_removing() {
        let held = synced_state();
        let truncated = e(&[
            ("panel/a", json!(1)),
            ("draft/a", json!("kept in the daemon")),
            ("focus", json!({"row": 0})),
            ("layout", json!({"rows": 1})),
        ]);
        let removed: BTreeSet<String> = ["panel/b".to_owned()].into();
        let p = reconcile(
            &fingerprints(&held),
            &held,
            &truncated,
            &BTreeSet::new(),
            &removed,
            true,
        );
        assert_eq!(p.push, [("panel/b".to_owned(), None)]);
        assert!(p.adopt.is_empty());
        let p = plan(&held, &held, &truncated, true);
        assert!(p.push.is_empty());
        assert_eq!(
            p.adopt.iter().collect::<Vec<_>>(),
            ["panel/b"],
            "the unexplained gap is shown again"
        );
    }

    #[test]
    fn focus_is_never_deleted_from_the_daemon() {
        let held = e(&[("focus", json!({"row": 1}))]);
        let removed: BTreeSet<String> = ["focus".to_owned()].into();
        let p = reconcile(
            &fingerprints(&held),
            &held,
            &Entries::new(),
            &BTreeSet::new(),
            &removed,
            false,
        );
        assert!(p.push.is_empty());
    }

    #[test]
    fn no_plan_deletes_more_than_its_tombstones() {
        let values = [
            None,
            Some(json!("one")),
            Some(json!("two")),
            Some(json!("three")),
        ];
        for key in ["panel/x", "draft/x", "layout", "focus"] {
            for a in &values {
                for r in &values {
                    for l in &values {
                        for tombstoned in [false, true] {
                            for protected in [false, true] {
                                for first in [false, true] {
                                    let one = |v: &Option<Value>| {
                                        v.iter()
                                            .map(|v| (key.to_owned(), v.clone()))
                                            .collect::<Entries>()
                                    };
                                    let tombstones: BTreeSet<String> =
                                        tombstoned.then(|| key.to_owned()).into_iter().collect();
                                    let protect: BTreeSet<String> =
                                        protected.then(|| key.to_owned()).into_iter().collect();
                                    let p = reconcile(
                                        &fingerprints(&one(a)),
                                        &one(r),
                                        &one(l),
                                        &protect,
                                        &tombstones,
                                        first,
                                    );
                                    for (k, v) in &p.push {
                                        assert!(
                                            v.is_some() || (tombstones.contains(k) && k != FOCUS),
                                            "{key}: a={a:?} r={r:?} l={l:?} tombstoned={tombstoned} first={first} deleted {k}"
                                        );
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_lost_agreement_record_with_good_local_state_deletes_nothing_on_either_side() {
        let local = e(&[
            ("panel/mine", json!(1)),
            ("draft/mine", json!("a")),
            ("panel/both", json!(3)),
        ]);
        let remote = e(&[
            ("panel/theirs", json!(2)),
            ("draft/theirs", json!("b")),
            ("panel/both", json!(3)),
        ]);
        let p = plan(&Entries::new(), &remote, &local, true);
        assert!(p.push.iter().all(|(_, v)| v.is_some()), "no deletion");
        assert_eq!(p.push.len(), 2, "what only this Desktop has is written");
        assert_eq!(
            p.adopt.iter().collect::<Vec<_>>(),
            ["draft/theirs", "panel/theirs"]
        );
    }

    #[test]
    fn with_both_local_state_and_the_record_lost_the_daemons_state_is_adopted_whole() {
        let remote = synced_state();
        let p = plan(&Entries::new(), &remote, &Entries::new(), true);
        assert!(p.push.is_empty());
        assert_eq!(
            p.adopt.len(),
            remote.len(),
            "everything, the focus included"
        );
    }

    #[test]
    fn a_desktop_that_lost_its_local_state_leaves_the_daemon_as_a_live_desktop_wrote_it() {
        let held = synced_state();
        let b = plan(&held, &held, &Entries::new(), true);
        assert!(
            b.push.is_empty(),
            "so A, which reads the daemon, sees no panel closed"
        );
    }

    #[test]
    fn a_draft_typed_on_both_sides_is_never_replaced_whether_or_not_it_is_focused() {
        let base = e(&[("draft/a", json!("base"))]);
        let here = e(&[("draft/a", json!("mine"))]);
        let there = e(&[("draft/a", json!("theirs"))]);
        let focused: BTreeSet<String> = ["draft/a".to_owned()].into();
        for protected in [&focused, &BTreeSet::new()] {
            let p = reconcile(
                &fingerprints(&base),
                &there,
                &here,
                protected,
                &BTreeSet::new(),
                false,
            );
            assert_eq!(p.push, [("draft/a".to_owned(), Some(json!("mine")))]);
            assert!(p.adopt.is_empty());
        }
        assert_eq!(plan(&base, &here, &here, false), Plan::default());
    }

    #[test]
    fn the_focused_composer_keeps_its_text_when_only_another_desktop_changed_it() {
        let base = e(&[("draft/a", json!("mine, already written"))]);
        let there = e(&[("draft/a", json!("theirs"))]);
        let focused: BTreeSet<String> = ["draft/a".to_owned()].into();
        let p = reconcile(
            &fingerprints(&base),
            &there,
            &base,
            &focused,
            &BTreeSet::new(),
            false,
        );
        assert_eq!(p, Plan::default());
        let p = reconcile(
            &fingerprints(&base),
            &there,
            &base,
            &BTreeSet::new(),
            &BTreeSet::new(),
            false,
        );
        assert_eq!(p.adopt.iter().collect::<Vec<_>>(), ["draft/a"]);
    }

    #[test]
    fn focus_is_every_desktops_own_so_this_desktop_never_gives_it_up() {
        let base = e(&[("focus", json!({"row": 0}))]);
        let p = plan(
            &base,
            &e(&[("focus", json!({"row": 2}))]),
            &e(&[("focus", json!({"row": 1}))]),
            false,
        );
        assert_eq!(p.push, [("focus".to_owned(), Some(json!({"row": 1})))]);
    }

    #[test]
    fn offline_edits_and_the_daemons_other_edits_both_survive_a_reconnect() {
        let base = e(&[("draft/a", json!("a")), ("draft/b", json!("b"))]);
        let local = e(&[
            ("draft/a", json!("a, edited offline")),
            ("draft/b", json!("b")),
        ]);
        let remote = e(&[
            ("draft/a", json!("a")),
            ("draft/b", json!("b, edited elsewhere")),
        ]);
        let p = plan(&base, &remote, &local, false);
        assert_eq!(
            p.push,
            [("draft/a".to_owned(), Some(json!("a, edited offline")))]
        );
        assert_eq!(p.adopt.iter().collect::<Vec<_>>(), ["draft/b"]);
    }

    #[test]
    fn numbers_compare_the_way_the_daemon_stores_them() {
        let facts = Facts {
            panels: vec![PanelFacts {
                width: 1.0 / 3.0,
                ..session("a", 0, "")
            }],
            focus: None,
        };
        let written = canonical(&entries(&facts, None));
        let text = serde_json::to_string(&written).unwrap();
        let back: Entries = serde_json::from_str(&text).unwrap();
        assert_eq!(canonical(&back), written);
    }
}
