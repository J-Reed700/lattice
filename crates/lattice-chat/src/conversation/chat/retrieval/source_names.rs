//! A source of the conversation is a named thing: its number is its handle's
//! own, given the first time it is shown and kept for the whole conversation.

use lattice_core::application::contracts::sources::SourceDto;
use lattice_core::application::services::model_contract::kept::TurnNames;
use lattice_core::application::services::model_contract::shown::Kind;
use lattice_core::application::services::tool_handles::Source;
use lattice_core::shared::error::Result;

use super::source_citations::WEB_SOURCE_PREFIX;

#[cfg(test)]
mod tests;

/// The passage a source is. A web page is one source however many searches
/// returned it, and a recalled passage is the passage it was before the recall.
fn passage(source: &SourceDto) -> Source {
    let chunk_id = if source.document_id.starts_with(WEB_SOURCE_PREFIX) {
        String::new()
    } else {
        let recalled = format!("recalled:{}:", source.document_id);
        source
            .chunk_id
            .strip_prefix(&recalled)
            .unwrap_or(&source.chunk_id)
            .to_owned()
    };
    Source {
        document_id: source.document_id.clone(),
        chunk_id,
    }
}

/// Gives every source its number: the one its handle has in the conversation,
/// minted now for a source never shown before. The only place a source gets a number.
/// Fails, giving no source a number, when the conversation cannot name them.
pub fn name_sources(names: &TurnNames, sources: &mut [SourceDto]) -> Result<()> {
    let things: Vec<Source> = sources.iter().map(passage).collect();
    let handles = names.name_all(&things)?;
    for (source, handle) in sources.iter_mut().zip(&handles) {
        source.citation_id = Some(handle.number());
    }
    Ok(())
}

/// A source as the model is shown it, `[s12]`; empty before it has a number.
pub fn label(source: &SourceDto) -> String {
    source.citation_id.map(marker).unwrap_or_default()
}

/// The written form of the source numbered `number`, `[s12]`.
pub fn marker(number: u32) -> String {
    format!("[{}{number}]", Source::PREFIX)
}
