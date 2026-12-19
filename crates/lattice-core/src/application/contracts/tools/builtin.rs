//! The names of the tools Lattice offers in every chat. The registry
//! registers most of them, the conversation adds the history tools to each
//! turn, and settings refuse a custom tool that would take one, since the
//! model would see one tool and the call would run the other.
//!
//! A source's own tools (a folder, a course, a review) are not here: they
//! come with one kind of chat, and in it they take the place of a custom tool
//! of the same name.

pub const SEMANTIC_SEARCH: &str = "semantic_search";
pub const GET_DOCUMENT: &str = "get_document";
pub const LIST_DOCUMENTS: &str = "list_documents";
pub const LIST_ATTACHMENTS: &str = "list_attachments";
pub const WEB_SEARCH: &str = "web_search";
pub const FETCH_URL_CONTENT: &str = "fetch_url_content";
pub const FIND_SOURCES: &str = "find_sources";
pub const FOLLOW_LINKS: &str = "follow_links";
/// Runs only inside a chat turn, which stores the pictures it finds against
/// the turn's request.
pub const FIND_IMAGE: &str = "find_image";
pub const WIKI_SEARCH: &str = "wiki_search";
pub const WIKI_SUMMARY: &str = "wiki_summary";
/// Carries on from where an earlier result stopped.
pub const READ_MORE: &str = "read_more";
/// Finds where something was said in the conversation.
pub const SEARCH_CONVERSATION_HISTORY: &str = "search_conversation_history";
/// Reads the conversation's text back exactly.
pub const READ_CONVERSATION_HISTORY: &str = "read_conversation_history";
pub const SEARCH_SAVED_KNOWLEDGE: &str = "search_saved_knowledge";

/// Every built-in tool.
pub const ALL: [&str; 15] = [
    SEMANTIC_SEARCH,
    GET_DOCUMENT,
    LIST_DOCUMENTS,
    LIST_ATTACHMENTS,
    WEB_SEARCH,
    FETCH_URL_CONTENT,
    FIND_SOURCES,
    FOLLOW_LINKS,
    FIND_IMAGE,
    WIKI_SEARCH,
    WIKI_SUMMARY,
    READ_MORE,
    SEARCH_CONVERSATION_HISTORY,
    READ_CONVERSATION_HISTORY,
    SEARCH_SAVED_KNOWLEDGE,
];

/// Whether `name` belongs to a built-in tool.
pub fn is_builtin(name: &str) -> bool {
    ALL.contains(&name)
}
