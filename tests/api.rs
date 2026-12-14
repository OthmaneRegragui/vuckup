//! End-to-end HTTP tests that drive the router directly (no network) with a
//! temporary data directory and an SQLite source.

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use axum::Router;
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tower::ServiceExt;

use vuckup::config::{SecretBackend, ServerConfig, Settings};
use vuckup::AppState;

struct Harness {
    app: Router,
    dir: tempfile::TempDir,
}

impl Harness {
    async fn new(token: Option<&str>) -> Self {
        Self::build(token, None).await
    }

    async fn with_password(password: &str) -> Self {
        Self::build(None, Some(password.to_string())).await
    }

    async fn build(token: Option<&str>, admin_password: Option<String>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let settings = Settings {
            data_dir: dir.path().join("data"),
            backup_root: dir.path().join("backups"),
            database_path: dir.path().join("data/vuckup.db"),
            server: ServerConfig::default(),
            api_token: token.map(str::to_string),
            admin_password,
            keyring_service: "vuckup-integration-test".to_string(),
            secret_backend: SecretBackend::File,
            encryption_token: Some("integration-test-token".to_string()),
            version_keep: None,
        };
        let state = AppState::new(settings).await.unwrap();
        Self {
            app: vuckup::api::router(state),
            dir,
        }
    }

    async fn send(&self, request: Request<Body>) -> (StatusCode, Value) {
        let response = self.app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        (status, value)
    }

    async fn get(&self, path: &str) -> (StatusCode, Value) {
        self.send(Request::get(path).body(Body::empty()).unwrap())
            .await
    }

    async fn get_with_token(&self, path: &str, token: &str) -> (StatusCode, Value) {
        self.send(
            Request::get(path)
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
    }

    async fn get_html(&self, path: &str) -> (StatusCode, String) {
        let response = self
            .app
            .clone()
            .oneshot(Request::get(path).body(Body::empty()).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (status, String::from_utf8_lossy(&bytes).into_owned())
    }

    async fn post(&self, path: &str, token: &str, body: Value) -> (StatusCode, Value) {
        self.send(
            Request::post(path)
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
    }

    async fn put(&self, path: &str, token: &str, body: Value) -> (StatusCode, Value) {
        self.send(
            Request::put(path)
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
    }

    async fn download(&self, path: &str, token: &str) -> (StatusCode, Vec<u8>) {
        let response = self
            .app
            .clone()
            .oneshot(
                Request::get(path)
                    .header(header::AUTHORIZATION, format!("Bearer {token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (status, bytes.to_vec())
    }

    /// POST the login form and return the status plus the session cookie value.
    async fn login(&self, password: &str) -> (StatusCode, Option<String>) {
        let response = self
            .app
            .clone()
            .oneshot(
                Request::post("/api/auth/login")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(json!({ "password": password }).to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let cookie = response
            .headers()
            .get(header::SET_COOKIE)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.split(';').next())
            .map(str::to_string);
        (status, cookie)
    }

    async fn get_with_cookie(&self, path: &str, cookie: &str) -> (StatusCode, Value) {
        self.send(
            Request::get(path)
                .header(header::COOKIE, cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
    }

    async fn post_with_cookie(&self, path: &str, cookie: &str) -> (StatusCode, Value) {
        self.send(
            Request::post(path)
                .header(header::COOKIE, cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
    }

    async fn delete(&self, path: &str, token: &str) -> (StatusCode, Value) {
        self.send(
            Request::delete(path)
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
    }
}

fn sqlite_fixture(path: &std::path::Path) {
    let conn = rusqlite::Connection::open(path).unwrap();
    conn.execute_batch(
        r#"
        CREATE TABLE users (id INTEGER PRIMARY KEY, email TEXT NOT NULL);
        INSERT INTO users(email) VALUES ('alice@example.com');
        "#,
    )
    .unwrap();
}

fn source_payload(name: &str, database: &str) -> Value {
    json!({
        "name": name,
        "engine": "sqlite",
        "host": null,
        "port": null,
        "database": database,
        "username": null,
        "password": null,
        "options": {},
        "backup_dir": null,
        "keystone": null,
    })
}

#[tokio::test]
async fn health_is_public_and_reports_auth_mode() {
    let open = Harness::new(None).await;
    let (status, body) = open.get("/api/health").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["status"], "ok");
    assert_eq!(body["auth_required"], false);

    let guarded = Harness::new(Some("s3cret")).await;
    let (status, body) = guarded.get("/api/health").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["auth_required"], true);
}

#[tokio::test]
async fn protected_routes_require_a_valid_bearer_token() {
    let harness = Harness::new(Some("s3cret")).await;

    let (status, _) = harness.get("/api/sources").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, _) = harness.get_with_token("/api/sources", "wrong").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, body) = harness.get_with_token("/api/sources", "s3cret").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!([]));
}

#[tokio::test]
async fn source_lifecycle_backup_download_delete() {
    let harness = Harness::new(Some("token")).await;
    let token = "token";

    let db = harness.dir.path().join("app.db");
    sqlite_fixture(&db);

    let (status, source) = harness
        .post(
            "/api/sources",
            token,
            source_payload("demo", db.to_str().unwrap()),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "create source: {source}");
    let source_id = source["id"].as_str().unwrap().to_string();
    assert_eq!(source["engine"], "sqlite");
    assert_eq!(source["version_count"], 0);

    let (status, backup) = harness
        .post(
            &format!("/api/sources/{source_id}/backup"),
            token,
            json!({ "label": "nightly" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "backup: {backup}");
    assert_eq!(backup["version"]["status"], "completed");
    assert_eq!(backup["version"]["label"], "nightly");
    assert!(backup["version"]["artifact_count"].as_i64().unwrap() >= 1);
    let version_id = backup["version"]["id"].as_str().unwrap().to_string();

    let (status, versions) = harness
        .get_with_token(&format!("/api/sources/{source_id}/versions"), token)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(versions.as_array().unwrap().len(), 1);

    let (status, detail) = harness
        .get_with_token(&format!("/api/versions/{version_id}"), token)
        .await;
    assert_eq!(status, StatusCode::OK);
    let artifacts = detail["manifest"]["artifacts"].as_array().unwrap();
    assert!(!artifacts.is_empty());
    let artifact_name = artifacts[0]["name"].as_str().unwrap().to_string();
    assert!(!artifacts[0]["blake3"].as_str().unwrap().is_empty());

    let (status, bytes) = harness
        .download(
            &format!("/api/versions/{version_id}/artifacts/{artifact_name}"),
            token,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let text = String::from_utf8_lossy(&bytes);
    assert!(text.contains("CREATE TABLE users"), "artifact: {text}");

    let (status, _) = harness
        .send(
            Request::delete(format!("/api/sources/{source_id}"))
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);

    let (status, body) = harness.get_with_token("/api/sources", token).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!([]));
    assert!(!harness.dir.path().join("backups").join("demo").exists());
}

#[tokio::test]
async fn each_ui_page_is_served_from_its_own_html_file() {
    let harness = Harness::new(None).await;

    let pages = [
        ("/", "data-page=\"overview\""),
        ("/sources", "data-page=\"sources\""),
        ("/sources/new", "data-page=\"source\""),
        ("/sources/example/edit", "data-page=\"source\""),
        ("/sources/example/versions", "data-page=\"versions\""),
        ("/settings", "data-page=\"settings\""),
    ];

    for (path, marker) in pages {
        let (status, body) = harness.get_html(path).await;
        assert_eq!(status, StatusCode::OK, "{path}");
        assert!(body.contains(marker), "{path} is missing {marker}");
        assert!(
            body.contains("/static/app.js"),
            "{path} does not load app.js"
        );
        assert!(
            body.contains("/static/app.css"),
            "{path} does not load app.css"
        );
        assert!(
            body.contains("/static/icon.svg"),
            "{path} does not declare the icon"
        );
        assert!(
            body.contains("id=\"toasts\""),
            "{path} has no toast container"
        );
        assert!(
            body.contains("class=\"active\""),
            "{path} has no active nav entry"
        );
        assert!(!body.contains("widget:header"), "{path} has a header slot");
        assert!(!body.contains("widget:footer"), "{path} has a footer slot");
        assert!(
            !body.contains("widget:account"),
            "{path} has an account slot"
        );
        assert!(
            body.contains("id=\"logout\""),
            "{path} has no sign-out control"
        );
        assert!(!body.contains("{{NAV_"), "{path} has nav template tokens");
    }

    let (status, icon) = harness.get_html("/static/icon.svg").await;
    assert_eq!(status, StatusCode::OK);
    assert!(icon.starts_with("<svg"), "icon is not SVG: {icon}");
    assert!(icon.contains("viewBox=\"0 0 64 64\""));

    let (status, favicon) = harness.get_html("/favicon.ico").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(favicon, icon, "/favicon.ico serves the same SVG");

    let (status, _) = harness.get_html("/sources").await;
    assert_eq!(status, StatusCode::OK);

    let (status, login) = harness.get_html("/login").await;
    assert_eq!(status, StatusCode::OK);
    assert!(login.contains("data-page=\"login\""));
    assert!(login.contains("id=\"login-form\""));
    assert!(!login.contains("class=\"sidebar\""));
}

#[tokio::test]
async fn source_schedules_are_stored_validated_and_can_be_disabled() {
    let harness = Harness::new(Some("token")).await;
    let token = "token";
    let db = harness.dir.path().join("scheduled.db");
    sqlite_fixture(&db);

    let mut payload = source_payload("scheduled", db.to_str().unwrap());
    payload["schedule"] = json!({
        "frequency": "weekly",
        "weekday": 5,
        "time": "3:30",
        "timezone": "Europe/Berlin"
    });
    let (status, source) = harness.post("/api/sources", token, payload).await;
    assert_eq!(status, StatusCode::OK, "create source: {source}");
    assert_eq!(source["schedule"]["frequency"], "weekly");
    assert_eq!(source["schedule"]["weekday"], 5);
    assert_eq!(source["schedule"]["time"], "03:30");
    assert_eq!(source["schedule"]["timezone"], "Europe/Berlin");
    assert!(
        source["next_backup_at"].is_string(),
        "the server computes the first run: {source}"
    );

    let id = source["id"].as_str().unwrap();
    // Editing other fields without a schedule keeps the rule.
    let mut rename = source_payload("scheduled-renamed", db.to_str().unwrap());
    rename.as_object_mut().unwrap().remove("schedule");
    let (status, updated) = harness
        .put(&format!("/api/sources/{id}"), token, rename)
        .await;
    assert_eq!(status, StatusCode::OK, "update: {updated}");
    assert_eq!(
        updated["schedule"]["frequency"], "weekly",
        "an omitted schedule leaves the existing rule alone"
    );

    // An explicit null disables automatic backups.
    let mut disable = source_payload("scheduled-renamed", db.to_str().unwrap());
    disable["schedule"] = Value::Null;
    let (status, updated) = harness
        .put(&format!("/api/sources/{id}"), token, disable)
        .await;
    assert_eq!(status, StatusCode::OK, "update: {updated}");
    assert_eq!(updated["schedule"], Value::Null);
    assert_eq!(updated["next_backup_at"], Value::Null);

    let mut weekly = source_payload("scheduled-renamed", db.to_str().unwrap());
    weekly["schedule"] = json!({
        "frequency": "monthly",
        "day": 31,
        "time": "04:15",
        "timezone": "UTC"
    });
    let (status, updated) = harness
        .put(&format!("/api/sources/{id}"), token, weekly)
        .await;
    assert_eq!(status, StatusCode::OK, "update: {updated}");
    assert_eq!(updated["schedule"]["frequency"], "monthly");
    assert_eq!(updated["schedule"]["day"], 31);

    let mut broken = source_payload("scheduled-renamed", db.to_str().unwrap());
    broken["schedule"] = json!({
        "frequency": "daily",
        "time": "03:00",
        "timezone": "Mars/Olympus"
    });
    let (status, body) = harness
        .put(&format!("/api/sources/{id}"), token, broken)
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "unknown zone: {body}");

    let mut bad_time = source_payload("scheduled-renamed", db.to_str().unwrap());
    bad_time["schedule"] = json!({
        "frequency": "daily",
        "time": "25:99",
        "timezone": "UTC"
    });
    let (status, _) = harness
        .put(&format!("/api/sources/{id}"), token, bad_time)
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // An omitted schedule on update leaves the monthly rule in place.
    let mut rename = source_payload("scheduled-final", db.to_str().unwrap());
    rename.as_object_mut().unwrap().remove("schedule");
    let (status, updated) = harness
        .put(&format!("/api/sources/{id}"), token, rename)
        .await;
    assert_eq!(status, StatusCode::OK, "update: {updated}");
    assert_eq!(updated["schedule"]["frequency"], "monthly");
}

#[tokio::test]
async fn keystone_defaults_and_custom_backup_folders() {
    let harness = Harness::new(Some("token")).await;
    let token = "token";

    let (status, settings) = harness.get_with_token("/api/settings", token).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(settings["keystone"], Value::Null);

    let (status, settings) = harness
        .put(
            "/api/settings/keystone",
            token,
            json!({
                "base_url": "http://127.0.0.1:1/",
                // Ignored by the current schema, still accepted from old clients.
                "bucket": "backups",
                "bot_key": "bot-secret",
                "upload_manifest": false,
            }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "settings: {settings}");
    assert_eq!(settings["keystone"]["base_url"], "http://127.0.0.1:1");
    assert_eq!(settings["keystone"]["upload_manifest"], false);
    assert_eq!(settings["keystone"]["has_bot_key"], true);
    // The bot key is never returned.
    assert!(settings["keystone"]["bot_key"].is_null());
    // The legacy endpoint creates a named target that also appears in the list.
    let targets = settings["keystone_targets"].as_array().unwrap();
    assert_eq!(targets.len(), 1);
    assert_eq!(targets[0]["id"], settings["keystone"]["id"]);

    let db = harness.dir.path().join("app.db");
    sqlite_fixture(&db);

    let mut payload = source_payload("demo", db.to_str().unwrap());
    payload["backup_dir"] = json!("./database1");
    payload["keystone_bucket"] = json!(" backups ");
    let (status, source) = harness.post("/api/sources", token, payload).await;
    assert_eq!(status, StatusCode::OK, "create source: {source}");
    assert_eq!(source["backup_dir"], "database1");
    assert_eq!(source["keystone_bucket"], "backups");

    let source_id = source["id"].as_str().unwrap().to_string();
    let (status, backup) = harness
        .post(
            &format!("/api/sources/{source_id}/backup"),
            token,
            json!({ "upload": false }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "backup: {backup}");
    let dir = backup["version"]["dir"].as_str().unwrap();
    assert!(
        dir.contains("/backups/database1/"),
        "custom backup folder is used: {dir}"
    );

    let mut escaping = source_payload("escape", db.to_str().unwrap());
    escaping["backup_dir"] = json!("../outside");
    let (status, _) = harness.post("/api/sources", token, escaping).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let (status, settings) = harness
        .send(
            Request::delete("/api/settings/keystone")
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(settings["keystone"], Value::Null);
}

#[tokio::test]
async fn invalid_source_payloads_are_rejected() {
    let harness = Harness::new(None).await;

    let (status, body) = harness
        .post("/api/sources", "", json!({ "name": "  " }))
        .await;
    // Deserialization fails before the handler runs; axum replies 422.
    assert!(
        status == StatusCode::UNPROCESSABLE_ENTITY || status == StatusCode::BAD_REQUEST,
        "unexpected status {status}: {body}"
    );

    let (status, _) = harness
        .send(
            Request::post("/api/sources")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    source_payload("demo", "/definitely/not/here.db").to_string(),
                ))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // MySQL TLS policies are validated up front instead of failing at dump time.
    for (value, accepted) in [
        ("prefer", true),
        ("verify", true),
        ("disable", true),
        ("bogus", false),
    ] {
        let (status, body) = harness
            .post(
                "/api/sources",
                "",
                json!({
                    "name": format!("mysql-{value}"),
                    "engine": "mysql",
                    "host": "db.internal",
                    "port": 3306,
                    "database": "appdb",
                    "username": "backup",
                    "options": { "mysql_tls": value },
                }),
            )
            .await;
        if accepted {
            assert!(status.is_success(), "{status}: {body}");
        } else {
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
            assert!(
                body["detail"].as_str().unwrap_or("").contains("mysql_tls"),
                "{body}"
            );
        }
    }
}

#[tokio::test]
async fn admin_password_login_issues_and_revokes_a_session_cookie() {
    let harness = Harness::with_password("correct horse battery").await;

    // The login page and auth endpoints stay public while the API is guarded.
    let (status, _) = harness.get_html("/login").await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = harness.get("/api/sources").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, session) = harness.get("/api/auth/session").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(session["auth_required"], true);
    assert_eq!(session["login_enabled"], true);
    assert_eq!(session["authenticated"], false);

    // A wrong password is rejected without handing out a cookie.
    let (status, cookie) = harness.login("wrong password").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(cookie.is_none());

    // The right password yields an HttpOnly session cookie.
    let (status, cookie) = harness.login("correct horse battery").await;
    assert_eq!(status, StatusCode::OK);
    let cookie = cookie.expect("login should set a session cookie");

    let (status, body) = harness.get_with_cookie("/api/sources", &cookie).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!([]));

    let (status, body) = harness.get_with_cookie("/api/auth/session", &cookie).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["authenticated"], true);

    // Logout clears the server-side session.
    let (status, _) = harness.post_with_cookie("/api/auth/logout", &cookie).await;
    assert_eq!(status, StatusCode::OK);

    let (status, _) = harness.get_with_cookie("/api/sources", &cookie).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn keystone_servers_are_managed_as_a_list() {
    let harness = Harness::new(Some("token")).await;
    let token = "token";

    let (status, first) = harness
        .post(
            "/api/keystone-targets",
            token,
            json!({
                "name": "Primary",
                "base_url": "https://primary.example/",
                "bot_key": "primary-key",
            }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "first target: {first}");
    assert_eq!(first["is_default"], true, "first server becomes default");
    assert_eq!(first["has_bot_key"], true);
    assert_eq!(first["base_url"], "https://primary.example");
    let first_id = first["id"].as_str().unwrap().to_string();

    let (status, second) = harness
        .post(
            "/api/keystone-targets",
            token,
            json!({
                "name": "Archive",
                "base_url": "https://archive.example",
            }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "second target: {second}");
    assert_eq!(second["is_default"], false);
    assert!(
        second.get("bucket").is_none(),
        "the bucket belongs to sources, not servers"
    );
    let second_id = second["id"].as_str().unwrap().to_string();

    let (status, list) = harness.get_with_token("/api/keystone-targets", token).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list.as_array().unwrap().len(), 2);

    // Promote the second server and verify the settings summary follows.
    let (status, _) = harness
        .post(
            &format!("/api/keystone-targets/{second_id}/default"),
            token,
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::OK);

    let (status, settings) = harness.get_with_token("/api/settings", token).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(settings["keystone"]["id"], second_id.as_str());
    assert_eq!(settings["keystone_targets"].as_array().unwrap().len(), 2);

    let db = harness.dir.path().join("app.db");
    sqlite_fixture(&db);
    let mut payload = source_payload("demo", db.to_str().unwrap());
    payload["keystone_target_id"] = json!(first_id);
    payload["keystone_bucket"] = json!("backups");
    let (status, source) = harness.post("/api/sources", token, payload).await;
    assert_eq!(status, StatusCode::OK, "create source: {source}");
    assert_eq!(source["keystone_target_id"], first_id.as_str());
    assert_eq!(source["keystone_bucket"], "backups");
    let source_id = source["id"].as_str().unwrap().to_string();

    // Deleting a referenced server clears the reference instead of cascading.
    let (status, _) = harness
        .delete(&format!("/api/keystone-targets/{first_id}"), token)
        .await;
    assert_eq!(status, StatusCode::OK);

    let (status, source) = harness
        .get_with_token(&format!("/api/sources/{source_id}"), token)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(source["keystone_target_id"], Value::Null);

    let (status, list) = harness.get_with_token("/api/keystone-targets", token).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list.as_array().unwrap().len(), 1);
}
