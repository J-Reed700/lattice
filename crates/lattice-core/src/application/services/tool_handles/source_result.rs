//! What a turn source's tool returns, and the one place that says how it is
//! written as a tool result's data and read back from it.

use super::Resume;
use crate::application::ports::turn_source::SourcePassages;
use crate::shared::error::{AppError, Result};
use serde::Serialize;
use serde_json::Value;

const TEXT: &str = "text";
const PASSAGES: &str = "passages";
const READ_ON: &str = "read_on";

/// What a turn source's tool read.
#[derive(Debug, Clone)]
pub enum SourceBody {
    /// Plain text, cut to the room the call had.
    Text(String),
    /// Passages, which the turn numbers with its library's.
    Passages(SourcePassages),
}

/// A turn source's tool result: what it read, and the call that reads on from
/// where it stopped, when it stopped before the end.
#[derive(Debug, Clone)]
pub struct SourceResult {
    pub body: SourceBody,
    pub read_on: Option<Resume>,
}

/// A text that stopped before its end, as its data holds it.
#[derive(Serialize)]
struct CutText<'a> {
    text: &'a str,
    read_on: &'a Resume,
}

/// Passages as their data holds them: beside the call that reads on, when there is one.
#[derive(Serialize)]
struct PassagesOn<'a> {
    #[serde(flatten)]
    passages: &'a SourcePassages,
    #[serde(skip_serializing_if = "Option::is_none")]
    read_on: Option<&'a Resume>,
}

impl SourceResult {
    pub fn text(text: impl Into<String>, read_on: Option<Resume>) -> Self {
        Self {
            body: SourceBody::Text(text.into()),
            read_on,
        }
    }

    pub fn passages(passages: SourcePassages, read_on: Option<Resume>) -> Self {
        Self {
            body: SourceBody::Passages(passages),
            read_on,
        }
    }

    /// The data of the tool's result: a text that read to the end as that text
    /// alone, anything else as an object that carries the call that reads on.
    pub fn into_data(self) -> Result<Value> {
        let Self { body, read_on } = self;
        let data = match (body, read_on) {
            (SourceBody::Text(text), None) => return Ok(Value::String(text)),
            (SourceBody::Text(text), Some(read_on)) => serde_json::to_value(CutText {
                text: &text,
                read_on: &read_on,
            }),
            (SourceBody::Passages(passages), read_on) => serde_json::to_value(PassagesOn {
                passages: &passages,
                read_on: read_on.as_ref(),
            }),
        };
        data.map_err(|error| malformed("result", &error))
    }

    /// The result `data` holds: what was read, then the call to read on that
    /// it carries. Fails when it is neither text nor passages, or carries a
    /// call to read on that cannot be read.
    pub fn from_data(data: &Value) -> Result<Self> {
        let object = match data {
            Value::String(text) => return Ok(Self::text(text.as_str(), None)),
            Value::Object(object) => object,
            _ => return Err(neither()),
        };
        let body = match object.get(TEXT) {
            Some(Value::String(text)) => SourceBody::Text(text.clone()),
            _ if object.contains_key(PASSAGES) => {
                let mut passages = object.clone();
                passages.remove(READ_ON);
                let passages = serde_json::from_value::<SourcePassages>(Value::Object(passages))
                    .map_err(|error| malformed(PASSAGES, &error))?;
                SourceBody::Passages(passages)
            }
            _ => return Err(neither()),
        };
        let read_on = object
            .get(READ_ON)
            .filter(|value| !value.is_null())
            .map(|resume| serde_json::from_value::<Resume>(resume.clone()))
            .transpose()
            .map_err(|error| malformed(READ_ON, &error))?;
        Ok(Self { body, read_on })
    }
}

fn malformed(part: &str, error: &serde_json::Error) -> AppError {
    AppError::InternalError(format!("A source tool's {part} is malformed: {error}"))
}

fn neither() -> AppError {
    AppError::InternalError("A source tool's result is neither text nor passages".to_owned())
}
