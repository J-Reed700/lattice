//! Tools: parameters, results, records.
//!
//! A tool's parameters are built from five things: text, a choice among
//! meanings, a handle (or a list of them), a quantity, a flag. A quantity is
//! the model's own number; the executor clamps it and never refuses it. Tool
//! schemas stay static (a handle is a plain string), so the cached prompt prefix never
//! changes, and no backend enforces a tool parameter: an argument that names
//! something the app showed is resolved by the executor against the scope,
//! and one that does not resolve returns tool-error text saying how to get a
//! valid one. A turn never fails on it.
//!
//! A result is a [`View`]: lines of text, named facts and handles. It has no
//! constructor from a serialisable type, so no storage or IPC type can be
//! dumped into one.

use super::shape::{Schema, Vocabulary};
use super::shown::{Handle, Kind, Picked, Scope};

#[cfg(test)]
mod tests;

/// The parameters of one tool: its schema and the reading of a call's arguments.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Parameters {
    parameters: Vec<Parameter>,
}

#[derive(Debug, Clone, PartialEq)]
struct Parameter {
    name: &'static str,
    description: &'static str,
    kind: ParameterKind,
    required: bool,
}

#[derive(Debug, Clone, PartialEq)]
enum ParameterKind {
    Text,
    Choice(Vec<&'static str>),
    Handle { prefix: &'static str },
    Handles { prefix: &'static str },
    Quantity,
    Flag,
}

impl Parameters {
    pub fn new() -> Self {
        Self::default()
    }

    fn with(
        mut self,
        name: &'static str,
        description: &'static str,
        kind: ParameterKind,
        required: bool,
    ) -> Self {
        self.parameters.push(Parameter {
            name,
            description,
            kind,
            required,
        });
        self
    }

    /// Text the model writes: a query, a URL, a title it knows from the world or the user.
    pub fn text(self, name: &'static str, description: &'static str) -> Self {
        self.with(name, description, ParameterKind::Text, true)
    }

    /// Text the model may leave out.
    pub fn optional_text(self, name: &'static str, description: &'static str) -> Self {
        self.with(name, description, ParameterKind::Text, false)
    }

    /// A choice among meanings.
    pub fn choice<W: Vocabulary>(self, name: &'static str, description: &'static str) -> Self {
        self.with(name, description, ParameterKind::Choice(words::<W>()), true)
    }

    /// A choice the model may leave out.
    pub fn optional_choice<W: Vocabulary>(
        self,
        name: &'static str,
        description: &'static str,
    ) -> Self {
        self.with(
            name,
            description,
            ParameterKind::Choice(words::<W>()),
            false,
        )
    }

    /// The handle of a thing of kind `K` the app showed.
    pub fn handle<K: Kind>(self, name: &'static str, description: &'static str) -> Self {
        let kind = ParameterKind::Handle { prefix: K::PREFIX };
        self.with(name, description, kind, true)
    }

    /// A handle the model may leave out.
    pub fn optional_handle<K: Kind>(self, name: &'static str, description: &'static str) -> Self {
        let kind = ParameterKind::Handle { prefix: K::PREFIX };
        self.with(name, description, kind, false)
    }

    /// The handles of things of kind `K` the app showed, as a list. Optional: absent is no names.
    pub fn handles<K: Kind>(self, name: &'static str, description: &'static str) -> Self {
        let kind = ParameterKind::Handles { prefix: K::PREFIX };
        self.with(name, description, kind, false)
    }

    /// The model's own number. Optional: the executor has a default and clamps what is given.
    pub fn quantity(self, name: &'static str, description: &'static str) -> Self {
        self.with(name, description, ParameterKind::Quantity, false)
    }

    /// A flag. Optional: absent is `false`.
    pub fn flag(self, name: &'static str, description: &'static str) -> Self {
        self.with(name, description, ParameterKind::Flag, false)
    }

    /// The parameters as a tool definition carries them.
    pub fn schema(&self) -> Schema {
        let mut properties = serde_json::Map::new();
        let mut required = Vec::new();
        for parameter in &self.parameters {
            properties.insert(parameter.name.to_owned(), parameter.property());
            if parameter.required {
                required.push(serde_json::Value::from(parameter.name));
            }
        }
        Schema::made(serde_json::json!({
            "type": "object",
            "properties": properties,
            "required": required,
            "additionalProperties": false,
        }))
    }

    /// The arguments of one call, read against `scope`.
    pub fn read<'a>(&'a self, arguments: &'a serde_json::Value, scope: &'a Scope) -> Arguments<'a> {
        Arguments {
            parameters: self,
            arguments,
            scope,
        }
    }
}

fn words<W: Vocabulary>() -> Vec<&'static str> {
    W::WORDS.iter().map(|(word, _)| *word).collect()
}

impl Parameter {
    fn property(&self) -> serde_json::Value {
        let description = self.description;
        match &self.kind {
            ParameterKind::Text | ParameterKind::Handle { .. } => {
                serde_json::json!({"type": "string", "description": description})
            }
            ParameterKind::Handles { .. } => {
                serde_json::json!({
                    "type": "array",
                    "items": {"type": "string"},
                    "description": description
                })
            }
            ParameterKind::Choice(words) => {
                serde_json::json!({"type": "string", "description": description, "enum": words})
            }
            ParameterKind::Quantity => {
                serde_json::json!({"type": "integer", "description": description})
            }
            ParameterKind::Flag => {
                serde_json::json!({"type": "boolean", "description": description})
            }
        }
    }
}

/// What the model did wrong in a call's arguments, as tool-error text it can act on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArgumentError(pub String);

/// The arguments of one tool call. A reader refuses a name the tool does not
/// declare, or declares as another kind of parameter: that is the tool asking
/// for something it never offered, never an argument the model left out. What
/// the model leaves out of a parameter the tool does declare is each reader's
/// own to say.
pub struct Arguments<'a> {
    parameters: &'a Parameters,
    arguments: &'a serde_json::Value,
    scope: &'a Scope,
}

impl<'a> Arguments<'a> {
    /// The declared parameter called `name` whose kind `is_kind`; an error
    /// when the tool has none.
    fn declared(
        &self,
        name: &str,
        is_kind: impl Fn(&ParameterKind) -> bool,
    ) -> Result<&'a Parameter, ArgumentError> {
        self.parameters
            .parameters
            .iter()
            .find(|parameter| parameter.name == name)
            .filter(|parameter| is_kind(&parameter.kind))
            .ok_or_else(|| undeclared(name))
    }

    /// What the model wrote for `name`; `null` is the same as leaving it out.
    fn given(&self, name: &str) -> Option<&'a serde_json::Value> {
        self.arguments.get(name).filter(|value| !value.is_null())
    }

    /// The trimmed string the model wrote for `name`: `None` when it left it
    /// out or wrote it blank, an error naming the parameter and the value when
    /// it wrote anything but a string, such as a number.
    fn given_string(&self, name: &str) -> Result<Option<&'a str>, ArgumentError> {
        match self.given(name) {
            None => Ok(None),
            Some(value) => {
                string_of(name, value).map(|text| Some(text).filter(|text| !text.is_empty()))
            }
        }
    }

    pub fn text(&self, name: &'static str) -> Result<String, ArgumentError> {
        let parameter = self.declared(name, |kind| matches!(kind, ParameterKind::Text))?;
        self.given_string(name)?
            .map(str::to_owned)
            .ok_or_else(|| missing(parameter))
    }

    /// `Ok(None)` when the model left it out; anything it wrote that is not a string is an error.
    pub fn optional_text(&self, name: &'static str) -> Result<Option<String>, ArgumentError> {
        self.declared(name, |kind| matches!(kind, ParameterKind::Text))?;
        Ok(self.given_string(name)?.map(str::to_owned))
    }

    pub fn choice<W: Vocabulary>(&self, name: &'static str) -> Result<W, ArgumentError> {
        let parameter = self.declared(name, |kind| matches!(kind, ParameterKind::Choice(_)))?;
        match self.given(name) {
            None => Err(ArgumentError(format!(
                "{} One of: {}.",
                missing(parameter).0,
                words::<W>().join(", ")
            ))),
            Some(value) => word(name, value),
        }
    }

    /// `Ok(None)` when the model left it out; a word outside the vocabulary is an error.
    pub fn optional_choice<W: Vocabulary>(
        &self,
        name: &'static str,
    ) -> Result<Option<W>, ArgumentError> {
        self.declared(name, |kind| matches!(kind, ParameterKind::Choice(_)))?;
        match self.given(name) {
            None => Ok(None),
            Some(value) if value.as_str().is_some_and(|text| text.trim().is_empty()) => Ok(None),
            Some(value) => word(name, value).map(Some),
        }
    }

    /// The shown thing the argument names. Unknown: an error that says how to get a valid handle.
    pub fn handle<K: Kind>(&self, name: &'static str) -> Result<Picked<K>, ArgumentError> {
        let parameter = self.declared(name, is_handle_of::<K>)?;
        let written = self.given_string(name)?.ok_or_else(|| missing(parameter))?;
        self.resolve(name, written)
    }

    /// `Ok(None)` when the model left it out; anything else that does not
    /// resolve, a number included, is an error.
    pub fn optional_handle<K: Kind>(
        &self,
        name: &'static str,
    ) -> Result<Option<Picked<K>>, ArgumentError> {
        self.declared(name, is_handle_of::<K>)?;
        self.given_string(name)?
            .map(|written| self.resolve(name, written))
            .transpose()
    }

    /// The shown things the list the model wrote for `name` names, in the
    /// order written: none when it left the list out or wrote it empty. An
    /// item that is not a string, or that names nothing shown, is an error.
    pub fn handles<K: Kind>(&self, name: &'static str) -> Result<Vec<Picked<K>>, ArgumentError> {
        self.declared(name, is_handles_of::<K>)?;
        match self.given(name) {
            None => Ok(Vec::new()),
            Some(serde_json::Value::Array(items)) => items
                .iter()
                .map(|item| self.resolve(name, string_of(name, item)?))
                .collect(),
            Some(value) => Err(not_a_list(name, value)),
        }
    }

    fn resolve<K: Kind>(&self, name: &str, written: &str) -> Result<Picked<K>, ArgumentError> {
        self.scope
            .resolve::<K>(written)
            .ok_or_else(|| not_shown::<K>(name, written))
    }

    /// The model's number within `least..=most`, or `default` when it gave none.
    pub fn quantity(
        &self,
        name: &'static str,
        default: u32,
        least: u32,
        most: u32,
    ) -> Result<u32, ArgumentError> {
        self.declared(name, |kind| matches!(kind, ParameterKind::Quantity))?;
        let low = least.min(most);
        let high = least.max(most);
        let number = self
            .given(name)
            .and_then(whole_number)
            .unwrap_or_else(|| i128::from(default));
        let within = number.clamp(i128::from(low), i128::from(high));
        Ok(u32::try_from(within).unwrap_or(high))
    }

    /// Whether the model set the flag: `false` when it left it out.
    pub fn flag(&self, name: &'static str) -> Result<bool, ArgumentError> {
        self.declared(name, |kind| matches!(kind, ParameterKind::Flag))?;
        Ok(self.given(name).is_some_and(|value| match value {
            serde_json::Value::Bool(flag) => *flag,
            serde_json::Value::String(text) => text.trim() == "true",
            _ => false,
        }))
    }
}

fn is_handle_of<K: Kind>(kind: &ParameterKind) -> bool {
    matches!(kind, ParameterKind::Handle { prefix } if *prefix == K::PREFIX)
}

fn is_handles_of<K: Kind>(kind: &ParameterKind) -> bool {
    matches!(kind, ParameterKind::Handles { prefix } if *prefix == K::PREFIX)
}

/// What the model wrote as `value`, trimmed, when it wrote a string.
fn string_of<'v>(name: &str, value: &'v serde_json::Value) -> Result<&'v str, ArgumentError> {
    value.as_str().map(str::trim).ok_or_else(|| {
        ArgumentError(format!(
            "`{name}` was `{value}`, which is not text. Write it as a string."
        ))
    })
}

fn not_a_list(name: &str, value: &serde_json::Value) -> ArgumentError {
    ArgumentError(format!(
        "`{name}` was `{value}`, which is not a list. Write it as a list of strings."
    ))
}

fn undeclared(name: &str) -> ArgumentError {
    ArgumentError(format!("`{name}` is not one of this tool's parameters."))
}

/// What the model wrote for handle `name`, when it names nothing of kind `K`.
fn not_shown<K: Kind>(name: &str, written: &str) -> ArgumentError {
    ArgumentError(format!(
        "`{name}` was `{written}`, which names nothing shown in this conversation. \
         A handle is a bracketed name such as [{}4] in an earlier tool result; \
         pass one of those, with or without the brackets.",
        K::PREFIX
    ))
}

fn missing(parameter: &Parameter) -> ArgumentError {
    ArgumentError(format!(
        "Give `{}`: {}",
        parameter.name, parameter.description
    ))
}

fn word<W: Vocabulary>(name: &str, value: &serde_json::Value) -> Result<W, ArgumentError> {
    let written = value.as_str().map(str::trim).unwrap_or_default();
    W::WORDS
        .iter()
        .find(|(word, _)| *word == written)
        .map(|(_, meaning)| *meaning)
        .ok_or_else(|| {
            ArgumentError(format!(
                "`{name}` must be exactly one of: {}.",
                words::<W>().join(", ")
            ))
        })
}

/// A JSON integer, or a JSON float or string that is a whole number.
fn whole_number(value: &serde_json::Value) -> Option<i128> {
    match value {
        serde_json::Value::Number(number) => number
            .as_i64()
            .map(i128::from)
            .or_else(|| number.as_u64().map(i128::from))
            .or_else(|| number.as_f64().and_then(whole_float)),
        serde_json::Value::String(text) => {
            let text = text.trim();
            text.parse::<i128>()
                .ok()
                .or_else(|| text.parse::<f64>().ok().and_then(whole_float))
        }
        _ => None,
    }
}

/// `value` as an integer when it is finite and whole; the cast saturates.
fn whole_float(value: f64) -> Option<i128> {
    (value.is_finite() && value.fract() == 0.0).then_some(value as i128)
}

/// A tool's result as the model reads it: lines of text, named facts, and a
/// handle only for a thing some tool takes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct View {
    lines: Vec<String>,
}

impl View {
    pub fn new() -> Self {
        Self::default()
    }

    /// A line of text.
    pub fn line(mut self, text: impl AsRef<str>) -> Self {
        self.lines.push(text.as_ref().to_owned());
        self
    }

    /// A named fact, in words: `Verified: 3 March 2026`.
    pub fn fact(self, name: &str, value: impl AsRef<str>) -> Self {
        let line = format!("{name}: {}", value.as_ref());
        self.line(line)
    }

    /// A line that starts with the handle of a thing a tool takes.
    pub fn item<K>(self, handle: &Handle<K>, text: impl AsRef<str>) -> Self {
        let line = format!("{} {}", handle.bracketed(), text.as_ref());
        self.line(line)
    }

    /// Another view's lines, indented under this one.
    pub fn nested(mut self, inner: View) -> Self {
        self.lines
            .extend(inner.lines.into_iter().map(|line| format!("  {line}")));
        self
    }

    /// The result's text.
    pub fn text(&self) -> String {
        self.lines.join("\n")
    }
}
