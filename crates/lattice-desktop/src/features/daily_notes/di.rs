//! Daily notes feature dependency injection.

use crate::infrastructure::persistence::repositories::workspace_notes::DailyNotesRepository;
use crate::interfaces::di::Container;
use lattice_core::application::contracts::notes::WorkspaceNoteDto;
use lattice_core::shared::error::Result;

/// Daily notes' registrar surface on `Container`.
impl Container {
    /// One journal page as the UI shows it, with the web citations its linked
    /// conversations archived. A feature that keeps notes in the journal reads
    /// them back through this.
    pub async fn workspace_note(&self, note_id: &str) -> Result<WorkspaceNoteDto> {
        let repository = DailyNotesRepository::new(self.database().clone());
        super::commands::get_note_by_id(self, &repository, note_id).await
    }
}
