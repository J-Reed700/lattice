//! Reading the fields of one statement: every accessor is total, and a
//! pointer is used only after it resolved against what the request shows.

use serde_json::{Map, Value};

use super::super::edit::{consistent, Anchor, Change, Consistent, Content};
use super::super::shown::{Kind, Name, Picked, Showing};
use super::{Authored, Union, Vocabulary, Why};

/// Where the model wrote an entry among everything it answered to one question: an entry of a
/// later request comes after every entry of an earlier one, and the entries of one answer keep
/// the order of their list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Place {
    pub(super) request: usize,
    pub(super) entry: usize,
}

/// One structured field-level problem found while reading a model answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldError {
    pub path: String,
    pub message: String,
}

impl FieldError {
    /// Formats this error with its JSON path, or its message alone at root.
    pub fn format(&self) -> String {
        if self.path.is_empty() {
            self.message.clone()
        } else {
            format!("{}: {}", self.path, self.message)
        }
    }
}

/// Joins a field segment onto a JSON path (`""` + `"cites"` -> `"cites"`,
/// `"ideas[0]"` + `"sections"` -> `"ideas[0].sections"`).
fn child_path(parent: &str, segment: &str) -> String {
    if parent.is_empty() {
        segment.to_owned()
    } else {
        format!("{parent}.{segment}")
    }
}

fn json_type_name(value: &Value) -> &'static str {
    match value {
        Value::Object(_) => "object",
        Value::Array(_) => "array",
        Value::String(_) => "string",
        Value::Bool(_) => "boolean",
        Value::Number(n) if n.as_i64().is_some() || n.as_u64().is_some() => "integer",
        Value::Number(_) => "number",
        Value::Null => "null",
    }
}

fn format_handle_sample(handles: &[String]) -> String {
    if handles.is_empty() {
        return "none shown".to_owned();
    }
    let head: Vec<&str> = handles.iter().take(6).map(String::as_str).collect();
    if handles.len() > 6 {
        format!("{} ... ({} total)", head.join(", "), handles.len())
    } else {
        head.join(", ")
    }
}

/// The fields of one statement as the model wrote them. An accessor returns
/// `None` when its field cannot be used and records why; the first reason
/// recorded is the statement's, while `errors` accumulates every field error.
pub struct Fields<'r, 's> {
    pub(in super::super) object: &'r serde_json::Map<String, serde_json::Value>,
    pub(in super::super) showing: &'r Showing<'s>,
    /// The item the statement is an entry of, when it is one.
    pub(in super::super) item: Option<&'r Name>,
    pub(super) why: Option<Why>,
    errors: Vec<FieldError>,
    /// Evidence pointers that did not resolve: traced, and they cost nothing else.
    pub(super) lost_cites: usize,
    place: usize,
    path: String,
}

impl<'r, 's> Fields<'r, 's> {
    pub(in super::super) fn of(
        object: &'r serde_json::Map<String, serde_json::Value>,
        showing: &'r Showing<'s>,
        item: Option<&'r Name>,
    ) -> Self {
        Self::of_path(object, showing, item, String::new())
    }

    pub(in super::super) fn of_path(
        object: &'r serde_json::Map<String, serde_json::Value>,
        showing: &'r Showing<'s>,
        item: Option<&'r Name>,
        path: String,
    ) -> Self {
        Self {
            object,
            showing,
            item,
            why: None,
            errors: Vec::new(),
            lost_cites: 0,
            place: 0,
            path,
        }
    }

    pub(super) fn placed(mut self, place: usize) -> Self {
        self.place = place;
        self
    }

    /// Every structured field-level error accumulated while reading this statement.
    pub fn errors(&self) -> &[FieldError] {
        &self.errors
    }

    pub(in super::super) fn into_errors(self) -> Vec<FieldError> {
        self.errors
    }

    /// Where the model wrote this entry: a contract that asks for an order reads it here.
    pub fn place(&self) -> Place {
        Place {
            request: self.showing.request(),
            entry: self.place,
        }
    }

    /// Why the statement is unanswered, once an accessor returned `None`.
    pub(super) fn why(&self) -> Why {
        self.why.clone().unwrap_or(Why::NotRead)
    }

    /// Text the model authored. Never scanned and never edited by the app.
    pub fn text(&mut self, name: &'static str) -> Option<String> {
        self.string(name).map(str::to_owned)
    }

    /// The meaning of the word written in `name`.
    pub fn word<W: Vocabulary>(&mut self, name: &'static str) -> Option<W> {
        let written = self.string(name)?;
        match W::WORDS.iter().find(|(word, _)| *word == written) {
            Some((_, meaning)) => Some(*meaning),
            None => {
                let allowed: Vec<String> = W::WORDS
                    .iter()
                    .map(|(word, _)| format!("\"{word}\""))
                    .collect();
                self.fail_at(
                    self.field_path(name),
                    format!(
                        "value \"{written}\" is not an allowed word (expected one of: {})",
                        allowed.join(", ")
                    ),
                    Why::NotRead,
                )
            }
        }
    }

    /// The whole number written in `name`.
    pub fn number(&mut self, name: &'static str) -> Option<u32> {
        let Some(value) = self.value(name) else {
            return self.fail_at(
                self.field_path(name),
                "missing required integer field",
                Why::NotRead,
            );
        };
        let written = value.as_u64().and_then(|n| u32::try_from(n).ok());
        match written {
            Some(number) => Some(number),
            None => self.fail_at(
                self.field_path(name),
                format!("expected a non-negative integer, got {value}"),
                Why::NotRead,
            ),
        }
    }

    /// The shown `K` the field points at. Unresolved: `Why::Unplaced`.
    pub fn point<K: Kind>(&mut self, name: &'static str) -> Option<Picked<K>> {
        let written = self.string(name)?;
        self.resolved_at(self.field_path(name), written)
    }

    /// The shown `K` the field points at, or `Some(None)` for `"none"`.
    pub fn point_or_none<K: Kind>(&mut self, name: &'static str) -> Option<Option<Picked<K>>> {
        let written = self.string(name)?;
        if written == "none" {
            return Some(None);
        }
        self.resolved_at(self.field_path(name), written).map(Some)
    }

    /// The own thing of the entry's item the field points at. A label the
    /// item does not have names nothing: `Why::Unplaced`.
    pub fn own<C: Kind>(&mut self, name: &'static str) -> Option<Picked<C>> {
        let item = self.item()?;
        let written = self.string(name)?;
        self.resolved_own_at(self.field_path(name), item, written)
    }

    pub fn own_or_none<C: Kind>(&mut self, name: &'static str) -> Option<Option<Picked<C>>> {
        let item = self.item()?;
        let written = self.string(name)?;
        if written == "none" {
            return Some(None);
        }
        self.resolved_own_at(self.field_path(name), item, written)
            .map(Some)
    }

    /// The cites that resolve, each once. One that does not is not a cite: it
    /// is counted for the trace and the statement stands with the cites it has left.
    pub fn cite<K: Kind>(&mut self, name: &'static str) -> Vec<Picked<K>> {
        let showing = self.showing;
        self.cited(name, |written| showing.resolve::<K>(written))
    }

    /// The cites that resolve, each once, and at least one whenever the request shows a `K`: with none,
    /// the statement is refused and the model is told why.
    pub fn cite_some<K: Kind>(&mut self, name: &'static str) -> Option<Vec<Picked<K>>> {
        let cites = self.cite::<K>(name);
        self.require_some(name, cites, std::iter::empty())
    }

    /// Requires at least one valid `K` cite when the request shows any `K`,
    /// recovering from deduplicated `fallback` handles when `cites` is empty.
    pub fn require_some<K: Kind>(
        &mut self,
        name: &'static str,
        mut cites: Vec<Picked<K>>,
        fallback: impl IntoIterator<Item = Picked<K>>,
    ) -> Option<Vec<Picked<K>>> {
        if cites.is_empty() {
            for picked in fallback {
                if !cites.contains(&picked) {
                    cites.push(picked);
                }
            }
        }
        if cites.is_empty() && !self.showing.shown::<K>().is_empty() {
            let field_path = self.field_path(name);
            let hint = self
                .showing
                .shown::<K>()
                .first()
                .map(|first| format!(" Use shown handles such as {}.", first.handle))
                .unwrap_or_default();
            let msg = if self.path.is_empty() {
                format!("{name} names none of the things shown: name at least one.")
            } else {
                format!("{field_path} names none of the things shown: name at least one.{hint}")
            };
            self.push_error(
                field_path,
                format!("names none of the things shown: name at least one.{hint}"),
            );
            return self.fail(Why::Refused(msg));
        }
        Some(cites)
    }

    /// Every shown `K`, each once, in the order the model wrote them.
    pub fn order<K: Kind>(&mut self, name: &'static str) -> Option<Vec<Picked<K>>> {
        let list_path = self.field_path(name);
        let object = self.object;
        let written = self.strings_at(&list_path, object, name)?;
        let mut order: Vec<Picked<K>> = Vec::with_capacity(written.len());
        let mut ok = true;
        for (index, handle) in written.iter().enumerate() {
            match self.resolved_at::<K>(format!("{list_path}[{index}]"), handle) {
                Some(picked) => order.push(picked),
                None => ok = false,
            }
        }
        if !ok {
            return None;
        }
        for (at, picked) in order.iter().enumerate() {
            if order.iter().take(at).any(|earlier| earlier == picked) {
                let why = Why::Contradicted(format!("The order holds {} twice.", picked.handle));
                self.record_error(
                    format!("{list_path}[{at}]"),
                    format!("duplicate handle {}", picked.handle),
                    why,
                );
                ok = false;
            }
        }
        for shown in self.showing.shown::<K>() {
            if !order.contains(&shown) {
                let why = Why::Contradicted(format!("The order lacks {}.", shown.handle));
                self.record_error(
                    list_path.clone(),
                    format!("missing shown handle {}", shown.handle),
                    why,
                );
                ok = false;
            }
        }
        ok.then_some(order)
    }

    pub fn cite_own<C: Kind>(&mut self, name: &'static str) -> Vec<Picked<C>> {
        let Some(item) = self.item() else {
            return Vec::new();
        };
        let showing = self.showing;
        self.cited(name, |written| showing.resolve_under::<C>(item, written))
    }

    pub fn group<V: Authored>(&mut self, name: &'static str) -> Option<V> {
        let field_path = self.field_path(name);
        let object = match self.value(name) {
            Some(Value::Object(object)) => object,
            Some(other) => {
                return self.fail_at(
                    field_path,
                    format!("expected \"object\", got {}", json_type_name(other)),
                    Why::NotRead,
                );
            }
            None => {
                return self.fail_at(field_path, "missing required object field", Why::NotRead);
            }
        };
        self.nested(object, child_path(&self.path, name))
    }

    /// The new things of a nested list. Nested in a statement, the list
    /// settles with it: one item that cannot be read leaves the statement unanswered.
    pub fn list<V: Authored>(&mut self, name: &'static str) -> Option<Vec<V>> {
        let list_path = self.field_path(name);
        let elements = match self.value(name) {
            Some(Value::Array(elements)) => elements,
            Some(other) => {
                return self.fail_at(
                    list_path,
                    format!("expected \"array\", got {}", json_type_name(other)),
                    Why::NotRead,
                );
            }
            None => {
                return self.fail_at(list_path, "missing required array field", Why::NotRead);
            }
        };
        let mut read = Vec::with_capacity(elements.len());
        let mut failed = false;
        for (index, element) in elements.iter().enumerate() {
            let item_path = format!("{list_path}[{index}]");
            let Some(object) = element.as_object() else {
                self.record_error(
                    item_path,
                    format!("expected \"object\", got {}", json_type_name(element)),
                    Why::NotRead,
                );
                failed = true;
                continue;
            };
            match self.nested::<V>(object, item_path) {
                Some(value) => read.push(value),
                None => failed = true,
            }
        }
        (!failed).then_some(read)
    }

    /// One value for each own thing of the entry's item, in the order shown.
    /// Lacking one of them, or holding entries that differ for one, the
    /// statement is unanswered.
    pub fn each_own<C: Kind, V: Authored + PartialEq>(
        &mut self,
        name: &'static str,
    ) -> Option<Vec<(Picked<C>, V)>> {
        let item = self.item()?;
        let list_path = self.field_path(name);
        let entries = match self.value(name) {
            Some(Value::Array(entries)) => entries,
            Some(other) => {
                return self.fail_at(
                    list_path,
                    format!("expected \"array\", got {}", json_type_name(other)),
                    Why::NotRead,
                );
            }
            None => {
                return self.fail_at(list_path, "missing required array field", Why::NotRead);
            }
        };
        let mut read: Vec<(Picked<C>, V)> = Vec::new();
        let mut failed = false;
        for (index, entry) in entries.iter().enumerate() {
            let entry_path = format!("{list_path}[{index}]");
            let Some(object) = entry.as_object() else {
                self.record_error(
                    entry_path,
                    format!("expected \"object\", got {}", json_type_name(entry)),
                    Why::NotRead,
                );
                failed = true;
                continue;
            };
            let Some(written) = object.get("of").and_then(Value::as_str) else {
                let msg = match object.get("of") {
                    Some(other) => format!("expected \"string\", got {}", json_type_name(other)),
                    None => "missing required \"of\" handle".to_owned(),
                };
                self.record_error(child_path(&entry_path, "of"), msg, Why::NotRead);
                failed = true;
                continue;
            };
            let Some(own) = self.showing.resolve_under::<C>(item, written) else {
                trace("unplaced-entry", Some(written));
                continue;
            };
            let Some(value) = self.nested::<V>(object, entry_path.clone()) else {
                failed = true;
                continue;
            };
            match read.iter().find(|(held, _)| *held == own) {
                Some((_, first)) if *first != value => {
                    let why =
                        Why::Contradicted(format!("{} has two entries that differ.", own.handle));
                    self.record_error(
                        entry_path,
                        format!("{} has conflicting entries", own.handle),
                        why,
                    );
                    failed = true;
                }
                Some(_) => {}
                None => read.push((own, value)),
            }
        }
        if failed {
            return None;
        }
        let mut ordered = Vec::with_capacity(read.len());
        let mut missing = false;
        for shown in self.showing.shown_under::<C>(item) {
            match read.iter().position(|(held, _)| *held == shown) {
                Some(at) => ordered.push(read.swap_remove(at)),
                None => {
                    self.record_error(
                        list_path.clone(),
                        format!("missing entry for own handle {}", shown.handle),
                        Why::Missing,
                    );
                    missing = true;
                }
            }
        }
        (!missing).then_some(ordered)
    }

    /// A nested change, read whole and checked for consistency.
    pub fn change<K: Kind, W: Content>(&mut self, name: &'static str) -> Option<Consistent<K, W>> {
        let base = self.field_path(name);
        let object = match self.value(name) {
            Some(Value::Object(object)) => object,
            Some(other) => {
                return self.fail_at(
                    base,
                    format!("expected \"object\", got {}", json_type_name(other)),
                    Why::NotRead,
                );
            }
            None => return self.fail_at(base, "missing required object field", Why::NotRead),
        };
        self.change_object_at(&base, object, true)
    }

    /// A nested change whose inserts and moves never anchor at `"start"`: a written `"start"` is a pointer
    /// that does not resolve.
    pub fn change_after<K: Kind, W: Content>(
        &mut self,
        name: &'static str,
    ) -> Option<Consistent<K, W>> {
        let base = self.field_path(name);
        let object = match self.value(name) {
            Some(Value::Object(object)) => object,
            Some(other) => {
                return self.fail_at(
                    base,
                    format!("expected \"object\", got {}", json_type_name(other)),
                    Why::NotRead,
                );
            }
            None => return self.fail_at(base, "missing required object field", Why::NotRead),
        };
        self.change_object_at(&base, object, false)
    }

    pub fn one_of<U: Union>(&mut self, name: &'static str) -> Option<U> {
        let field_path = self.field_path(name);
        let (object, variant_path) = match self.value(name) {
            Some(Value::Object(object)) => (object, field_path),
            Some(other) => {
                return self.fail_at(
                    field_path,
                    format!("expected \"object\", got {}", json_type_name(other)),
                    Why::NotRead,
                );
            }
            // Backends that do not grammar-constrain nested `anyOf` wrappers
            // sometimes emit the tagged union fields directly on the enclosing
            // object (e.g. `{"kind": "usedBeforeTaught", ...}` instead of
            // `{"finding": {"kind": "usedBeforeTaught", ...}}`). Accept the
            // enclosing object when it carries a valid variant tag for `U`.
            None if self
                .object
                .get("kind")
                .and_then(Value::as_str)
                .is_some_and(|tag| U::forms().iter().any(|(known, _)| *known == tag)) =>
            {
                // Read from whole replies only (never streamed text); a
                // diagnostics re-read of a failed reply may repeat it.
                tracing::warn!(
                    target: "lattice::structured_output_recovery",
                    field = name,
                    "accepted a tagged union written without its wrapper object"
                );
                (self.object, self.path.clone())
            }
            None => {
                return self.fail_at(field_path, "missing required variant object", Why::NotRead);
            }
        };
        let kind_path = child_path(&variant_path, "kind");
        let Some(kind) = object.get("kind").and_then(Value::as_str) else {
            let msg = match object.get("kind") {
                Some(other) => format!("expected \"string\", got {}", json_type_name(other)),
                None => "missing required variant \"kind\" field".to_owned(),
            };
            return self.fail_at(kind_path, msg, Why::NotRead);
        };
        let forms = U::forms();
        if !forms.iter().any(|(tag, _)| *tag == kind) {
            let allowed: Vec<&str> = forms.iter().map(|(tag, _)| *tag).collect();
            return self.fail_at(
                kind_path,
                format!(
                    "value \"{kind}\" is not an allowed variant kind (allowed: {})",
                    allowed.join(", ")
                ),
                Why::NotRead,
            );
        }
        let mut inner = Fields::of_path(object, self.showing, self.item, variant_path);
        let read = U::read(kind, &mut inner);
        self.absorb(&inner, read)
    }

    /// The change an object holds: its four lists, each pointer resolved, then
    /// checked by [`consistent`].
    pub(super) fn change_object<K: Kind, W: Content>(
        &mut self,
        object: &Map<String, Value>,
        start: bool,
    ) -> Option<Consistent<K, W>> {
        let base = self.path.clone();
        self.change_object_at(&base, object, start)
    }

    fn change_object_at<K: Kind, W: Content>(
        &mut self,
        base: &str,
        object: &Map<String, Value>,
        start: bool,
    ) -> Option<Consistent<K, W>> {
        let mut change = Change {
            replace: Vec::new(),
            insert: Vec::new(),
            remove: Vec::new(),
            moved: Vec::new(),
        };
        let replace_path = child_path(base, "replace");
        for (index, entry) in self
            .entries_at(&replace_path, object, "replace")?
            .into_iter()
            .enumerate()
        {
            let entry_path = format!("{replace_path}[{index}]");
            let at = self.shown_at_path::<K>(&child_path(&entry_path, "at"), entry, "at")?;
            let with = self.content_at::<W>(&child_path(&entry_path, "with"), entry)?;
            change.replace.push((at, with));
        }
        let insert_path = child_path(base, "insert");
        for (index, entry) in self
            .entries_at(&insert_path, object, "insert")?
            .into_iter()
            .enumerate()
        {
            let entry_path = format!("{insert_path}[{index}]");
            let after =
                self.anchor_path::<K>(&child_path(&entry_path, "after"), entry, "after", start)?;
            let with = self.content_at::<W>(&child_path(&entry_path, "with"), entry)?;
            change.insert.push((after, with));
        }
        let remove_path = child_path(base, "remove");
        for (index, written) in self
            .strings_at(&remove_path, object, "remove")?
            .into_iter()
            .enumerate()
        {
            change
                .remove
                .push(self.resolved_at::<K>(format!("{remove_path}[{index}]"), written)?);
        }
        let move_path = child_path(base, "move");
        for (index, entry) in self
            .entries_at(&move_path, object, "move")?
            .into_iter()
            .enumerate()
        {
            let entry_path = format!("{move_path}[{index}]");
            let at = self.shown_at_path::<K>(&child_path(&entry_path, "at"), entry, "at")?;
            let after =
                self.anchor_path::<K>(&child_path(&entry_path, "after"), entry, "after", start)?;
            change.moved.push((at, after));
        }
        match consistent(change) {
            Ok(change) => Some(change),
            Err(contradiction) => {
                let told = contradiction.told();
                self.fail_at(base.to_owned(), told.clone(), Why::Contradicted(told))
            }
        }
    }

    pub(in super::super) fn check_handles<K: Kind>(&mut self, list_path: &str, value: &Value) {
        let Some(elements) = value.as_array() else {
            self.record_error(
                list_path.to_owned(),
                format!("expected \"array\", got {}", json_type_name(value)),
                Why::NotRead,
            );
            return;
        };
        for (index, element) in elements.iter().enumerate() {
            let item_path = format!("{list_path}[{index}]");
            match element.as_str() {
                Some(handle) => {
                    let _ = self.resolved_at::<K>(item_path, handle);
                }
                None => {
                    self.record_error(
                        item_path,
                        format!("expected \"string\", got {}", json_type_name(element)),
                        Why::NotRead,
                    );
                }
            }
        }
    }

    fn field_path(&self, name: &str) -> String {
        child_path(&self.path, name)
    }

    fn push_error(&mut self, path: impl Into<String>, message: impl Into<String>) {
        let path = path.into();
        let message = message.into();
        if !self
            .errors
            .iter()
            .any(|existing| existing.path == path && existing.message == message)
        {
            self.errors.push(FieldError { path, message });
        }
    }

    fn record_error(&mut self, path: impl Into<String>, message: impl Into<String>, why: Why) {
        self.push_error(path, message);
        if self.why.is_none() {
            self.why = Some(why);
        }
    }

    /// Records a path-qualified field error and records `why` when none is held yet.
    fn fail_at<T>(
        &mut self,
        path: impl Into<String>,
        message: impl Into<String>,
        why: Why,
    ) -> Option<T> {
        self.record_error(path, message, why);
        None
    }

    /// Records why the statement is unanswered, unless a reason is already recorded.
    fn fail<T>(&mut self, why: Why) -> Option<T> {
        if self.why.is_none() {
            self.why = Some(why);
        }
        None
    }

    fn value(&self, name: &str) -> Option<&'r Value> {
        let object = self.object;
        object.get(name)
    }

    fn string(&mut self, name: &str) -> Option<&'r str> {
        match self.value(name) {
            Some(Value::String(written)) => Some(written.as_str()),
            Some(other) => self.fail_at(
                self.field_path(name),
                format!("expected \"string\", got {}", json_type_name(other)),
                Why::NotRead,
            ),
            None => self.fail_at(
                self.field_path(name),
                "missing required string field",
                Why::NotRead,
            ),
        }
    }

    fn item(&mut self) -> Option<&'r Name> {
        match self.item {
            Some(item) => Some(item),
            None => self.fail(Why::NotRead),
        }
    }

    fn resolved_at<K: Kind>(&mut self, path: String, written: &str) -> Option<Picked<K>> {
        match self.showing.resolve::<K>(written) {
            Some(picked) => Some(picked),
            None => {
                let shown: Vec<String> = self
                    .showing
                    .shown::<K>()
                    .iter()
                    .map(|picked| picked.handle.written())
                    .collect();
                let message = format!(
                    "handle \"{written}\" is not shown (valid: {})",
                    format_handle_sample(&shown)
                );
                self.fail_at(path, message, Why::Unplaced)
            }
        }
    }

    fn resolved_own_at<C: Kind>(
        &mut self,
        path: String,
        item: &Name,
        written: &str,
    ) -> Option<Picked<C>> {
        match self.showing.resolve_under::<C>(item, written) {
            Some(picked) => Some(picked),
            None => {
                let shown: Vec<String> = self
                    .showing
                    .shown_under::<C>(item)
                    .iter()
                    .map(|picked| picked.handle.written())
                    .collect();
                let owner = format!("{}{}", item.prefix, item.ordinal);
                let message = format!(
                    "handle \"{written}\" does not belong to {owner} (valid: {})",
                    format_handle_sample(&shown)
                );
                self.fail_at(path, message, Why::Unplaced)
            }
        }
    }

    /// The handles of an evidence list that resolve, each once.
    fn cited<K: Kind>(
        &mut self,
        name: &str,
        resolve: impl Fn(&str) -> Option<Picked<K>>,
    ) -> Vec<Picked<K>> {
        let Some(Value::Array(written)) = self.value(name) else {
            self.lose(None);
            return Vec::new();
        };
        let mut kept: Vec<Picked<K>> = Vec::new();
        for element in written {
            match element.as_str().and_then(&resolve) {
                Some(picked) => {
                    if !kept.contains(&picked) {
                        kept.push(picked);
                    }
                }
                None => self.lose(element.as_str()),
            }
        }
        kept
    }

    fn lose(&mut self, written: Option<&str>) {
        self.lost_cites = self.lost_cites.saturating_add(1);
        trace("lost-cite", written);
    }

    fn nested<V: Authored>(&mut self, object: &'r Map<String, Value>, path: String) -> Option<V> {
        let mut inner = Fields::of_path(object, self.showing, self.item, path);
        let read = V::read(&mut inner);
        self.absorb(&inner, read)
    }

    /// New content with fields of its own, read as a statement nested in this one.
    pub(in super::super) fn made<V: Authored>(&mut self, value: &Value) -> Option<V> {
        let Some(object) = value.as_object() else {
            return self.fail_at(
                self.path.clone(),
                format!("expected \"object\", got {}", json_type_name(value)),
                Why::NotRead,
            );
        };
        let mut inner = Fields::of_path(object, self.showing, self.item, self.path.clone());
        let read = V::read(&mut inner);
        self.absorb(&inner, read)
    }

    /// Takes what a nested statement read: its lost cites, its field errors, and its reason when it failed.
    fn absorb<T>(&mut self, inner: &Fields<'_, '_>, read: Option<T>) -> Option<T> {
        self.lost_cites = self.lost_cites.saturating_add(inner.lost_cites);
        for err in &inner.errors {
            self.push_error(err.path.clone(), err.message.clone());
        }
        match read {
            Some(value) => Some(value),
            None => self.fail(inner.why()),
        }
    }

    fn entries_at<'o>(
        &mut self,
        list_path: &str,
        object: &'o Map<String, Value>,
        name: &str,
    ) -> Option<Vec<&'o Map<String, Value>>> {
        let elements = match object.get(name) {
            Some(Value::Array(elements)) => elements,
            Some(other) => {
                return self.fail_at(
                    list_path.to_owned(),
                    format!("expected \"array\", got {}", json_type_name(other)),
                    Why::NotRead,
                );
            }
            None => {
                return self.fail_at(
                    list_path.to_owned(),
                    "missing required array field",
                    Why::NotRead,
                );
            }
        };
        let mut entries = Vec::with_capacity(elements.len());
        for (index, element) in elements.iter().enumerate() {
            let Some(entry) = element.as_object() else {
                return self.fail_at(
                    format!("{list_path}[{index}]"),
                    format!("expected \"object\", got {}", json_type_name(element)),
                    Why::NotRead,
                );
            };
            entries.push(entry);
        }
        Some(entries)
    }

    fn strings_at<'o>(
        &mut self,
        list_path: &str,
        object: &'o Map<String, Value>,
        name: &str,
    ) -> Option<Vec<&'o str>> {
        let elements = match object.get(name) {
            Some(Value::Array(elements)) => elements,
            Some(other) => {
                return self.fail_at(
                    list_path.to_owned(),
                    format!("expected \"array\", got {}", json_type_name(other)),
                    Why::NotRead,
                );
            }
            None => {
                return self.fail_at(
                    list_path.to_owned(),
                    "missing required array field",
                    Why::NotRead,
                );
            }
        };
        let mut strings = Vec::with_capacity(elements.len());
        for (index, element) in elements.iter().enumerate() {
            let Some(written) = element.as_str() else {
                return self.fail_at(
                    format!("{list_path}[{index}]"),
                    format!("expected \"string\", got {}", json_type_name(element)),
                    Why::NotRead,
                );
            };
            strings.push(written);
        }
        Some(strings)
    }

    fn shown_at_path<K: Kind>(
        &mut self,
        path: &str,
        entry: &Map<String, Value>,
        name: &str,
    ) -> Option<Picked<K>> {
        let Some(written) = entry.get(name).and_then(Value::as_str) else {
            let msg = match entry.get(name) {
                Some(other) => format!("expected \"string\", got {}", json_type_name(other)),
                None => format!("missing required \"{name}\" handle"),
            };
            return self.fail_at(path.to_owned(), msg, Why::NotRead);
        };
        self.resolved_at(path.to_owned(), written)
    }

    fn anchor_path<K: Kind>(
        &mut self,
        path: &str,
        entry: &Map<String, Value>,
        name: &str,
        start: bool,
    ) -> Option<Anchor<K>> {
        let Some(written) = entry.get(name).and_then(Value::as_str) else {
            let msg = match entry.get(name) {
                Some(other) => format!("expected \"string\", got {}", json_type_name(other)),
                None => format!("missing required \"{name}\" anchor"),
            };
            return self.fail_at(path.to_owned(), msg, Why::NotRead);
        };
        if start && written == "start" {
            return Some(Anchor::Start);
        }
        self.resolved_at(path.to_owned(), written)
            .map(Anchor::After)
    }

    fn content_at<W: Content>(&mut self, path: &str, entry: &Map<String, Value>) -> Option<W> {
        let Some(with) = entry.get("with") else {
            return self.fail_at(
                path.to_owned(),
                "missing required \"with\" field",
                Why::NotRead,
            );
        };
        match W::read(with, self) {
            Some(content) => Some(content),
            None => self.fail_at(path.to_owned(), "invalid \"with\" content", Why::NotRead),
        }
    }
}

/// One `lattice::answers` event for a pointer or statement that did not count.
/// The written token is named only when it has the form of a handle.
pub(super) fn trace(reason: &'static str, written: Option<&str>) {
    match written.filter(|written| has_handle_form(written)) {
        Some(handle) => tracing::debug!(target: "lattice::answers", reason, handle),
        None => tracing::debug!(target: "lattice::answers", reason),
    }
}

/// Letters, then digits.
fn has_handle_form(written: &str) -> bool {
    match written.find(|c: char| !c.is_ascii_alphabetic()) {
        Some(at) if at > 0 => written
            .get(at..)
            .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())),
        _ => false,
    }
}
