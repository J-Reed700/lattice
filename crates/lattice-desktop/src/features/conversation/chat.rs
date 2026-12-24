//! Thin Tauri stream facade over [`lattice_chat::conversation::chat`].

pub use lattice_chat::conversation::chat::*;

mod desktop;
pub use desktop::{app_event_sink, chat_with_conversation_impl, window_event_sink};
