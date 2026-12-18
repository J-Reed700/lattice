//! The names of the tools Lattice ships. The registry registers each tool
//! under one of these, the executor routes on them, and settings refuse a
//! custom tool that would take one, since it would replace the built-in tool
//! in every chat.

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

/// Every built-in tool.
pub const ALL: [&str; 12] = [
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
];

/// Whether `name` belongs to a built-in tool.
pub fn is_builtin(name: &str) -> bool {
    ALL.contains(&name)
}
