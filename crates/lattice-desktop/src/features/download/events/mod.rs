//! Download feature event types.
//!
//! - `model_download_events` — model download domain events, broadcast on
//!   `infrastructure::events::event_bus::EventBus<ModelDownloadEvent>`.
//! - `infra_events` — outbound UI/transport event payloads.

pub mod infra_events;
pub use lattice_llm::download::events::model_download_events;
