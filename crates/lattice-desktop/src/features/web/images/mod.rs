//! Chat pictures desktop facade: re-exports [`lattice_web::images`] alongside
//! the Tauri `lattice-image://` custom URL-scheme protocol handler.

pub use lattice_web::images::*;
pub mod protocol;

#[cfg(test)]
mod tests;
