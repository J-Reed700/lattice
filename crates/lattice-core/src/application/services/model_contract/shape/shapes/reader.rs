//! Reading JSON and lead-verdict shape answers, producing both the settled
//! outcome and structured [`FieldError`] diagnostics in a single walk.

use serde_json::Value;

use super::super::super::edit::{Consistent, Content};
use super::super::super::json_diag::type_mismatch;
use super::super::super::shown::{Kind, Picked, Showing};
use super::super::document::{self, Document};
use super::super::fields::{child_path, trace, FieldErrorKind};
use super::super::{
    Authored, Ended, FieldError, Fields, Found, Led, Rows, Settled, Vocabulary, Why, Written,
};
use super::{all_unanswered, per_item, says_none};

/// Why an answer that cannot be used as a document leaves a statement unanswered.
fn unfinished(written: &Written<'_>) -> Why {
    match written.ended {
        Ended::Declined => Why::Declined,
        Ended::CutOff => Why::CutOff,
        Ended::Complete => Why::NotRead,
    }
}

/// The document an answer holds, as far as it was written.
fn open(written: &Written<'_>) -> Result<Document, Why> {
    if written.ended == Ended::Declined {
        return Err(Why::Declined);
    }
    document::read(written.text).ok_or_else(|| unfinished(written))
}

/// The document of an answer that is one statement: it must be read to its end.
fn whole(written: &Written<'_>) -> Result<Document, Why> {
    let document = open(written)?;
    if document.closed {
        Ok(document)
    } else {
        Err(unfinished(written))
    }
}

/// Why a statement the document does not hold is unanswered.
fn absent(written: &Written<'_>, document: &Document) -> Why {
    if document.closed {
        Why::Missing
    } else {
        unfinished(written)
    }
}

/// Why a field the dialect requires is not usable: a complete document that
/// lacks it broke the dialect.
fn lacking(written: &Written<'_>, document: &Document) -> Why {
    if document.closed {
        Why::NotRead
    } else {
        unfinished(written)
    }
}

/// The elements of the list field `name` that closed, also when it was the one still open.
fn listed<'d>(document: &'d Document, name: &str) -> Option<&'d [Value]> {
    match (document.fields.get(name), &document.open_list) {
        (Some(Value::Array(elements)), _) => Some(elements),
        (None, Some((open, elements))) if open == name => Some(elements),
        _ => None,
    }
}

fn read_value_and_errors<V: Authored>(
    written: &Written<'_>,
    showing: &Showing<'_>,
) -> (Settled<V>, Vec<FieldError>) {
    let document = match whole(written) {
        Ok(document) => document,
        Err(why) => return (Settled::Unanswered(why), Vec::new()),
    };
    let mut fields = Fields::of(&document.fields, showing, None);
    let settled = match V::read(&mut fields) {
        Some(value) => Settled::Answered(value),
        None => Settled::Unanswered(fields.why()),
    };
    (settled, fields.into_errors())
}

pub(in crate::application::services::model_contract::shape) fn read_value<V: Authored>(
    written: &Written<'_>,
    showing: &Showing<'_>,
) -> Settled<V> {
    read_value_and_errors(written, showing).0
}

pub(in crate::application::services::model_contract::shape) fn diagnose_value<V: Authored>(
    written: &Written<'_>,
    showing: &Showing<'_>,
) -> Vec<FieldError> {
    read_value_and_errors::<V>(written, showing).1
}

fn read_pick_and_errors<K: Kind>(
    written: &Written<'_>,
    showing: &Showing<'_>,
) -> (Settled<Option<Picked<K>>>, Vec<FieldError>) {
    let document = match open(written) {
        Ok(document) => document,
        Err(why) => return (Settled::Unanswered(why), Vec::new()),
    };
    let mut fields = Fields::of(&document.fields, showing, None);
    let settled = match fields.point_or_none::<K>("pick") {
        Some(picked) => Settled::Answered(picked),
        None if document.fields.get("pick").is_none() => {
            Settled::Unanswered(lacking(written, &document))
        }
        None => Settled::Unanswered(fields.why()),
    };
    (settled, fields.into_errors())
}

pub(in crate::application::services::model_contract::shape) fn read_pick<K: Kind>(
    written: &Written<'_>,
    showing: &Showing<'_>,
) -> Settled<Option<Picked<K>>> {
    read_pick_and_errors(written, showing).0
}

pub(in crate::application::services::model_contract::shape) fn diagnose_pick<K: Kind>(
    written: &Written<'_>,
    showing: &Showing<'_>,
) -> Vec<FieldError> {
    read_pick_and_errors::<K>(written, showing).1
}

fn read_pick_some_and_errors<K: Kind>(
    written: &Written<'_>,
    showing: &Showing<'_>,
) -> (Settled<Vec<Picked<K>>>, Vec<FieldError>) {
    let document = match whole(written) {
        Ok(document) => document,
        Err(why) => return (Settled::Unanswered(why), Vec::new()),
    };
    let mut fields = Fields::of(&document.fields, showing, None);
    let settled = match fields.check_handles::<K>("picks", document.fields.get("picks")) {
        Some(picked) => Settled::Answered(picked),
        None => Settled::Unanswered(fields.why()),
    };
    (settled, fields.into_errors())
}

pub(in crate::application::services::model_contract::shape) fn read_pick_some<K: Kind>(
    written: &Written<'_>,
    showing: &Showing<'_>,
) -> Settled<Vec<Picked<K>>> {
    read_pick_some_and_errors(written, showing).0
}

pub(in crate::application::services::model_contract::shape) fn diagnose_pick_some<K: Kind>(
    written: &Written<'_>,
    showing: &Showing<'_>,
) -> Vec<FieldError> {
    read_pick_some_and_errors::<K>(written, showing).1
}

fn read_new_and_errors<V: Authored>(
    written: &Written<'_>,
    showing: &Showing<'_>,
) -> (Found<V>, Vec<FieldError>) {
    let document = match open(written) {
        Ok(document) => document,
        Err(why) => {
            return (
                Found {
                    items: Vec::new(),
                    rest: Some(why),
                    left_out: 0,
                    unread_why: None,
                },
                Vec::new(),
            );
        }
    };
    let Some(elements) = listed(&document, "items") else {
        return (
            Found {
                items: Vec::new(),
                rest: Some(lacking(written, &document)),
                left_out: 0,
                unread_why: None,
            },
            Vec::new(),
        );
    };
    let mut items = Vec::with_capacity(elements.len());
    let mut unread = None;
    let mut errors = Vec::new();
    for (place, element) in elements.iter().enumerate() {
        let item_path = format!("items[{place}]");
        if let Some(object) = element.as_object() {
            let mut fields = Fields::of_path(object, showing, None, item_path).placed(place);
            match V::read(&mut fields) {
                Some(item) => items.push(item),
                None => {
                    trace("unread-item", None);
                    if unread.is_none() {
                        unread = Some(fields.why());
                    }
                }
            }
            errors.extend(fields.into_errors());
        } else {
            trace("unread-item", None);
            if unread.is_none() {
                unread = Some(Why::NotRead);
            }
            errors.push(FieldError::new(
                item_path,
                FieldErrorKind::TypeMismatch,
                type_mismatch("object", element),
            ));
        }
    }
    let left_out = elements.len().saturating_sub(items.len());
    (
        Found {
            items,
            rest: (!document.closed).then(|| unfinished(written)),
            left_out,
            unread_why: unread,
        },
        errors,
    )
}

pub(in crate::application::services::model_contract::shape) fn read_new<V: Authored>(
    written: &Written<'_>,
    showing: &Showing<'_>,
) -> Found<V> {
    read_new_and_errors(written, showing).0
}

pub(in crate::application::services::model_contract::shape) fn diagnose_new<V: Authored>(
    written: &Written<'_>,
    showing: &Showing<'_>,
) -> Vec<FieldError> {
    read_new_and_errors::<V>(written, showing).1
}

/// The entries of the list field `list_name` that name a shown `K` under `key`,
/// each read under that item, whether every element of the list was placed,
/// and every field-level diagnostic encountered along the way.
fn read_entries<K: Kind, V: Authored>(
    elements: &[Value],
    list_name: &str,
    key: &str,
    dropped: &'static str,
    showing: &Showing<'_>,
) -> (Rows<K, V>, bool, Vec<FieldError>) {
    let mut entries = Vec::with_capacity(elements.len());
    let mut all_placed = true;
    let mut errors = Vec::new();
    for (place, element) in elements.iter().enumerate() {
        let entry_path = format!("{list_name}[{place}]");
        let Some(object) = element.as_object() else {
            trace("unread-item", None);
            all_placed = false;
            errors.push(FieldError::new(
                entry_path,
                FieldErrorKind::TypeMismatch,
                type_mismatch("object", element),
            ));
            continue;
        };
        let key_path = child_path(&entry_path, key);
        let Some(handle) = object.get(key).and_then(Value::as_str) else {
            trace("unread-item", None);
            all_placed = false;
            let (kind, msg) = match object.get(key) {
                Some(other) => (FieldErrorKind::TypeMismatch, type_mismatch("string", other)),
                None => (
                    FieldErrorKind::MissingField,
                    format!("missing required \"{key}\" handle"),
                ),
            };
            errors.push(FieldError::new(key_path, kind, msg));
            continue;
        };
        let mut fields = Fields::of_path(object, showing, None, entry_path.clone()).placed(place);
        let Some(item) = fields.resolved_at::<K>(key_path, handle) else {
            trace(dropped, Some(handle));
            all_placed = false;
            errors.extend(fields.into_errors());
            continue;
        };
        let mut item_fields =
            Fields::of_path(object, showing, Some(item.handle.name()), entry_path).placed(place);
        let settled = match V::read(&mut item_fields) {
            Some(value) => Settled::Answered(value),
            None => Settled::Unanswered(item_fields.why()),
        };
        errors.extend(item_fields.into_errors());
        entries.push((item, settled));
    }
    (entries, all_placed, errors)
}

fn read_each_and_errors<K: Kind, V: Authored + PartialEq>(
    written: &Written<'_>,
    showing: &Showing<'_>,
) -> (Rows<K, V>, Vec<FieldError>) {
    let shown = showing.shown::<K>();
    let document = match open(written) {
        Ok(document) => document,
        Err(why) => return (all_unanswered(shown, &why), Vec::new()),
    };
    let Some(elements) = listed(&document, "entries") else {
        return (
            all_unanswered(shown, &lacking(written, &document)),
            Vec::new(),
        );
    };
    let (entries, _, errors) =
        read_entries::<K, V>(elements, "entries", "of", "unplaced-entry", showing);
    let none = absent(written, &document);
    let rows = per_item(shown, entries, |joined| {
        joined.unwrap_or_else(|| Settled::Unanswered(none.clone()))
    });
    (rows, errors)
}

pub(in crate::application::services::model_contract::shape) fn read_each<
    K: Kind,
    V: Authored + PartialEq,
>(
    written: &Written<'_>,
    showing: &Showing<'_>,
) -> Rows<K, V> {
    read_each_and_errors(written, showing).0
}

pub(in crate::application::services::model_contract::shape) fn diagnose_each<
    K: Kind,
    V: Authored + PartialEq,
>(
    written: &Written<'_>,
    showing: &Showing<'_>,
) -> Vec<FieldError> {
    read_each_and_errors::<K, V>(written, showing).1
}

fn read_flagged_and_errors<K: Kind, V: Authored + PartialEq>(
    written: &Written<'_>,
    showing: &Showing<'_>,
) -> (Rows<K, Option<V>>, Vec<FieldError>) {
    let shown = showing.shown::<K>();
    let document = match open(written) {
        Ok(document) => document,
        Err(why) => return (all_unanswered(shown, &why), Vec::new()),
    };
    let Some(elements) = listed(&document, "marks") else {
        return (
            all_unanswered(shown, &lacking(written, &document)),
            Vec::new(),
        );
    };
    let (marks, all_placed, errors) =
        read_entries::<K, V>(elements, "marks", "at", "dropped-mark", showing);
    let unmarked = if !document.closed {
        Some(unfinished(written))
    } else if !all_placed {
        Some(Why::Unplaced)
    } else {
        None
    };
    let rows = per_item(shown, marks, |joined| match joined {
        Some(Settled::Answered(value)) => Settled::Answered(Some(value)),
        Some(Settled::Unanswered(why)) => Settled::Unanswered(why),
        None => match &unmarked {
            Some(why) => Settled::Unanswered(why.clone()),
            None => Settled::Answered(None),
        },
    });
    (rows, errors)
}

pub(in crate::application::services::model_contract::shape) fn read_flagged<
    K: Kind,
    V: Authored + PartialEq,
>(
    written: &Written<'_>,
    showing: &Showing<'_>,
) -> Rows<K, Option<V>> {
    read_flagged_and_errors(written, showing).0
}

pub(in crate::application::services::model_contract::shape) fn diagnose_flagged<
    K: Kind,
    V: Authored + PartialEq,
>(
    written: &Written<'_>,
    showing: &Showing<'_>,
) -> Vec<FieldError> {
    read_flagged_and_errors::<K, V>(written, showing).1
}

fn read_change_and_errors<K: Kind, W: Content>(
    written: &Written<'_>,
    showing: &Showing<'_>,
) -> (Settled<Consistent<K, W>>, Vec<FieldError>) {
    let document = match whole(written) {
        Ok(document) => document,
        Err(why) => return (Settled::Unanswered(why), Vec::new()),
    };
    let mut fields = Fields::of(&document.fields, showing, None);
    let settled = match fields.change_object::<K, W>(&document.fields) {
        Some(change) => Settled::Answered(change),
        None => Settled::Unanswered(fields.why()),
    };
    (settled, fields.into_errors())
}

pub(in crate::application::services::model_contract::shape) fn read_change<K: Kind, W: Content>(
    written: &Written<'_>,
    showing: &Showing<'_>,
) -> Settled<Consistent<K, W>> {
    read_change_and_errors(written, showing).0
}

pub(in crate::application::services::model_contract::shape) fn diagnose_change<
    K: Kind,
    W: Content,
>(
    written: &Written<'_>,
    showing: &Showing<'_>,
) -> Vec<FieldError> {
    read_change_and_errors::<K, W>(written, showing).1
}

pub(in crate::application::services::model_contract::shape) fn read_lead<W: Vocabulary, K: Kind>(
    written: &Written<'_>,
    showing: &Showing<'_>,
) -> Settled<Led<W, K>> {
    match written.ended {
        Ended::Declined => return Settled::Unanswered(Why::Declined),
        Ended::CutOff => return Settled::Unanswered(Why::CutOff),
        Ended::Complete => {}
    }
    let text = written.text;
    let lead = text.trim_start();
    let word_end = lead.find(char::is_whitespace).unwrap_or(lead.len());
    let word = lead
        .get(..word_end)
        .unwrap_or_default()
        .trim_end_matches(['.', ':', ',']);
    let Some((_, verdict)) = W::WORDS.iter().find(|(candidate, _)| *candidate == word) else {
        return Settled::Unanswered(Why::NotRead);
    };
    let after_word = text
        .len()
        .saturating_sub(lead.len())
        .saturating_add(word_end);
    let mut offset = 0usize;
    let mut last: Option<(usize, &str)> = None;
    for line in text.split_inclusive('\n') {
        if !line.trim().is_empty() {
            last = Some((offset, line));
        }
        offset = offset.saturating_add(line.len());
    }
    let Some((line_start, line)) = last.filter(|(start, _)| *start >= after_word) else {
        return Settled::Unanswered(Why::Unplaced);
    };
    let pointer = if says_none(line) {
        None
    } else {
        match showing.resolve::<K>(line.trim()) {
            Some(picked) => Some(picked),
            None => return Settled::Unanswered(Why::Unplaced),
        }
    };
    let between = text
        .get(after_word..line_start)
        .unwrap_or_default()
        .trim()
        .to_owned();
    Settled::Answered(Led {
        verdict: *verdict,
        text: between,
        pointer,
    })
}
