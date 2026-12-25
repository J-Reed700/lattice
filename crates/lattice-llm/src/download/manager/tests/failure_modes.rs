//! Rejected requests and transfer failures.

use super::{poll_until, temp_file, temp_root};
use crate::download::download_repository::mock::MockDownloadRepository;
use crate::download::download_repository::DownloadRepository;
use crate::download::engine::mock::MockDownloadEngine;
use crate::download::manager::DownloadManagerService;
use crate::model_paths::ModelPaths;
use lattice_core::application::ports::download_manager::{DownloadManager, DownloadRequest};
use lattice_core::domain::download::DownloadError;
use lattice_core::domain::download::{DownloadSession, DownloadState};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use tokio::time::Duration;

#[tokio::test]
async fn test_download_invalid_path_rejected() -> Result<(), Box<dyn std::error::Error>> {
    let repository = Arc::new(MockDownloadRepository::new());
    let mock_engine = Arc::new(MockDownloadEngine::new());

    let manager = DownloadManagerService::new(
        repository.clone(),
        mock_engine.clone(),
        temp_root(),
        Arc::default(),
    );

    let request = DownloadRequest {
        url: "https://example.com/file.bin".to_string(),
        destination: "".into(),
        checksum: None,
        auth_token: None,
        model_name: None,
        model_id: None,
        model_file_name: None,
        expected_bytes: None,
    };

    let result = manager.start_download(request).await;
    assert!(result.is_err(), "Should reject empty path");

    match result.unwrap_err() {
        DownloadError::InvalidDestination(msg) => {
            assert!(
                msg.contains("empty"),
                "Error should mention empty path: {}",
                msg
            );
        }
        other => panic!("Expected InvalidDestination, got: {:?}", other),
    }

    Ok(())
}

async fn refused_destination_message(destination: std::path::PathBuf) -> String {
    let manager = DownloadManagerService::new(
        Arc::new(MockDownloadRepository::new()),
        Arc::new(MockDownloadEngine::new()),
        temp_root(),
        Arc::default(),
    );
    let request = DownloadRequest {
        url: "https://example.com/file.bin".to_string(),
        destination,
        checksum: None,
        auth_token: None,
        model_name: None,
        model_id: None,
        model_file_name: None,
        expected_bytes: None,
    };
    match manager.start_download(request).await {
        Err(DownloadError::InvalidDestination(msg)) => msg,
        other => panic!("Expected InvalidDestination, got: {:?}", other),
    }
}

#[tokio::test]
async fn a_backslash_separated_parent_in_a_destination_is_refused_on_every_platform() {
    let message = refused_destination_message(temp_root().join("a\\..\\..\\x.bin")).await;
    assert!(message.contains("parent-directory component"), "{message}");
}

#[cfg(windows)]
#[tokio::test]
async fn a_dots_only_segment_in_a_destination_is_refused_on_windows() {
    let message = refused_destination_message(temp_root().join("...").join("x.bin")).await;
    assert!(message.contains("parent-directory component"), "{message}");
}

/// Model files reach the manager canonicalized (on Windows with the `\\?\`
/// prefix) while its root is a plain path; the destination is still inside.
#[tokio::test]
async fn test_download_accepts_a_canonicalized_destination_under_the_root(
) -> Result<(), Box<dyn std::error::Error>> {
    let root = temp_root();
    std::fs::create_dir_all(&root)?;
    let mock_engine = Arc::new(MockDownloadEngine::new());
    mock_engine.set_file_size("https://example.com/canonical.bin", Some(1000));

    let manager = DownloadManagerService::new(
        Arc::new(MockDownloadRepository::new()),
        mock_engine,
        root.clone(),
        Arc::default(),
    );

    let request = DownloadRequest {
        url: "https://example.com/canonical.bin".to_string(),
        destination: root.canonicalize()?.join("canonical.bin"),
        checksum: None,
        auth_token: None,
        model_name: None,
        model_id: None,
        model_file_name: None,
        expected_bytes: None,
    };

    let result = manager.start_download(request).await;
    assert!(
        !matches!(result, Err(DownloadError::InvalidDestination(_))),
        "canonical destination under the root was refused: {result:?}"
    );

    Ok(())
}

const WITHOUT_HOME_ROLE: &str = "LATTICE_DOWNLOAD_TEST_WITHOUT_HOME";

/// Windows gives an app started from the Start menu no `HOME`, so the models
/// folder comes from `USERPROFILE`; its files must still be accepted.
#[cfg(windows)]
#[test]
fn a_model_file_is_accepted_when_home_is_unset() {
    let module = module_path!()
        .split_once("::")
        .map_or(module_path!(), |(_, rest)| rest);
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            &format!("{module}::model_file_destination_role"),
            "--nocapture",
        ])
        .env(WITHOUT_HOME_ROLE, "1")
        .env_remove("HOME")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "{stdout}{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        stdout.contains("running 1 test"),
        "the child ran no test: {stdout}"
    );
}

#[tokio::test]
async fn model_file_destination_role() {
    if std::env::var_os(WITHOUT_HOME_ROLE).is_some() {
        assert_a_model_file_is_accepted().await;
    }
}

#[tokio::test]
async fn a_model_file_is_accepted() {
    assert_a_model_file_is_accepted().await;
}

async fn assert_a_model_file_is_accepted() {
    let destination = ModelPaths::new("home-unset-probe")
        .unwrap()
        .file_path("probe.gguf")
        .unwrap();
    let engine = Arc::new(MockDownloadEngine::new());
    engine.set_network_error("no transfer in this test".to_string());
    let manager = DownloadManagerService::new(
        Arc::new(MockDownloadRepository::new()),
        engine,
        temp_root(),
        Arc::default(),
    );
    let request = DownloadRequest {
        url: "https://example.com/probe.gguf".to_string(),
        destination,
        checksum: None,
        auth_token: None,
        model_name: None,
        model_id: None,
        model_file_name: None,
        expected_bytes: None,
    };

    let result = manager.start_download(request).await;
    assert!(
        !matches!(result, Err(DownloadError::InvalidDestination(_))),
        "a destination under the models folder was refused: {result:?}"
    );
}

#[tokio::test]
async fn test_download_handles_transient_error_gracefully() -> Result<(), Box<dyn std::error::Error>>
{
    let repository = Arc::new(MockDownloadRepository::new());
    let mock_engine = Arc::new(MockDownloadEngine::new());

    // Configure mock to return a transient network error
    mock_engine.set_file_size("https://example.com/transient_error.bin", Some(1000));
    mock_engine.set_network_error("Connection timeout (transient)".to_string());

    let manager = DownloadManagerService::new(
        repository.clone(),
        mock_engine.clone(),
        temp_root(),
        Arc::default(),
    );

    let request = DownloadRequest {
        url: "https://example.com/transient_error.bin".to_string(),
        destination: temp_file("transient_error.bin"),
        checksum: None,
        auth_token: None,
        model_name: None,
        model_id: None,
        model_file_name: None,
        expected_bytes: None,
    };

    let download_id = manager.start_download(request).await?;

    // Wait for download to fail (due to network error)
    let repo_clone = repository.clone();
    let id_clone = download_id.clone();

    let final_download = poll_until(
        move || {
            let repo = repo_clone.clone();
            let id = id_clone.clone();
            Box::pin(async move {
                let download = repo.get(&id).await.ok().flatten()?;
                if matches!(
                    download.state(),
                    DownloadState::Completed | DownloadState::Failed
                ) {
                    Some(download)
                } else {
                    None
                }
            }) as Pin<Box<dyn Future<Output = Option<DownloadSession>> + Send>>
        },
        Duration::from_secs(3),
    )
    .await?;

    assert_eq!(
        final_download.state(),
        &DownloadState::Failed,
        "Download should fail on transient network error"
    );

    Ok(())
}

#[tokio::test]
async fn test_download_fails_on_permanent_error() -> Result<(), Box<dyn std::error::Error>> {
    use tempfile::TempDir;

    let repository = Arc::new(MockDownloadRepository::new());
    let mock_engine = Arc::new(MockDownloadEngine::new());

    let temp_dir = TempDir::new()?;

    // Configure mock to fail permanently (using set_download_result for URL-specific error)
    mock_engine.set_file_size("https://example.com/forbidden.bin", Some(1000));
    mock_engine.set_download_result(
        "https://example.com/forbidden.bin",
        Err(DownloadError::ValidationFailed("403 Forbidden".to_string())),
    );

    let manager = DownloadManagerService::new(
        repository.clone(),
        mock_engine.clone(),
        temp_dir.path().to_path_buf(),
        Arc::default(),
    );
    let dest_path = temp_dir.path().join("forbidden.bin");

    let request = DownloadRequest {
        url: "https://example.com/forbidden.bin".to_string(),
        destination: dest_path.clone(),
        checksum: None,
        auth_token: None,
        model_name: None,
        model_id: None,
        model_file_name: None,
        expected_bytes: None,
    };

    let download_id = manager.start_download(request).await?;

    // Wait for download to fail
    let repo_clone = repository.clone();
    let id_clone = download_id.clone();

    let failed_download = poll_until(
        move || {
            let repo = repo_clone.clone();
            let id = id_clone.clone();
            Box::pin(async move {
                let download = repo.get(&id).await.ok().flatten()?;
                if download.state() == &DownloadState::Failed {
                    Some(download)
                } else {
                    None
                }
            }) as Pin<Box<dyn Future<Output = Option<DownloadSession>> + Send>>
        },
        Duration::from_secs(3),
    )
    .await?;

    assert_eq!(failed_download.state(), &DownloadState::Failed);

    // The error message may or may not be set depending on manager's error handling
    // Just verify it's in Failed state, which is the important part

    Ok(())
}
