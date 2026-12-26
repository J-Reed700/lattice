//! Settings feature dependency injection.

use std::sync::Arc;

use crate::features::settings::repository::SettingsRepository;
use crate::features::settings::use_cases::{
    ExportSettingsUseCase, GetSettingsUseCase, ImportSettingsUseCase, ResetSettingsUseCase,
    UpdateSettingsUseCase, ValidateSettingsUseCase,
};
use crate::interfaces::di::Container;
use lattice_core::application::ports::{CredentialsPort, SettingsRepositoryPort};
use lattice_core::shared::error::Result;
use std::path::Path;

#[derive(Clone)]
pub struct SettingsDi {
    pub settings_repo: Arc<dyn SettingsRepositoryPort>,
    pub get_settings_use_case: Arc<GetSettingsUseCase>,
    pub export_settings_use_case: Arc<ExportSettingsUseCase>,
    pub validate_settings_use_case: Arc<ValidateSettingsUseCase>,
}

pub async fn build(
    settings_path: &Path,
    credentials: Arc<dyn CredentialsPort>,
) -> Result<SettingsDi> {
    let settings_repo = Arc::new(
        SettingsRepository::with_credentials(settings_path.to_path_buf(), credentials).await?,
    ) as Arc<dyn SettingsRepositoryPort>;

    Ok(SettingsDi {
        get_settings_use_case: Arc::new(GetSettingsUseCase::new(settings_repo.clone())),
        export_settings_use_case: Arc::new(ExportSettingsUseCase::new(settings_repo.clone())),
        validate_settings_use_case: Arc::new(ValidateSettingsUseCase::new(settings_repo.clone())),
        settings_repo,
    })
}

/// Settings' registrar surface on `Container`.
impl Container {
    // Settings (from SystemModule)
    pub fn get_settings_use_case(&self) -> Arc<GetSettingsUseCase> {
        Arc::clone(self.system.get_settings_use_case())
    }

    /// Settings update use case, wired with the side-effects port so
    /// LLM cache invalidation, allowed-roots refresh, and watcher
    /// reconfiguration fire after a successful write.
    ///
    /// Mutating settings use cases are intentionally constructed only on
    /// `Container` (never stored without side effects on `SystemModule`) so
    /// no caller can accidentally bypass `settings_side_effects`.
    pub fn update_settings_use_case(&self) -> Arc<UpdateSettingsUseCase> {
        Arc::new(
            UpdateSettingsUseCase::with_side_effects(
                self.system.settings_repo().clone(),
                self.settings_side_effects.clone(),
            )
            .with_app_data_dir(self.core.data_dir().clone()),
        )
    }

    /// Settings reset use case, wired with the side-effects port so a reset
    /// invalidates the LLM caches and refreshes dependent state.
    pub fn reset_settings_use_case(&self) -> Arc<ResetSettingsUseCase> {
        Arc::new(ResetSettingsUseCase::with_side_effects(
            self.system.settings_repo().clone(),
            self.settings_side_effects.clone(),
        ))
    }

    pub fn export_settings_use_case(&self) -> Arc<ExportSettingsUseCase> {
        Arc::clone(self.system.export_settings_use_case())
    }

    /// Settings import use case, wired with the side-effects port so imported
    /// settings trigger the same invalidation and reconfiguration hooks.
    pub fn import_settings_use_case(&self) -> Arc<ImportSettingsUseCase> {
        Arc::new(ImportSettingsUseCase::with_side_effects(
            self.system.settings_repo().clone(),
            self.settings_side_effects.clone(),
        ))
    }

    pub fn validate_settings_use_case(&self) -> Arc<ValidateSettingsUseCase> {
        Arc::clone(self.system.validate_settings_use_case())
    }
}
