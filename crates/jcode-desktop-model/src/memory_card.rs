use chrono::{DateTime, FixedOffset, Utc};
use serde_json::Value;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
    Recalled(Option<usize>),
    Saved,
    Updated,
    Forgot,
}

#[derive(Debug, Eq, PartialEq)]
pub struct MemoryCard {
    pub action: Action,
    pub body: Body,
}

#[derive(Debug, Eq, PartialEq)]
pub enum Body {
    Empty,
    Categories(Vec<Category>),
    Markdown(String),
}

#[derive(Debug, Eq, PartialEq)]
pub struct Category {
    pub title: String,
    pub items: Vec<MemoryItem>,
}

#[derive(Debug, Default, Eq, PartialEq)]
pub struct MemoryItem {
    pub content: String,
    pub updated_at: Option<DateTime<FixedOffset>>,
    pub chips: Vec<String>,
}

impl MemoryCard {
    pub fn injection(label: &str, detail: Option<&str>) -> Self {
        let count = label
            .strip_prefix("auto-recalled ")
            .and_then(|rest| rest.split_whitespace().next())
            .and_then(|count| count.parse().ok());
        Self::recall(count, detail.unwrap_or_default())
    }

    pub fn tool(input: &str, output: &str) -> Option<Self> {
        let input: Value = serde_json::from_str(input).ok()?;
        let field = |key| input.get(key).and_then(Value::as_str);
        let output = output.trim();
        let action = match field("action")? {
            "recall" => {
                if output.starts_with("- [")
                    || output.starts_with("# Memory\n")
                    || output.starts_with("## ")
                {
                    return Some(Self::recall(None, output));
                }
                if let Some(detail) = output.strip_prefix("Recent memories:\n") {
                    return Some(Self::recall(None, detail));
                }
                let (heading, detail) = output.split_once('\n').unwrap_or((output, ""));
                let count = heading
                    .strip_prefix("Found ")?
                    .split_whitespace()
                    .next()?
                    .parse()
                    .ok()?;
                return Some(Self::recall(Some(count), detail));
            }
            "remember"
                if output.starts_with("Remembered ")
                    || matches!(output, "Remembered." | "Saved memory") =>
            {
                Action::Saved
            }
            "tag" if output.starts_with("Tagged memory ") => Action::Updated,
            "link" if output.starts_with("Linked memories ") => Action::Updated,
            "forget" if output.starts_with("Forgot: ") => Action::Forgot,
            _ => return None,
        };
        let mut chips: Vec<_> = ["scope", "source", "id"]
            .into_iter()
            .filter_map(field)
            .map(str::to_owned)
            .collect();
        if action == Action::Saved
            && field("scope").is_none()
            && let Some((_, rest)) = output.split_once(" (")
            && let Some((scope, _)) = rest.split_once("): ")
        {
            chips.push(scope.to_owned());
        }
        if let Some(tags) = input.get("tags").and_then(Value::as_array) {
            chips.extend(tags.iter().filter_map(Value::as_str).map(str::to_owned));
        }
        let content = match action {
            Action::Saved => field("content").unwrap_or_default().trim().to_owned(),
            _ => output.to_owned(),
        };
        let category = match action {
            Action::Saved => field("category").or_else(|| field("tag")).unwrap_or("fact"),
            _ => "Memory",
        };
        Some(Self {
            action,
            body: Body::Categories(vec![Category {
                title: category_title(category).to_owned(),
                items: vec![MemoryItem {
                    content,
                    chips,
                    updated_at: None,
                }],
            }]),
        })
    }

    fn recall(count: Option<usize>, detail: &str) -> Self {
        let detail = detail.trim();
        let body = if detail.is_empty() {
            Body::Empty
        } else if let Some(categories) = parse_categories(detail) {
            Body::Categories(categories)
        } else {
            let markdown = detail
                .lines()
                .filter(|line| !line.trim_start().starts_with("<!-- updated_at:"))
                .collect::<Vec<_>>()
                .join("\n");
            Body::Markdown(markdown)
        };
        let count = count.or(match &body {
            Body::Categories(categories) => {
                Some(categories.iter().map(|group| group.items.len()).sum())
            }
            _ => None,
        });
        Self {
            action: Action::Recalled(count),
            body,
        }
    }

    pub fn label(&self) -> String {
        match self.action {
            Action::Recalled(Some(1)) => "Recalled 1 memory".to_owned(),
            Action::Recalled(Some(count)) => format!("Recalled {count} memories"),
            Action::Recalled(None) => "Recalled memories".to_owned(),
            Action::Saved => "Saved".to_owned(),
            Action::Updated => "Updated".to_owned(),
            Action::Forgot => "Forgot".to_owned(),
        }
    }

    pub fn category_counts(&self) -> String {
        let Body::Categories(categories) = &self.body else {
            return String::new();
        };
        if matches!(self.action, Action::Updated | Action::Forgot) {
            return String::new();
        }
        categories
            .iter()
            .map(|group| {
                let n = group.items.len();
                let name = match (n, group.title.as_str()) {
                    (1, "Facts") => "fact".to_owned(),
                    (1, "Preferences") => "preference".to_owned(),
                    (1, "Corrections") => "correction".to_owned(),
                    (1, "Entities") => "entity".to_owned(),
                    (_, title) => title.to_lowercase(),
                };
                format!("{n} {name}")
            })
            .collect::<Vec<_>>()
            .join(" · ")
    }
}

fn category_title(category: &str) -> &str {
    match category {
        "fact" | "facts" => "Facts",
        "pref" | "preference" | "preferences" => "Preferences",
        "correction" | "corrections" => "Corrections",
        "entity" | "entities" => "Entities",
        custom => custom.strip_prefix("custom:").unwrap_or(custom),
    }
}

fn parse_categories(detail: &str) -> Option<Vec<Category>> {
    let mut categories = Vec::<Category>::new();
    let mut section = None;
    let mut expected = 1;
    let mut current: Option<(usize, usize)> = None;
    let mut blank = false;
    for line in detail.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            blank = true;
            continue;
        }
        if trimmed == "# Memory" && categories.is_empty() && section.is_none() {
            continue;
        }
        if let Some(title) = line.strip_prefix("## ") {
            section = Some(title.trim());
            expected = 1;
            current = None;
            continue;
        }
        let entry = if let Some(title) = section {
            line.split_once(". ").and_then(|(number, content)| {
                (number.parse::<usize>().ok() == Some(expected)).then_some((title, content))
            })
        } else {
            line.strip_prefix("- [")
                .and_then(|rest| rest.split_once("] "))
        };
        if let Some((title, content)) = entry {
            if title.is_empty() || content.trim().is_empty() {
                return None;
            }
            let title = category_title(title);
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
            let items = &mut categories[index].items;
            current = Some((index, items.len()));
            items.push(MemoryItem {
                content: content.trim().to_owned(),
                ..Default::default()
            });
            expected += 1;
        } else if let Some((i, j)) = current {
            let item = &mut categories[i].items[j];
            if let Some(raw) = trimmed.strip_prefix("<!-- updated_at:") {
                item.updated_at = raw
                    .strip_suffix("-->")
                    .and_then(|raw| DateTime::parse_from_rfc3339(raw.trim()).ok());
                current = None;
            } else if let Some((_, relevance)) = line
                .strip_prefix("  id: ")
                .and_then(|metadata| metadata.split_once(" (relevance: "))
                && let Some(percent) = relevance.strip_suffix("%)")
                && percent.parse::<u16>().is_ok()
            {
                item.chips.push(format!("{percent}% match"));
                if let Some((content, tags)) = item
                    .content
                    .strip_suffix(']')
                    .and_then(|text| text.rsplit_once(" ["))
                {
                    item.chips.extend(tags.split(", ").map(str::to_owned));
                    item.content = content.to_owned();
                }
                current = None;
            } else {
                if blank {
                    item.content.push('\n');
                }
                item.content.push('\n');
                item.content.push_str(line.trim_end());
            }
        } else {
            return None;
        }
        blank = false;
    }
    (!categories.is_empty()).then_some(categories)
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

    #[test]
    fn recall_projects_sections_without_markdown_or_metadata_in_note_text() {
        let card = MemoryCard::injection(
            "auto-recalled 3 memories",
            Some(
                "# Memory\n\n## Facts\n1. First line\nsecond line\n<!-- updated_at: 2026-12-05T13:41:09.105246+00:00 -->\n\n## Entities\n1. Compiler\n\n## Build notes\n1. Run checks",
            ),
        );
        assert_eq!(card.label(), "Recalled 3 memories");
        assert_eq!(card.category_counts(), "1 fact · 1 entity · 1 build notes");
        let Body::Categories(groups) = card.body else {
            panic!("missing categories")
        };
        let note = &groups[0].items[0];
        assert_eq!(note.content, "First line\nsecond line");
        let now = "2026-12-05T14:57:45Z".parse().unwrap();
        assert_eq!(relative_time(note.updated_at.unwrap(), now), "1h ago");
    }

    #[test]
    fn recall_keeps_unrecognized_bodies_as_markdown_without_timestamp_comments() {
        let card = MemoryCard::injection(
            "auto-recalled 1 memory",
            Some("**new format**\n<!-- updated_at: invalid -->"),
        );
        assert_eq!(card.body, Body::Markdown("**new format**".into()));
    }

    #[test]
    fn tool_recall_keeps_tags_and_score_separate_from_the_note() {
        let card = MemoryCard::tool(r#"{"action":"recall"}"#, "Found 1 relevant memories for 'build':\n\n- [fact] Use mold [build, rust]\n  id: mem_1 (relevance: 92%)").unwrap();
        let Body::Categories(groups) = card.body else {
            panic!("missing categories")
        };
        assert_eq!(groups[0].items[0].content, "Use mold");
        assert_eq!(groups[0].items[0].chips, ["92% match", "build", "rust"]);
    }

    #[test]
    fn unsuccessful_updates_are_not_success_cards() {
        assert!(MemoryCard::tool(r#"{"action":"forget"}"#, "Not found: mem_1").is_none());
        assert_eq!(
            MemoryCard::tool(r#"{"action":"forget"}"#, "Forgot: mem_1")
                .unwrap()
                .label(),
            "Forgot"
        );
        assert_eq!(
            MemoryCard::tool(
                r#"{"action":"tag","id":"mem_1","tags":["rust"]}"#,
                "Tagged memory mem_1 with: rust"
            )
            .unwrap()
            .label(),
            "Updated"
        );
    }
}
