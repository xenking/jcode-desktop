use jcode_applet_types::View;
use jcode_applet_types::form::{self, Field, FieldKind, FieldValues};
use serde_json::{Number, Value};
use std::collections::BTreeSet;

#[derive(Clone, Debug, Default)]
pub(super) struct FormDraft {
    values: FieldValues,
    edited: BTreeSet<String>,
    reset_labels: BTreeSet<String>,
}

pub(super) fn fields(body: Option<&View>) -> Vec<Field<'_>> {
    body.and_then(|body| form::fields(body).ok())
        .unwrap_or_default()
}

impl FormDraft {
    pub(super) fn revise(body: Option<&View>, previous: Option<(&Self, Option<&View>)>) -> Self {
        let fields = fields(body);
        let mut next = Self {
            values: fields
                .iter()
                .filter_map(|field| Some((field.id.to_owned(), field.initial()?)))
                .collect(),
            ..Self::default()
        };
        if let Some((old, old_body)) = previous {
            next.reset_labels.clone_from(&old.reset_labels);
            for previous in self::fields(old_body) {
                if fields.contains(&previous) {
                    if let Some(value) = old.values.get(previous.id) {
                        next.values.insert(previous.id.to_owned(), value.clone());
                    } else {
                        next.values.remove(previous.id);
                    }
                    if old.edited.contains(previous.id) {
                        next.edited.insert(previous.id.to_owned());
                    }
                } else if old.edited.contains(previous.id) {
                    next.reset_labels.insert(previous.props.label.clone());
                }
            }
        }
        next
    }

    pub(super) fn set(&mut self, id: String, value: Value) {
        self.edited.insert(id.clone());
        if value.is_null() {
            self.values.remove(&id);
        } else {
            self.values.insert(id, value);
        }
    }

    pub(super) fn note_reset(&mut self, label: &str) {
        self.reset_labels.insert(label.to_owned());
    }

    pub(super) fn state(&self) -> Value {
        Value::Object(self.values.clone().into_iter().collect())
    }

    pub(super) fn notice(&self) -> Option<String> {
        (!self.reset_labels.is_empty()).then(|| {
            format!(
                "The card changed. Review these cleared answers: {}.",
                self.reset_labels
                    .iter()
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        })
    }

    pub(super) fn submission(&self, body: Option<&View>, approval: bool) -> Option<FieldValues> {
        let fields = fields(body);
        if fields.is_empty() {
            return None;
        }
        Some(
            fields
                .into_iter()
                .filter_map(|field| {
                    let mut value = self.values.get(field.id)?.clone();
                    if field.kind == FieldKind::Number
                        && let Some(text) = value.as_str()
                    {
                        if text.trim().is_empty() {
                            return None;
                        }
                        if let Ok(number) = serde_json::from_str::<Number>(text.trim()) {
                            value = Value::Number(number);
                        }
                    }
                    if approval {
                        // An unfinished or invalid optional note cannot gate a protected permission decision.
                        let mut valid =
                            form::validate_values(&[field], [(field.id.to_owned(), value)].into())
                                .ok()?;
                        value = valid.remove(field.id)?;
                    }
                    Some((field.id.to_owned(), value))
                })
                .collect(),
        )
    }
}
