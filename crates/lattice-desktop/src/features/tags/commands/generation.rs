//! LLM tag suggestions for one document and auto-tagging the library.

use tauri::State;

use crate::features::tags::dto::*;
use crate::interfaces::di::Container;
use lattice_core::shared::error::Result;

/// Generates tags for a document using LLM analysis
///
/// Automatically generates relevant tags for a document by analyzing its content
/// with a Large Language Model. The LLM reads the document text and suggests
/// appropriate categorization tags based on the content's topics, themes, and
/// subject matter. This is useful for bulk tagging, automated workflows, and
/// suggesting tags to users.
///
/// # Errors
///
/// * `AppError::NotFound` - Document ID does not exist
/// * `AppError::Other` - LLM unavailable, generation failed, or document not indexed
///
/// # LLM Tag Generation Process
///
/// 1. **Content Retrieval**: Fetch document content from index
/// 2. **Context Building**: Prepare prompt with document text and instructions
/// 3. **LLM Analysis**: Send to configured LLM for tag suggestions
/// 4. **Tag Extraction**: Parse LLM response and extract tag names
/// 5. **Confidence Scoring**: Evaluate tag relevance (if LLM provides scores)
/// 6. **Deduplication**: Remove duplicate or overlapping tags
///
/// # Generation Parameters
///
/// - **maxTags**: Limit number of tags generated (default: 5, recommended: 3-10)
/// - **existingTags**: Provide context of already-applied tags to avoid duplicates
/// - **Model**: Uses the configured LLM model
///
/// # Tag Quality
///
/// Generated tags are:
/// - **Relevant**: Based on actual document content, not guesses
/// - **Specific**: More specific than generic categories when appropriate
/// - **Actionable**: Useful for search and organization
/// - **Confidence-Scored**: Higher confidence = more relevant
pub async fn generate_tags_impl(
    container: &Container,
    request: GenerateTagsRequestDto,
) -> Result<GenerateTagsResponseDto> {
    container.default_chat_llm().await?;

    let use_case = container.generate_tags_use_case();
    use_case.execute(request).await
}

pub async fn generate_tags_ddd(
    container: State<'_, Container>,
    request: GenerateTagsRequestDto,
) -> Result<GenerateTagsResponseDto> {
    generate_tags_impl(container.inner(), request).await
}

/// Automatically tags multiple untagged documents using LLM analysis
///
/// Bulk operation that generates and applies tags to untagged documents using LLM
/// analysis. Useful for tagging large document collections after initial import
/// or for periodic re-tagging operations.
///
/// # Errors
///
/// * `AppError::InvalidInput` - `max_documents` is 0
/// * `AppError::Other` - LLM unavailable or bulk operation failed
///
/// # Processing Behavior
///
/// - **Sequential Upkeep**: Each document's tag inference queues at
///   `InferencePriority::Maintenance` so interactive chat always takes priority
/// - **Error Handling**: Individual document failures don't stop bulk processing
/// - **Progress**: Returns count of tagged documents
pub async fn auto_tag_all_documents_ddd(
    container: State<'_, Container>,
    request: AutoTagRequestDto,
) -> Result<AutoTagResponseDto> {
    container.default_chat_llm().await?;

    let use_case = container.auto_tag_all_documents_use_case();
    let response = use_case.execute(request).await?;

    Ok(response)
}
