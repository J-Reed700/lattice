//! Regression tests for `SettingsRepository` error handling, locking, and
//! Unix secret-bearing file permissions.

use super::*;
use tempfile::TempDir;

#[tokio::test]
async fn non_not_found_io_error_propagates_without_wiping_or_quarantining_settings() {
    let temp_dir = TempDir::new().unwrap();
    let repo = SettingsRepository::new(temp_dir.path().to_path_buf())
        .await
        .unwrap();

    let mut updates = HashMap::new();
    updates.insert("maxResults".to_string(), serde_json::json!(42));
    repo.update(Some(SettingsCategory::Search), updates)
        .await
        .unwrap();

    // Cross-platform non-NotFound I/O error: a directory at `settings.json` fails read_to_string.
    let dir_repo_tmp = TempDir::new().unwrap();
    let dir_settings_path = dir_repo_tmp.path().join(SETTINGS_FILE_NAME);
    fs::create_dir(&dir_settings_path).await.unwrap();
    let dir_repo = SettingsRepository::new(dir_repo_tmp.path().to_path_buf())
        .await
        .unwrap();
    let err = dir_repo.get_all().await.unwrap_err();
    assert!(matches!(err, AppError::Storage(_)));
    assert!(
        dir_settings_path.is_dir(),
        "I/O read error must not overwrite settings path"
    );

    // On Unix (when not running as root), unreadable permissions must propagate
    // Err without overwriting or quarantining the user's saved settings.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let settings_path = temp_dir.path().join(SETTINGS_FILE_NAME);
        std::fs::set_permissions(&settings_path, std::fs::Permissions::from_mode(0o000)).unwrap();
        let probe = std::fs::read_to_string(&settings_path);
        if probe.is_err() {
            let err = repo.get_all().await.unwrap_err();
            assert!(
                matches!(err, AppError::Storage(_)),
                "expected Storage error on unreadable settings.json, got {err:?}"
            );
        }
        std::fs::set_permissions(&settings_path, std::fs::Permissions::from_mode(0o600)).unwrap();

        let preserved = repo.get_all().await.unwrap();
        assert_eq!(
            preserved.search.max_results, 42,
            "user settings must survive transient/permission read errors intact"
        );
        let mut quarantined = 0usize;
        let mut entries = fs::read_dir(temp_dir.path()).await.unwrap();
        while let Some(entry) = entries.next_entry().await.unwrap() {
            if entry.file_name().to_string_lossy().contains(".corrupt-") {
                quarantined += 1;
            }
        }
        assert_eq!(
            quarantined, 0,
            "non-corrupt read error must not quarantine settings.json"
        );
    }
}

#[tokio::test]
async fn invalid_utf8_settings_file_is_quarantined_and_replaced_with_defaults() {
    let temp_dir = TempDir::new().unwrap();
    let settings_path = temp_dir.path().join(SETTINGS_FILE_NAME);
    let raw_bytes = vec![0xff, 0xfe, 0x00, 0x80];
    fs::write(&settings_path, &raw_bytes).await.unwrap();

    let repo = SettingsRepository::new(temp_dir.path().to_path_buf())
        .await
        .unwrap();
    let loaded = repo.get_all().await.unwrap();
    assert_eq!(loaded.indexing.chunk_size, 800);

    let mut preserved_blobs = Vec::new();
    let mut entries = fs::read_dir(temp_dir.path()).await.unwrap();
    while let Some(entry) = entries.next_entry().await.unwrap() {
        if entry.file_name().to_string_lossy().contains(".corrupt-") {
            preserved_blobs.push(fs::read(entry.path()).await.unwrap());
        }
    }
    assert_eq!(preserved_blobs.len(), 1);
    assert_eq!(preserved_blobs[0], raw_bytes);
}

#[tokio::test]
async fn missing_settings_file_falls_back_to_defaults_under_lock() {
    let temp_dir = TempDir::new().unwrap();
    let repo = SettingsRepository::new(temp_dir.path().to_path_buf())
        .await
        .unwrap();
    let settings_path = temp_dir.path().join(SETTINGS_FILE_NAME);
    fs::remove_file(&settings_path).await.unwrap();

    let loaded = repo.get_all().await.unwrap();
    assert_eq!(loaded.indexing.chunk_size, 800);
    assert!(settings_path.is_file());
}

#[tokio::test]
async fn concurrent_get_all_migration_and_update_serialize_under_write_lock() {
    let temp_dir = TempDir::new().unwrap();
    let settings_path = temp_dir.path().join(SETTINGS_FILE_NAME);
    let v1 = SettingsFile {
        version: 1,
        settings: SettingsDto::default(),
    };
    fs::write(&settings_path, serde_json::to_string_pretty(&v1).unwrap())
        .await
        .unwrap();

    let repo = Arc::new(
        SettingsRepository::new(temp_dir.path().to_path_buf())
            .await
            .unwrap(),
    );

    let mut handles = Vec::new();
    for _ in 0..8 {
        let r = Arc::clone(&repo);
        handles.push(tokio::spawn(async move { r.get_all().await.map(|_| ()) }));
    }
    {
        let r = Arc::clone(&repo);
        handles.push(tokio::spawn(async move {
            let mut updates = HashMap::new();
            updates.insert("maxResults".to_string(), serde_json::json!(77));
            r.update(Some(SettingsCategory::Search), updates)
                .await
                .map(|_| ())
        }));
    }

    for handle in handles {
        handle.await.unwrap().unwrap();
    }

    let final_settings = repo.get_all().await.unwrap();
    assert_eq!(
        final_settings.search.max_results, 77,
        "concurrent get_all migration must not overwrite an update"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn settings_writes_create_owner_only_0600_files() {
    use std::os::unix::fs::PermissionsExt;

    let temp_dir = TempDir::new().unwrap();
    let repo = SettingsRepository::new(temp_dir.path().to_path_buf())
        .await
        .unwrap();
    let settings_path = temp_dir.path().join(SETTINGS_FILE_NAME);

    let mut settings = repo.get_all().await.unwrap();
    settings.search.max_results = 25;
    repo.save_all(&settings).await.unwrap();

    let mode = std::fs::metadata(&settings_path)
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600, "settings.json must be owner-only (0600)");
}
