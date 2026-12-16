//! Real PostgreSQL and MySQL backup/restore integration tests.
//!
//! These tests run when the corresponding environment variables are set:
//!
//! PostgreSQL:
//!   VUCKUP_TEST_PG_HOST, VUCKUP_TEST_PG_PORT, VUCKUP_TEST_PG_USER,
//!   VUCKUP_TEST_PG_PASSWORD (optional), VUCKUP_TEST_PG_ADMIN_DB (default postgres)
//!
//! MySQL/MariaDB:
//!   VUCKUP_TEST_MYSQL_HOST, VUCKUP_TEST_MYSQL_PORT, VUCKUP_TEST_MYSQL_USER,
//!   VUCKUP_TEST_MYSQL_PASSWORD
//!
//! The configured MySQL user needs privileges to create/drop temporary
//! databases. Tests are skipped when the variables are absent so `cargo test`
//! still works on machines without database servers.

use std::process::Stdio;

use chrono::Utc;
use tokio::process::Command;
use uuid::Uuid;

use vuckup::config::{SecretBackend, ServerConfig, Settings};
use vuckup::engines::{self, DumpContext};
use vuckup::models::{EngineKind, Source, SourceOptions, VersionStatus};
use vuckup::services::{backup, restore};
use vuckup::store::secrets::accounts;
use vuckup::AppState;

struct PgConfig {
    host: String,
    port: Option<u16>,
    user: String,
    password: Option<String>,
    admin_db: String,
}

struct MysqlConfig {
    host: String,
    port: Option<u16>,
    user: String,
    password: Option<String>,
}

fn env_nonempty(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn pg_config() -> Option<PgConfig> {
    let host = env_nonempty("VUCKUP_TEST_PG_HOST")?;
    Some(PgConfig {
        host,
        port: env_nonempty("VUCKUP_TEST_PG_PORT").and_then(|p| p.parse().ok()),
        user: env_nonempty("VUCKUP_TEST_PG_USER").unwrap_or_else(|| "postgres".into()),
        password: env_nonempty("VUCKUP_TEST_PG_PASSWORD"),
        admin_db: env_nonempty("VUCKUP_TEST_PG_ADMIN_DB").unwrap_or_else(|| "postgres".into()),
    })
}

fn mysql_config() -> Option<MysqlConfig> {
    let host = env_nonempty("VUCKUP_TEST_MYSQL_HOST")?;
    Some(MysqlConfig {
        host,
        port: env_nonempty("VUCKUP_TEST_MYSQL_PORT").and_then(|p| p.parse().ok()),
        user: env_nonempty("VUCKUP_TEST_MYSQL_USER").unwrap_or_else(|| "root".into()),
        password: env_nonempty("VUCKUP_TEST_MYSQL_PASSWORD"),
    })
}

fn pg_args(cfg: &PgConfig, database: &str) -> Vec<String> {
    let mut args = vec![
        "--no-psqlrc".to_string(),
        "--set=ON_ERROR_STOP=1".to_string(),
        format!("--host={}", cfg.host),
        format!("--username={}", cfg.user),
        format!("--dbname={database}"),
    ];
    if let Some(port) = cfg.port {
        args.push(format!("--port={port}"));
    }
    args
}

async fn run_psql(cfg: &PgConfig, database: &str, sql: &str) -> String {
    let mut command = Command::new("psql");
    command
        .args(pg_args(cfg, database))
        .arg("--quiet")
        .arg("--tuples-only")
        .arg("--no-align")
        .arg("--command")
        .arg(sql)
        .stdin(Stdio::null());
    if let Some(password) = &cfg.password {
        command.env("PGPASSWORD", password);
    } else {
        command.env_remove("PGPASSWORD");
    }
    let output = command
        .output()
        .await
        .expect("psql must be on PATH for the PostgreSQL integration test");
    assert!(
        output.status.success(),
        "psql failed: {}\nSQL: {sql}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

async fn drop_pg_db(cfg: &PgConfig, database: &str) {
    let mut command = Command::new("psql");
    command
        .args(pg_args(cfg, &cfg.admin_db))
        .arg("--command")
        .arg(format!("DROP DATABASE IF EXISTS {database} WITH (FORCE);"))
        .stdin(Stdio::null());
    if let Some(password) = &cfg.password {
        command.env("PGPASSWORD", password);
    }
    let _ = command.output().await;
}

fn mysql_args(cfg: &MysqlConfig) -> Vec<String> {
    let mut args = vec![
        "--protocol=TCP".to_string(),
        format!("--host={}", cfg.host),
        format!("--user={}", cfg.user),
        "--default-character-set=utf8mb4".to_string(),
    ];
    if let Some(port) = cfg.port {
        args.push(format!("--port={port}"));
    }
    args
}

async fn run_mysql(cfg: &MysqlConfig, database: Option<&str>, sql: &str) -> String {
    let mut command = Command::new("mysql");
    command.args(mysql_args(cfg));
    if let Some(database) = database {
        command.arg(format!("--database={database}"));
    }
    command
        .arg("--batch")
        .arg("--skip-column-names")
        .arg("--execute")
        .arg(sql)
        .stdin(Stdio::null());
    if let Some(password) = &cfg.password {
        command.env("MYSQL_PWD", password);
    } else {
        command.env_remove("MYSQL_PWD");
    }
    let output = command
        .output()
        .await
        .expect("mysql must be on PATH for the MySQL integration test");
    assert!(
        output.status.success(),
        "mysql failed: {}\nSQL: {sql}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

async fn drop_mysql_db(cfg: &MysqlConfig, database: &str) {
    let _ = run_mysql(cfg, None, &format!("DROP DATABASE IF EXISTS `{database}`;")).await;
}

async fn state_in(dir: &std::path::Path) -> std::sync::Arc<AppState> {
    let settings = Settings {
        data_dir: dir.join("data"),
        backup_root: dir.join("backups"),
        database_path: dir.join("data/vuckup.db"),
        server: ServerConfig::default(),
        api_token: None,
        admin_password: None,
        keyring_service: "vuckup-db-integration-test".to_string(),
        secret_backend: SecretBackend::File,
        encryption_token: Some("db-integration-test-token".to_string()),
        version_keep: None,
    };
    AppState::new(settings).await.unwrap()
}

async fn register_source(state: &AppState, source: &Source, password: Option<&str>) {
    state.store.insert_source(source).unwrap();
    if let Some(password) = password.filter(|p| !p.is_empty()) {
        state
            .secrets
            .set(&accounts::db_password(&source.id.to_string()), password)
            .unwrap();
    }
}

fn make_source(
    name: String,
    engine: EngineKind,
    cfg_host: &str,
    cfg_port: Option<u16>,
    cfg_user: &str,
    database: &str,
) -> Source {
    let now = Utc::now();
    Source {
        id: Uuid::new_v4(),
        name,
        engine,
        host: Some(cfg_host.to_string()),
        port: cfg_port,
        database: database.to_string(),
        username: Some(cfg_user.to_string()),
        options: SourceOptions::default(),
        backup_dir: None,
        keystone: None,
        keystone_target_id: None,
        keystone_bucket: None,
        schedule: None,
        next_backup_at: None,
        created_at: now,
        updated_at: now,
    }
}

fn short_id() -> String {
    Uuid::new_v4().simple().to_string()[..12].to_string()
}

#[tokio::test]
async fn postgres_backup_and_restore_roundtrip_and_failures() {
    let Some(cfg) = pg_config() else {
        eprintln!("skipping PostgreSQL integration test: VUCKUP_TEST_PG_HOST is not set");
        return;
    };

    let suffix = short_id();
    let source_db = format!("vuckup_pg_src_{suffix}");
    let target_db = format!("vuckup_pg_dst_{suffix}");
    let missing_db = format!("vuckup_pg_missing_{suffix}");

    run_psql(
        &cfg,
        &cfg.admin_db,
        &format!("CREATE DATABASE {source_db};"),
    )
    .await;
    run_psql(
        &cfg,
        &cfg.admin_db,
        &format!("CREATE DATABASE {target_db};"),
    )
    .await;

    let tmp = tempfile::tempdir().unwrap();
    let state = state_in(tmp.path()).await;
    let source = make_source(
        format!("pg-int-{suffix}"),
        EngineKind::Postgres,
        &cfg.host,
        cfg.port,
        &cfg.user,
        &source_db,
    );
    register_source(&state, &source, cfg.password.as_deref()).await;

    run_psql(
        &cfg,
        &source_db,
        r#"
        CREATE TABLE users (
            id SERIAL PRIMARY KEY,
            name TEXT NOT NULL,
            email TEXT UNIQUE,
            note TEXT,
            payload BYTEA
        );
        CREATE TABLE posts (
            id BIGSERIAL PRIMARY KEY,
            user_id INTEGER NOT NULL REFERENCES users(id),
            title TEXT,
            body TEXT,
            created_at TIMESTAMPTZ NOT NULL DEFAULT '2024-01-02 03:04:05+00'
        );
        CREATE INDEX idx_posts_user ON posts(user_id);
        INSERT INTO users (name, email, note, payload) VALUES
            ('Alice', 'alice@example.com', NULL, NULL),
            ('Bob ''O''Brien', 'bob@example.com', E'line1\nline2\ttab', decode('00ff10', 'hex')),
            ('Женя 😀', 'unicode@example.com', E' quote " backslash \\ ', decode('deadbeef', 'hex'));
        INSERT INTO posts (user_id, title, body) VALUES
            (1, 'Hello', 'World'),
            (2, 'Second', NULL),
            (3, 'Unicode 🚀', 'данные');
        "#,
    )
    .await;

    let outcome = backup::backup_source(&state, &source, Some("integration".into()), false)
        .await
        .expect("PostgreSQL backup succeeds");
    assert_eq!(outcome.version.status, VersionStatus::Completed);
    let backup_file = std::path::Path::new(&outcome.version.dir).join("postgres.sql");
    let dump = std::fs::read_to_string(&backup_file).expect("postgres.sql exists");
    assert!(dump.contains("CREATE TABLE public.users"), "{dump}");
    assert!(dump.contains("PRIMARY KEY"), "{dump}");
    assert!(dump.contains("FOREIGN KEY"), "{dump}");
    assert!(dump.contains("CREATE INDEX idx_posts_user"), "{dump}");
    assert!(
        dump.contains("COPY public.users (id, name, email, note, payload) FROM stdin;"),
        "plain dump must include table data via COPY, not schema only:\n{dump}"
    );
    assert!(dump.contains("Alice"), "{dump}");
    assert!(dump.contains("Женя 😀"), "{dump}");
    assert!(dump.contains("setval('public.users_id_seq'"), "{dump}");
    assert!(dump.contains("setval('public.posts_id_seq'"), "{dump}");

    let users_query = "SELECT jsonb_agg(to_jsonb(t) ORDER BY t.id)::text FROM users t;";
    let posts_query = "SELECT jsonb_agg(to_jsonb(t) ORDER BY t.id)::text FROM posts t;";
    let source_users = run_psql(&cfg, &source_db, users_query).await;
    let source_posts = run_psql(&cfg, &source_db, posts_query).await;

    // Use the legacy restore entry point to verify it picks up host/port/user
    // from the manifest (including a non-default port such as 5433).
    restore::restore(
        &outcome.version,
        EngineKind::Postgres,
        &target_db,
        None,
        cfg.password.as_deref(),
        true,
    )
    .await
    .expect("PostgreSQL restore succeeds");

    let restored_users = run_psql(&cfg, &target_db, users_query).await;
    let restored_posts = run_psql(&cfg, &target_db, posts_query).await;
    assert_eq!(
        restored_users, source_users,
        "users rows differ after restore"
    );
    assert_eq!(
        restored_posts, source_posts,
        "posts rows differ after restore"
    );

    let next_user_id = run_psql(
        &cfg,
        &target_db,
        "INSERT INTO users (name, email) VALUES ('Dana', 'dana@example.com') RETURNING id;",
    )
    .await;
    assert_eq!(
        next_user_id, "4",
        "users sequence must continue after restore"
    );
    let next_post_id = run_psql(
        &cfg,
        &target_db,
        "INSERT INTO posts (user_id, title) VALUES (1, 'After restore') RETURNING id;",
    )
    .await;
    assert_eq!(
        next_post_id, "4",
        "posts sequence must continue after restore"
    );

    // Restore failure: missing target database must return a clear error with
    // psql's stderr, not a false success.
    let err = restore::restore(
        &outcome.version,
        EngineKind::Postgres,
        &missing_db,
        None,
        cfg.password.as_deref(),
        true,
    )
    .await
    .expect_err("restore into a missing database must fail");
    let message = err.to_string();
    assert!(message.contains("restore failed"), "{message}");
    assert!(
        message.contains("does not exist") || message.contains("FATAL"),
        "restore error should include the server's explanation: {message}"
    );

    // Backup failure: a missing source database must remove the partial file
    // and report the native dump error.
    let bad_out = tmp.path().join("bad-backup");
    let bad_source = make_source(
        format!("pg-bad-{suffix}"),
        EngineKind::Postgres,
        &cfg.host,
        cfg.port,
        &cfg.user,
        &missing_db,
    );
    let err = match engines::postgres::dump(&DumpContext {
        source: &bad_source,
        secret: cfg.password.as_deref().unwrap_or(""),
        out_dir: &bad_out,
    })
    .await
    {
        Ok(_) => panic!("backup of a missing database must fail"),
        Err(err) => err,
    };
    let message = err.to_string();
    assert!(message.contains("pg_dump"), "{message}");
    assert!(
        message.contains("does not exist") || message.contains("failed"),
        "{message}"
    );
    assert!(
        !bad_out.join("postgres.sql").exists(),
        "failed backup must not leave an artifact"
    );

    drop_pg_db(&cfg, &source_db).await;
    drop_pg_db(&cfg, &target_db).await;
}

#[tokio::test]
async fn mysql_backup_and_restore_roundtrip_and_failures() {
    let Some(cfg) = mysql_config() else {
        eprintln!("skipping MySQL integration test: VUCKUP_TEST_MYSQL_HOST is not set");
        return;
    };

    let suffix = short_id();
    let source_db = format!("vuckup_mysql_src_{suffix}");
    let target_db = format!("vuckup_mysql_dst_{suffix}");
    let missing_db = format!("vuckup_mysql_missing_{suffix}");

    run_mysql(
        &cfg,
        None,
        &format!(
            "CREATE DATABASE `{source_db}` CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci; \
             CREATE DATABASE `{target_db}` CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci;"
        ),
    )
    .await;

    let tmp = tempfile::tempdir().unwrap();
    let state = state_in(tmp.path()).await;
    let source = make_source(
        format!("mysql-int-{suffix}"),
        EngineKind::Mysql,
        &cfg.host,
        cfg.port,
        &cfg.user,
        &source_db,
    );
    register_source(&state, &source, cfg.password.as_deref()).await;

    run_mysql(
        &cfg,
        Some(&source_db),
        r#"
        CREATE TABLE users (
            id INT AUTO_INCREMENT PRIMARY KEY,
            name VARCHAR(255) NOT NULL,
            email VARCHAR(255) UNIQUE,
            note TEXT,
            payload BLOB
        );
        CREATE TABLE posts (
            id BIGINT AUTO_INCREMENT PRIMARY KEY,
            user_id INT NOT NULL,
            title VARCHAR(255),
            body TEXT,
            created_at TIMESTAMP NOT NULL DEFAULT '2024-01-02 03:04:05',
            CONSTRAINT fk_posts_user FOREIGN KEY (user_id) REFERENCES users(id)
        );
        CREATE INDEX idx_posts_user ON posts(user_id);
        INSERT INTO users (name, email, note, payload) VALUES
            ('Alice', 'alice@example.com', NULL, NULL),
            ('Bob ''O''Brien', 'bob@example.com', 'line1\nline2\ttab', X'00FF10'),
            ('Женя 😀', 'unicode@example.com', ' quote " backslash \\ ', X'DEADBEEF');
        INSERT INTO posts (user_id, title, body) VALUES
            (1, 'Hello', 'World'),
            (2, 'Second', NULL),
            (3, 'Unicode 🚀', 'данные');
        "#,
    )
    .await;

    let outcome = backup::backup_source(&state, &source, Some("integration".into()), false)
        .await
        .expect("MySQL backup succeeds");
    assert_eq!(outcome.version.status, VersionStatus::Completed);
    let backup_file = std::path::Path::new(&outcome.version.dir).join("mysql.sql");
    let dump = std::fs::read_to_string(&backup_file).expect("mysql.sql exists");
    assert!(dump.contains("CREATE TABLE `users`"), "{dump}");
    assert!(dump.contains("INSERT INTO `users`"), "{dump}");
    assert!(dump.contains("Alice"), "{dump}");
    assert!(dump.contains("Женя 😀"), "{dump}");

    let users_query = "SELECT id, HEX(name), IFNULL(HEX(email),'NULL'), IFNULL(HEX(note),'NULL'), IFNULL(HEX(payload),'NULL') FROM users ORDER BY id;";
    let posts_query = "SELECT id, user_id, IFNULL(HEX(title),'NULL'), IFNULL(HEX(body),'NULL'), DATE_FORMAT(created_at,'%Y-%m-%d %H:%i:%s') FROM posts ORDER BY id;";
    let source_users = run_mysql(&cfg, Some(&source_db), users_query).await;
    let source_posts = run_mysql(&cfg, Some(&source_db), posts_query).await;

    restore::restore(
        &outcome.version,
        EngineKind::Mysql,
        &target_db,
        None,
        cfg.password.as_deref(),
        true,
    )
    .await
    .expect("MySQL restore succeeds");

    let restored_users = run_mysql(&cfg, Some(&target_db), users_query).await;
    let restored_posts = run_mysql(&cfg, Some(&target_db), posts_query).await;
    assert_eq!(
        restored_users, source_users,
        "users rows differ after restore"
    );
    assert_eq!(
        restored_posts, source_posts,
        "posts rows differ after restore"
    );

    let next_user_id = run_mysql(
        &cfg,
        Some(&target_db),
        "INSERT INTO users (name, email) VALUES ('Dana', 'dana@example.com'); SELECT LAST_INSERT_ID();",
    )
    .await;
    assert_eq!(
        next_user_id, "4",
        "users AUTO_INCREMENT must continue after restore"
    );

    let err = restore::restore(
        &outcome.version,
        EngineKind::Mysql,
        &missing_db,
        None,
        cfg.password.as_deref(),
        true,
    )
    .await
    .expect_err("restore into a missing MySQL database must fail");
    let message = err.to_string();
    assert!(message.contains("restore failed"), "{message}");
    assert!(
        message.contains("Unknown database") || message.contains("ERROR"),
        "{message}"
    );

    let bad_out = tmp.path().join("bad-backup");
    let bad_source = make_source(
        format!("mysql-bad-{suffix}"),
        EngineKind::Mysql,
        &cfg.host,
        cfg.port,
        &cfg.user,
        &missing_db,
    );
    let err = match engines::mysql::dump(&DumpContext {
        source: &bad_source,
        secret: cfg.password.as_deref().unwrap_or(""),
        out_dir: &bad_out,
    })
    .await
    {
        Ok(_) => panic!("backup of a missing MySQL database must fail"),
        Err(err) => err,
    };
    let message = err.to_string();
    assert!(message.contains("mysqldump"), "{message}");
    assert!(
        message.contains("Unknown database") || message.contains("failed"),
        "{message}"
    );
    assert!(
        !bad_out.join("mysql.sql").exists(),
        "failed MySQL backup must not leave an artifact"
    );

    drop_mysql_db(&cfg, &source_db).await;
    drop_mysql_db(&cfg, &target_db).await;
}
