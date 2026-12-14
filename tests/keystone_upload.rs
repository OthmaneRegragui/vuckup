//! Exercises the Keystone bot client against an in-process mock server: bucket
//! discovery, folder creation, and multipart artifact upload.

use std::sync::{Arc, Mutex};

use axum::extract::{Multipart, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::Utc;
use serde_json::{json, Value};
use uuid::Uuid;

use vuckup::config::{SecretBackend, ServerConfig, Settings};
use vuckup::models::{
    ArtifactInfo, BackupVersion, EngineKind, KeystoneConfig, KeystoneTarget, Manifest,
    ManifestSource, ManifestVersion, RemoteFile, Source, SourceDraft, SourceOptions, VersionStatus,
};
use vuckup::services::keystone::KeystoneClient;
use vuckup::store::secrets::accounts;
use vuckup::AppState;

#[derive(Clone, Default)]
struct Mock {
    folders: Arc<Mutex<Vec<String>>>,
    uploads: Arc<Mutex<Vec<String>>>,
    /// Folders that exist (and are listed) but `resolve` does not report.
    existing: Arc<Mutex<Vec<(String, String)>>>,
    /// Names whose creation answers 409 without being listed.
    conflicted: Arc<Mutex<Vec<String>>>,
}

async fn buckets(State(_): State<Mock>, headers: HeaderMap) -> (StatusCode, Json<Value>) {
    if headers
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        != Some("Bearer test-bot-key")
    {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "bad key" })),
        );
    }
    (
        StatusCode::OK,
        Json(json!([{
            "id": "11111111-1111-1111-1111-111111111111",
            "name": "backups",
            "can_upload": true,
            "can_download": true,
            "user_storage_limit": 0
        }])),
    )
}

async fn resolve() -> StatusCode {
    StatusCode::NOT_FOUND
}

async fn list_folders(State(mock): State<Mock>) -> Json<Value> {
    let folders: Vec<Value> = mock
        .existing
        .lock()
        .unwrap()
        .iter()
        .map(|(name, id)| json!({ "id": id, "name": name, "parent_id": null }))
        .collect();
    Json(json!({ "folders": folders, "files": [], "path": [] }))
}

async fn create_folder(
    State(mock): State<Mock>,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    let name = body["name"].as_str().unwrap_or("?").to_string();
    if mock.conflicted.lock().unwrap().contains(&name) {
        return (
            StatusCode::CONFLICT,
            Json(json!({ "detail": format!("folder '{name}' already exists in this location") })),
        );
    }
    mock.folders
        .lock()
        .unwrap()
        .push(format!("{}|parent={}", name, body["parent_id"]));
    (
        StatusCode::OK,
        Json(json!({ "id": Uuid::new_v4().to_string() })),
    )
}

async fn upload(State(mock): State<Mock>, mut multipart: Multipart) -> Json<Value> {
    let mut file_name = String::from("unknown");
    while let Some(field) = multipart.next_field().await.unwrap() {
        let name = field.name().unwrap_or_default().to_string();
        if name == "file" {
            file_name = field.file_name().unwrap_or("unknown").to_string();
            let bytes = field.bytes().await.unwrap();
            mock.uploads
                .lock()
                .unwrap()
                .push(format!("file:{file_name}:{}", bytes.len()));
        } else {
            let text = field.text().await.unwrap();
            mock.uploads.lock().unwrap().push(format!("{name}={text}"));
        }
    }
    Json(json!({
        "file": { "id": Uuid::new_v4().to_string(), "name": file_name },
        "duplicate": false
    }))
}

async fn spawn_mock() -> (String, Mock) {
    let mock = Mock::default();
    let app = Router::new()
        .route("/api/bot/buckets", get(buckets))
        .route("/api/bot/folders/resolve", get(resolve))
        .route("/api/bot/folders", get(list_folders).post(create_folder))
        .route("/api/bot/files", post(upload))
        .with_state(mock.clone());

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (format!("http://{addr}"), mock)
}

async fn state_in(dir: &std::path::Path) -> Arc<AppState> {
    let settings = Settings {
        data_dir: dir.join("data"),
        backup_root: dir.join("backups"),
        database_path: dir.join("data/vuckup.db"),
        server: ServerConfig::default(),
        api_token: None,
        admin_password: None,
        keyring_service: "vuckup-keystone-test".to_string(),
        secret_backend: SecretBackend::File,
        encryption_token: Some("keystone-test-token".to_string()),
        version_keep: None,
    };
    AppState::new(settings).await.unwrap()
}

fn fixture_source() -> Source {
    Source::new(SourceDraft {
        name: "Prod / Postgres".to_string(),
        engine: EngineKind::Postgres,
        host: Some("localhost".to_string()),
        port: Some(5432),
        database: "appdb".to_string(),
        username: Some("backup".to_string()),
        options: SourceOptions::default(),
        backup_dir: None,
        keystone: None,
        keystone_target_id: None,
        keystone_bucket: None,
    })
}

fn artifact(dir: &std::path::Path, name: &str, contents: &[u8]) -> ArtifactInfo {
    std::fs::write(dir.join(name), contents).unwrap();
    ArtifactInfo {
        name: name.to_string(),
        kind: "schema+data".to_string(),
        size_bytes: contents.len() as i64,
        blake3: blake3::hash(contents).to_hex().to_string(),
    }
}

#[tokio::test]
async fn uploads_artifacts_into_a_created_folder_chain() {
    let (base_url, mock) = spawn_mock().await;
    let tmp = tempfile::tempdir().unwrap();
    let state = state_in(tmp.path()).await;

    let mut source = fixture_source();
    // The upload folder mirrors the local backup folder.
    source.backup_dir = Some("vuckup/prod".to_string());
    source.keystone_bucket = Some("backups".to_string());
    state
        .secrets
        .set(
            &accounts::keystone_bot_key(&source.id.to_string()),
            "test-bot-key",
        )
        .unwrap();

    let version_dir = tmp.path().join("2026-12-11-19-50-00");
    std::fs::create_dir_all(&version_dir).unwrap();
    let artifact = artifact(&version_dir, "postgres.sql", b"SELECT 1;\n");
    let manifest = Manifest {
        format_version: 1,
        version: ManifestVersion {
            id: Uuid::new_v4(),
            label: None,
            created_at: Utc::now(),
        },
        source: ManifestSource::from(&source),
        artifacts: vec![artifact.clone()],
        tools: vec![],
        duration_ms: 1,
        checksum: "checksum".to_string(),
    };
    std::fs::write(
        version_dir.join("manifest.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();

    let version = BackupVersion {
        id: manifest.version.id,
        source_id: source.id,
        source_name: source.name.clone(),
        label: None,
        status: VersionStatus::Completed,
        dir: version_dir.to_string_lossy().to_string(),
        size_bytes: artifact.size_bytes,
        artifact_count: 1,
        checksum: Some("checksum".to_string()),
        manifest: Some(manifest),
        remote: None,
        error: None,
        created_at: Utc::now(),
        completed_at: Some(Utc::now()),
    };

    let target = KeystoneConfig {
        base_url,
        upload_manifest: true,
    };

    let files: Vec<RemoteFile> = vuckup::services::keystone::upload_stored_version(
        &state,
        &source,
        &target,
        "test-bot-key",
        &version,
    )
    .await
    .unwrap();

    assert_eq!(files.len(), 2, "artifact + manifest");
    assert_eq!(files[0].artifact, "postgres.sql");
    assert_eq!(files[0].folder_path, "/vuckup/prod/2026-12-11-19-50-00");
    assert_eq!(
        files[1].folder_path, files[0].folder_path,
        "manifest goes in the same folder"
    );

    let uploads = mock.uploads.lock().unwrap().clone();
    assert!(uploads.iter().any(|f| f == "bucket=backups"));
    assert!(uploads.iter().any(|f| f == "on_conflict=overwrite"));
    assert!(uploads.iter().any(|f| f == "file:postgres.sql:10"));
    assert!(uploads.iter().any(|f| f.starts_with("file:manifest.json:")));
    assert!(
        uploads.iter().any(|f| f.starts_with("folder_id=")),
        "uploads carry the resolved folder id: {uploads:?}"
    );

    let folders = mock.folders.lock().unwrap().clone();
    assert_eq!(folders.len(), 3, "vuckup/prod/<version>: {folders:?}");
    assert!(folders[0].starts_with("vuckup|parent=null"));
    assert!(folders[1].starts_with("prod|parent="));
    assert!(folders[2].starts_with("2026-12-11-19-50-00|parent="));
}

#[tokio::test]
async fn upload_without_a_bucket_names_the_missing_setting() {
    let (base_url, _mock) = spawn_mock().await;
    let tmp = tempfile::tempdir().unwrap();
    let state = state_in(tmp.path()).await;
    let source = fixture_source();
    let version = BackupVersion {
        id: Uuid::new_v4(),
        source_id: source.id,
        source_name: source.name.clone(),
        label: None,
        status: VersionStatus::Completed,
        dir: tmp
            .path()
            .join("2026-12-11-19-50-00")
            .to_string_lossy()
            .to_string(),
        size_bytes: 0,
        artifact_count: 0,
        checksum: None,
        manifest: None,
        remote: None,
        error: None,
        created_at: Utc::now(),
        completed_at: None,
    };
    let target = KeystoneConfig {
        base_url,
        upload_manifest: false,
    };
    let err = vuckup::services::keystone::upload_version(
        &state,
        &source,
        &target,
        "test-bot-key",
        &version,
        &[],
    )
    .await
    .unwrap_err();
    assert!(err.to_string().contains("no Keystone bucket"), "{err}");
}

#[tokio::test]
async fn saved_server_supplies_the_connection_not_the_bucket() {
    let tmp = tempfile::tempdir().unwrap();
    let state = state_in(tmp.path()).await;

    let mut target = KeystoneTarget::new("Saved", "https://keystone.example", true);
    target.is_default = true;
    state.store.insert_keystone_target(&target).unwrap();

    let mut source = fixture_source();
    source.keystone_target_id = Some(target.id);
    source.keystone_bucket = Some("database1".to_string());

    let resolved = vuckup::services::keystone::resolve_keystone(&state, &source)
        .unwrap()
        .unwrap();
    assert_eq!(resolved.target_id, Some(target.id));
    assert_eq!(resolved.config.base_url, "https://keystone.example");

    // The bucket belongs to the source, so the server config never carries it.
    source.keystone_bucket = None;
    let resolved = vuckup::services::keystone::resolve_keystone(&state, &source)
        .unwrap()
        .unwrap();
    assert_eq!(resolved.config.base_url, "https://keystone.example");
}

#[tokio::test]
async fn a_conflicting_folder_is_reused_when_it_is_visible() {
    let (base_url, mock) = spawn_mock().await;
    let tmp = tempfile::tempdir().unwrap();
    let state = state_in(tmp.path()).await;

    mock.conflicted.lock().unwrap().push("prod".to_string());
    mock.existing
        .lock()
        .unwrap()
        .push(("prod".to_string(), Uuid::new_v4().to_string()));

    let client = KeystoneClient::new(state.http.clone(), &base_url, "test-bot-key");
    let segments = vec!["prod".to_string(), "2026-12-11-19-50-00".to_string()];
    let folder = client
        .ensure_folder("backups", "11111111-1111-1111-1111-111111111111", &segments)
        .await
        .unwrap();
    assert!(folder.is_some());

    let folders = mock.folders.lock().unwrap().clone();
    assert_eq!(folders.len(), 1, "only the version folder is created");
    assert!(folders[0].starts_with("2026-12-11-19-50-00|parent="));
}

#[tokio::test]
async fn a_trashed_folder_produces_an_actionable_error() {
    let (base_url, mock) = spawn_mock().await;
    let tmp = tempfile::tempdir().unwrap();
    let state = state_in(tmp.path()).await;

    mock.conflicted.lock().unwrap().push("prod".to_string());

    let client = KeystoneClient::new(state.http.clone(), &base_url, "test-bot-key");
    let segments = vec!["prod".to_string(), "2026-12-11-19-50-00".to_string()];
    let err = client
        .ensure_folder("backups", "11111111-1111-1111-1111-111111111111", &segments)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("trash"), "{err}");
}

#[tokio::test]
async fn test_target_reports_missing_bucket_access() {
    let (base_url, _mock) = spawn_mock().await;
    let tmp = tempfile::tempdir().unwrap();
    let state = state_in(tmp.path()).await;
    let err =
        vuckup::services::keystone::test_target(&state.http, &base_url, "test-bot-key", "nope")
            .await
            .unwrap_err();
    assert!(err.to_string().contains("cannot access bucket"), "{err}");

    let ok =
        vuckup::services::keystone::test_target(&state.http, &base_url, "test-bot-key", "backups")
            .await
            .unwrap();
    assert!(ok.contains("can upload"), "{ok}");

    let listing =
        vuckup::services::keystone::test_target(&state.http, &base_url, "test-bot-key", "")
            .await
            .unwrap();
    assert!(listing.contains("writable"), "{listing}");
}
