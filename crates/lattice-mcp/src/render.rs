//! Dual-version MCP `CallToolResult` rendering.
//!
//! A single renderer produces both compact human/LLM-readable text (emitted on
//! every protocol version) and structured JSON (`structuredContent`, included
//! strictly when negotiated version is `>= 2025-06-18`).

use std::fmt::Write as _;

use lattice_hub::domain::{
    Degradation, HubError, ImportReceipt, ListPage, Locator, MemoryFact, Passage,
    ProposalDisposition, ProposalReceipt, SearchPage, SourceText,
};
use serde_json::{json, Map, Value};

use crate::version::ProtocolVersion;

/// Renders a successful tool result with optional `structuredContent`.
pub fn tool_success(version: ProtocolVersion, text: String, structured: Value) -> Value {
    let mut obj = Map::new();
    obj.insert(
        "content".to_owned(),
        json!([{ "type": "text", "text": text }]),
    );
    if version.supports_structured_content() {
        obj.insert("structuredContent".to_owned(), structured);
    }
    obj.insert("isError".to_owned(), Value::Bool(false));
    Value::Object(obj)
}

/// Renders a domain error as a tool result with `isError: true` and a stable `code`.
pub fn tool_error(
    version: ProtocolVersion,
    code: &'static str,
    message: impl Into<String>,
) -> Value {
    let message = message.into();
    let mut obj = Map::new();
    obj.insert(
        "content".to_owned(),
        json!([{ "type": "text", "text": format!("{code}: {message}") }]),
    );
    if version.supports_structured_content() {
        obj.insert(
            "structuredContent".to_owned(),
            json!({ "code": code, "message": message }),
        );
    }
    obj.insert("isError".to_owned(), Value::Bool(true));
    Value::Object(obj)
}

/// Maps a [`HubError`] onto a tool result using `lattice-hub`'s canonical wire code.
pub fn hub_error(version: ProtocolVersion, err: &HubError) -> Value {
    let message = match err {
        HubError::Internal(_) => "internal hub error".to_owned(),
        other => other.to_string(),
    };
    tool_error(version, err.code().as_str(), message)
}

/// Renders a [`SearchPage<Passage>`] for both text-only and structured MCP clients.
pub fn search_page(version: ProtocolVersion, page: &SearchPage<Passage>) -> Value {
    let mut text = String::new();
    let degraded_code = page.degraded.map(degradation_code);

    if let Some(code) = degraded_code {
        let _ = writeln!(text, "Note: degraded ({code}) — lexical search only.");
    }

    if page.items.is_empty() {
        text.push_str("No matching passages found.");
    } else {
        for (idx, passage) in page.items.iter().enumerate() {
            let loc = format_locator(&passage.locator);
            let score = finite_score(passage.score);
            if idx > 0 {
                text.push('\n');
            }
            let _ = writeln!(
                text,
                "[{}] {} ({}) | id={} | score={:.3}",
                idx + 1,
                passage.document.title,
                loc,
                passage.id,
                score,
            );
            let _ = writeln!(text, "{}", passage.text.trim());
        }
    }

    let items: Vec<Value> = page
        .items
        .iter()
        .filter_map(|passage| {
            if passage.score.is_finite() {
                serde_json::to_value(passage).ok()
            } else {
                let mut copy = passage.clone();
                copy.score = 0.0;
                serde_json::to_value(&copy).ok()
            }
        })
        .collect();

    let mut structured = Map::new();
    structured.insert("items".to_owned(), Value::Array(items));
    if let Some(code) = degraded_code {
        structured.insert("degraded".to_owned(), Value::String(code.to_owned()));
    }

    tool_success(
        version,
        text.trim_end().to_owned(),
        Value::Object(structured),
    )
}

/// Renders a [`ListPage<SourceText>`] for both text-only and structured MCP clients.
pub fn read_page(version: ProtocolVersion, page: &ListPage<SourceText>) -> Value {
    let mut text = String::new();

    if page.items.is_empty() {
        text.push_str("No source text returned.");
    } else {
        for (idx, chunk) in page.items.iter().enumerate() {
            let loc = format_locator(&chunk.locator);
            if idx > 0 {
                text.push('\n');
            }
            let _ = writeln!(text, "{} ({}) | id={}", chunk.document.title, loc, chunk.id);
            let _ = writeln!(text, "{}", chunk.text.trim());
        }
    }

    if let Some(next) = &page.next {
        let _ = writeln!(text, "\nnextCursor: {next}");
    }

    let structured = json!({
        "items": page.items,
        "nextCursor": page.next.as_ref().map(|c| c.as_str()),
    });

    tool_success(version, text.trim_end().to_owned(), structured)
}

/// Renders a [`ListPage<MemoryFact>`] for both text-only and structured MCP clients.
pub fn recall_page(version: ProtocolVersion, page: &ListPage<MemoryFact>) -> Value {
    let mut text = String::new();

    if page.items.is_empty() {
        text.push_str("No matching memories found.");
    } else {
        for (idx, fact) in page.items.iter().enumerate() {
            if idx > 0 {
                text.push('\n');
            }
            let _ = writeln!(
                text,
                "- [{}] {} (id={})",
                fact.kind,
                fact.statement.trim(),
                fact.id
            );
        }
    }

    if let Some(next) = &page.next {
        let _ = writeln!(text, "\nnextCursor: {next}");
    }

    let structured = json!({
        "items": page.items,
        "nextCursor": page.next.as_ref().map(|c| c.as_str()),
    });

    tool_success(version, text.trim_end().to_owned(), structured)
}

/// Renders an [`ImportReceipt`] for both text-only and structured MCP clients.
pub fn import_receipt(version: ProtocolVersion, receipt: &ImportReceipt) -> Value {
    let verb = if receipt.already_existed {
        "Already imported"
    } else {
        "Imported"
    };
    let mut text = format!(
        "{verb} \"{}\" (id={})",
        receipt.document.title, receipt.document.id
    );
    if let Some(vault) = &receipt.vault {
        let _ = write!(text, " into vault {vault}");
    }
    if receipt.indexing_queued {
        text.push_str(" — indexing queued");
    }
    text.push('.');

    let structured = json!({
        "document": receipt.document,
        "vault": receipt.vault,
        "alreadyExisted": receipt.already_existed,
        "indexingQueued": receipt.indexing_queued,
    });

    tool_success(version, text, structured)
}

/// Renders a [`ProposalReceipt`] for both text-only and structured MCP clients.
pub fn proposal_receipt(version: ProtocolVersion, receipt: &ProposalReceipt) -> Value {
    match &receipt.disposition {
        ProposalDisposition::Queued {
            proposal_id,
            state,
            already_existed,
        } => {
            let verb = if *already_existed {
                "Already queued"
            } else {
                "Queued"
            };
            let mut text = format!("{verb} proposal {proposal_id} (state={state})");
            if let Some(reason) = receipt.queue_reason {
                let _ = write!(text, ", reason={reason}");
            }
            text.push('.');

            let structured = json!({
                "disposition": "queued",
                "proposalId": proposal_id.as_str(),
                "state": state.as_str(),
                "alreadyExisted": already_existed,
                "queueReason": receipt.queue_reason.map(|r| r.as_str()),
            });

            tool_success(version, text, structured)
        }
        ProposalDisposition::Applied { fact } => {
            let text = format!(
                "Applied memory [{}] {} (id={})",
                fact.kind,
                fact.statement.trim(),
                fact.id
            );

            let structured = json!({
                "disposition": "applied",
                "fact": fact,
                "queueReason": Value::Null,
            });

            tool_success(version, text, structured)
        }
    }
}

const fn degradation_code(degradation: Degradation) -> &'static str {
    match degradation {
        Degradation::EmbeddingsUnavailable => "embeddings_unavailable",
    }
}

fn finite_score(score: f32) -> f32 {
    if score.is_finite() {
        score
    } else {
        0.0
    }
}

fn format_locator(locator: &Locator) -> String {
    let mut parts = Vec::new();
    if let Some(page) = locator.page {
        parts.push(format!("p.{page}"));
    }
    if let Some(section) = &locator.section {
        if !section.trim().is_empty() {
            parts.push(section.trim().to_owned());
        }
    }
    if let (Some(start), Some(end)) = (locator.char_start, locator.char_end) {
        parts.push(format!("chars {start}-{end}"));
    }
    if parts.is_empty() {
        "loc".to_owned()
    } else {
        parts.join(", ")
    }
}
