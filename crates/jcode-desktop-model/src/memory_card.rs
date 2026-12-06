//! What a memory card shows, built from the daemon's structured memory
//! display. Entries never come from splitting the model-visible text: a
//! numbered list inside one memory reads exactly like the numbered entries
//! around it.
use chrono::{DateTime, FixedOffset, Utc};
use jcode_session_types::{MemoryDisplay, MemoryDisplayAction, MemoryDisplayItem};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
    /// Injected into the prompt by the memory pipeline.
    AutoRecalled,
    Recalled,
    Searched,
    Listed,
    Related,
    Saved,
    Updated,
    Forgot,
}

impl Action {
    /// Reads list what they found; writes show what changed.
    pub fn reads(self) -> bool {
        matches!(
            self,
            Self::AutoRecalled | Self::Recalled | Self::Searched | Self::Listed | Self::Related
        )
    }
}

#[derive(Debug, Eq, PartialEq)]
pub struct MemoryCard {
    action: Action,
    /// Entries read, when known. `None` only for an injection stored before
    /// entries were recorded whose label carried no count.
    count: Option<usize>,
    query: Option<String>,
    body: Body,
}

#[derive(Debug, Eq, PartialEq)]
enum Body {
    Empty,
    Categories(Vec<Category>),
    /// An injection stored before entries were recorded: its text, whole.
    Markdown(String),
}

pub enum Content<'a> {
    Categories(&'a [Category]),
    Markdown(&'a str),
}

#[derive(Debug, Eq, PartialEq)]
pub struct Category {
    pub title: String,
    pub items: Vec<MemoryItem>,
}

#[derive(Debug, Default, Eq, PartialEq)]
pub struct MemoryItem {
    /// The memory text. It is Markdown and is rendered as Markdown.
    pub content: String,
    pub updated_at: Option<DateTime<FixedOffset>>,
    pub chips: Vec<String>,
}

impl MemoryCard {
    pub fn action(&self) -> Action {
        self.action
    }

    pub fn content(&self) -> Option<Content<'_>> {
        match &self.body {
            Body::Empty => None,
            Body::Categories(categories) => Some(Content::Categories(categories)),
            Body::Markdown(markdown) => Some(Content::Markdown(markdown)),
        }
    }

    pub fn from_display(display: &MemoryDisplay) -> Self {
        let action = match display.action {
            MemoryDisplayAction::AutoRecalled => Action::AutoRecalled,
            MemoryDisplayAction::Recalled | MemoryDisplayAction::Other => Action::Recalled,
            MemoryDisplayAction::Searched => Action::Searched,
            MemoryDisplayAction::Listed => Action::Listed,
            MemoryDisplayAction::Related => Action::Related,
            MemoryDisplayAction::Saved => Action::Saved,
            MemoryDisplayAction::Tagged | MemoryDisplayAction::Linked => Action::Updated,
            MemoryDisplayAction::Forgot => Action::Forgot,
        };
        let mut categories = Vec::<Category>::new();
        for item in &display.items {
            let title = category_title(&item.category);
            let index = categories
                .iter()
                .position(|group| group.title == title)
                .unwrap_or_else(|| {
                    categories.push(Category {
                        title: title.to_owned(),
                        items: Vec::new(),
                    });
                    categories.len() - 1
                });
            categories[index].items.push(memory_item(item));
        }
        Self {
            action,
            count: Some(display.items.len()),
            query: display
                .query
                .clone()
                .filter(|query| !query.trim().is_empty()),
            body: if categories.is_empty() {
                Body::Empty
            } else {
                Body::Categories(categories)
            },
        }
    }

    /// An automatic recall stored or sent by a daemon that did not record its
    /// entries. Its text stays one Markdown body.
    pub fn injection_text(label: &str, detail: Option<&str>) -> Self {
        let count = label
            .strip_prefix("auto-recalled ")
            .and_then(|rest| rest.split_whitespace().next())
            .and_then(|count| count.parse().ok());
        let markdown = detail
            .unwrap_or_default()
            .lines()
            .filter(|line| !line.trim_start().starts_with("<!-- updated_at:"))
            .collect::<Vec<_>>()
            .join("\n");
        let markdown = markdown.trim();
        Self {
            action: Action::AutoRecalled,
            count,
            query: None,
            body: if markdown.is_empty() {
                Body::Empty
            } else {
                Body::Markdown(markdown.to_owned())
            },
        }
    }

    pub fn label(&self) -> String {
        let memories = |count: usize| {
            if count == 1 {
                "1 memory".to_owned()
            } else {
                format!("{count} memories")
            }
        };
        match (self.action, self.count) {
            (Action::AutoRecalled, Some(count)) => format!("Auto-recalled {}", memories(count)),
            (Action::AutoRecalled, None) => "Auto-recalled memories".to_owned(),
            (Action::Recalled, Some(0)) => "No memories recalled".to_owned(),
            (Action::Recalled, count) => format!("Recalled {}", memories(count.unwrap_or(0))),
            (Action::Searched, Some(0)) => "No memories found".to_owned(),
            (Action::Searched, count) => format!("Found {}", memories(count.unwrap_or(0))),
            (Action::Listed, Some(0)) => "No memories stored".to_owned(),
            (Action::Listed, count) => format!("Listed {}", memories(count.unwrap_or(0))),
            (Action::Related, Some(0)) => "No related memories".to_owned(),
            (Action::Related, count) => {
                format!("{} related", memories(count.unwrap_or(0)))
            }
            (Action::Saved, _) => "Saved".to_owned(),
            (Action::Updated, _) => "Updated".to_owned(),
            (Action::Forgot, _) => "Forgot".to_owned(),
        }
    }

    /// Secondary header text: what was asked, then what was found by kind.
    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        if let Some(query) = &self.query {
            parts.push(match self.action {
                Action::Related => format!("to {query}"),
                _ => format!("\u{201c}{query}\u{201d}"),
            });
        }
        if let Body::Categories(categories) = &self.body
            && !matches!(self.action, Action::Updated | Action::Forgot)
        {
            parts.extend(categories.iter().map(|group| {
                let n = group.items.len();
                let name = match (n, group.title.as_str()) {
                    (1, "Facts") => "fact".to_owned(),
                    (1, "Preferences") => "preference".to_owned(),
                    (1, "Corrections") => "correction".to_owned(),
                    (1, "Entities") => "entity".to_owned(),
                    (_, title) => title.to_lowercase(),
                };
                format!("{n} {name}")
            }));
        }
        parts.join(" · ")
    }
}

fn memory_item(item: &MemoryDisplayItem) -> MemoryItem {
    let mut chips = Vec::new();
    if let Some(relevance) = item.relevance {
        chips.push(format!("{relevance}% match"));
    }
    if let Some(scope) = &item.scope {
        chips.push(scope.clone());
    }
    chips.extend(item.tags.iter().cloned());
    let content = item.content.trim().to_owned();
    // A write that names only its target still says which memory it was.
    if content.is_empty() && !item.id.is_empty() {
        chips.push(item.id.clone());
    }
    MemoryItem {
        content,
        updated_at: item.updated_at.map(|at| at.fixed_offset()),
        chips,
    }
}

fn category_title(category: &str) -> &str {
    match category {
        "fact" | "facts" => "Facts",
        "pref" | "preference" | "preferences" => "Preferences",
        "correction" | "corrections" => "Corrections",
        "entity" | "entities" => "Entities",
        "" => "Memory",
        custom => custom.strip_prefix("custom:").unwrap_or(custom),
    }
}

pub fn relative_time(at: DateTime<FixedOffset>, now: DateTime<Utc>) -> String {
    let seconds = now.signed_duration_since(at).num_seconds().max(0);
    match seconds {
        0..=59 => "just now".to_owned(),
        60..=3599 => format!("{}m ago", seconds / 60),
        3600..=86399 => format!("{}h ago", seconds / 3600),
        _ => format!("{}d ago", seconds / 86400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(category: &str, content: &str) -> MemoryDisplayItem {
        MemoryDisplayItem {
            id: format!("mem_{}", content.len()),
            category: category.into(),
            content: content.into(),
            tags: Vec::new(),
            updated_at: None,
            scope: None,
            relevance: None,
        }
    }

    fn display(action: MemoryDisplayAction, items: Vec<MemoryDisplayItem>) -> MemoryDisplay {
        MemoryDisplay {
            action,
            query: None,
            items,
        }
    }

    #[test]
    fn a_numbered_list_inside_one_memory_stays_one_entry_and_the_count_is_exact() {
        let card = MemoryCard::from_display(&display(
            MemoryDisplayAction::Recalled,
            vec![
                item("fact", "Deploy order:\n1. build\n2. test\n3. ship"),
                item(
                    "fact",
                    "\u{421}\u{431}\u{43e}\u{440}\u{43a}\u{430} requires DEVELOPER_DIR",
                ),
                item("preference", "Terse replies"),
            ],
        ));
        assert_eq!(card.label(), "Recalled 3 memories");
        assert_eq!(card.summary(), "2 facts · 1 preference");
        let Body::Categories(groups) = &card.body else {
            panic!("entries")
        };
        assert_eq!(groups[0].items.len(), 2);
        assert_eq!(
            groups[0].items[0].content,
            "Deploy order:\n1. build\n2. test\n3. ship"
        );
    }

    #[test]
    fn search_list_and_an_empty_recall_are_cards_with_their_own_labels() {
        let mut search = display(
            MemoryDisplayAction::Searched,
            vec![item("fact", "Uses mold")],
        );
        search.query = Some("Desktop".into());
        let search = MemoryCard::from_display(&search);
        assert_eq!(search.label(), "Found 1 memory");
        assert_eq!(search.summary(), "\u{201c}Desktop\u{201d} · 1 fact");
        let list = MemoryCard::from_display(&display(
            MemoryDisplayAction::Listed,
            vec![item("fact", "a"), item("entity", "b")],
        ));
        assert_eq!(list.label(), "Listed 2 memories");
        let empty = MemoryCard::from_display(&display(MemoryDisplayAction::Recalled, vec![]));
        assert_eq!(empty.label(), "No memories recalled");
        assert_eq!(empty.body, Body::Empty);
    }

    #[test]
    fn entry_metadata_becomes_chips_beside_the_markdown_text() {
        let mut recalled = item("fact", "Use **mold**");
        recalled.relevance = Some(92);
        recalled.tags = vec!["build".into(), "rust".into()];
        recalled.updated_at = Some("2026-12-05T13:41:09Z".parse().unwrap());
        let card =
            MemoryCard::from_display(&display(MemoryDisplayAction::Recalled, vec![recalled]));
        let Body::Categories(groups) = &card.body else {
            panic!("entries")
        };
        let entry = &groups[0].items[0];
        assert_eq!(entry.content, "Use **mold**");
        assert_eq!(entry.chips, ["92% match", "build", "rust"]);
        let now = "2026-12-05T14:57:45Z".parse().unwrap();
        assert_eq!(relative_time(entry.updated_at.unwrap(), now), "1h ago");
    }

    #[test]
    fn writes_name_what_changed_without_read_counts() {
        let forgot =
            MemoryCard::from_display(&display(MemoryDisplayAction::Forgot, vec![item("", "")]));
        assert_eq!(forgot.label(), "Forgot");
        assert_eq!(forgot.summary(), "");
        let Body::Categories(groups) = &forgot.body else {
            panic!("entries")
        };
        assert_eq!(groups[0].items[0].chips, ["mem_0"]);
        let saved = MemoryCard::from_display(&display(
            MemoryDisplayAction::Saved,
            vec![item("preference", "Run `cargo fmt`")],
        ));
        assert_eq!(saved.label(), "Saved");
        assert_eq!(saved.summary(), "1 preference");
    }

    #[test]
    fn an_injection_without_recorded_entries_keeps_its_text_whole() {
        let card = MemoryCard::injection_text(
            "auto-recalled 1 memory",
            Some("# Memory\n\n## Facts\n1. Deploy order:\n2. build\n<!-- updated_at: x -->"),
        );
        assert_eq!(card.label(), "Auto-recalled 1 memory");
        assert_eq!(
            card.body,
            Body::Markdown("# Memory\n\n## Facts\n1. Deploy order:\n2. build".into())
        );
    }
}
