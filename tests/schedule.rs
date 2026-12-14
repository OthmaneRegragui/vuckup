//! A due schedule must claim its slot, run a real backup through the normal
//! service (including manifest creation), and never run the same slot twice.

use chrono::{Duration, Utc};

use vuckup::config::{SecretBackend, ServerConfig, Settings};
use vuckup::models::{
    EngineKind, Frequency, Schedule, Source, SourceDraft, SourceOptions, VersionStatus,
};
use vuckup::services::{backup, schedule};
use vuckup::AppState;

async fn state_in(dir: &std::path::Path) -> std::sync::Arc<AppState> {
    let settings = Settings {
        data_dir: dir.join("data"),
        backup_root: dir.join("backups"),
        database_path: dir.join("data/vuckup.db"),
        server: ServerConfig::default(),
        api_token: None,
        admin_password: None,
        keyring_service: "vuckup-schedule-test".to_string(),
        secret_backend: SecretBackend::File,
        encryption_token: Some("schedule-test-token".to_string()),
        version_keep: None,
    };
    AppState::new(settings).await.unwrap()
}

#[tokio::test]
async fn a_due_schedule_runs_a_backup_once_and_moves_to_the_next_slot() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("app.db");
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute_batch(
        r#"
        CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT NOT NULL);
        INSERT INTO notes(body) VALUES ('scheduled backup');
        "#,
    )
    .unwrap();
    drop(conn);

    let state = state_in(tmp.path()).await;
    let mut source = Source::new(SourceDraft {
        name: "nightly".to_string(),
        engine: EngineKind::Sqlite,
        host: None,
        port: None,
        database: db.to_string_lossy().to_string(),
        username: None,
        options: SourceOptions::default(),
        backup_dir: Some("nightly".to_string()),
        keystone: None,
        keystone_target_id: None,
        keystone_bucket: None,
    });
    source.schedule = Some(Schedule {
        frequency: Frequency::Daily,
        weekday: None,
        day: None,
        time: "03:00".to_string(),
        timezone: "UTC".to_string(),
    });
    source.next_backup_at = Some(Utc::now() - Duration::minutes(1));
    state.store.insert_source(&source).unwrap();

    let claimed = schedule::claim_due(&state).unwrap();
    assert_eq!(claimed.len(), 1, "the past-due source is claimed");
    let next = claimed[0].next_backup_at.expect("next run computed");
    assert!(
        next > Utc::now(),
        "the claim moves the slot forward: {next}"
    );
    assert!(
        schedule::claim_due(&state).unwrap().is_empty(),
        "the same slot cannot be claimed twice"
    );

    let stored = state.store.find_source(source.id).unwrap().unwrap();
    assert_eq!(stored.schedule, source.schedule);
    assert_eq!(stored.next_backup_at, Some(next));

    let outcome = backup::backup_source(&state, &stored, Some("scheduled".to_string()), false)
        .await
        .expect("scheduled backup runs");
    assert_eq!(outcome.version.status, VersionStatus::Completed);
    assert_eq!(outcome.version.label.as_deref(), Some("scheduled"));
    assert!(
        outcome.version.dir.contains("/nightly/"),
        "versions land in the source folder: {}",
        outcome.version.dir
    );
    let manifest = std::path::Path::new(&outcome.version.dir).join("manifest.json");
    assert!(
        manifest.is_file(),
        "manifest written at {}",
        manifest.display()
    );
    assert!(
        state
            .store
            .find_source(source.id)
            .unwrap()
            .unwrap()
            .next_backup_at
            == Some(next),
        "running the backup leaves the next slot unchanged"
    );
}

#[tokio::test]
async fn a_disabled_schedule_is_never_due() {
    let tmp = tempfile::tempdir().unwrap();
    let state = state_in(tmp.path()).await;

    let mut source = Source::new(SourceDraft {
        name: "manual".to_string(),
        engine: EngineKind::Sqlite,
        host: None,
        port: None,
        database: tmp.path().join("unused.db").to_string_lossy().to_string(),
        username: None,
        options: SourceOptions::default(),
        backup_dir: None,
        keystone: None,
        keystone_target_id: None,
        keystone_bucket: None,
    });
    source.next_backup_at = Some(Utc::now() - Duration::days(1));
    state.store.insert_source(&source).unwrap();

    assert!(
        schedule::claim_due(&state).unwrap().is_empty(),
        "a cached instant without a rule does nothing"
    );
}
