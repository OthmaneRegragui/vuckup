use std::path::{Component, Path, PathBuf};

use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::error::{AppError, AppResult};
use crate::models::{BackupVersion, Source};

/// Normalize a per-source backup folder. Accepts `./database1`, `database1`,
/// or an absolute path; strips `.` components, rejects `..`, and treats an
/// empty value as "use the default root".
pub fn normalize_backup_dir(value: Option<String>) -> AppResult<Option<String>> {
    let Some(value) = value else {
        return Ok(None);
    };
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if Path::new(trimmed)
        .components()
        .any(|component| component == Component::ParentDir)
    {
        return Err(AppError::BadRequest(
            "backup folder cannot contain '..'".into(),
        ));
    }
    let mut normalized = trimmed;
    while let Some(rest) = normalized.strip_prefix("./") {
        normalized = rest;
    }
    let normalized = normalized.trim_end_matches('/');
    if normalized.is_empty() {
        return Ok(None);
    }
    Ok(Some(normalized.to_string()))
}

/// Filesystem-safe source slug used in version paths.
pub fn slugify(name: &str) -> String {
    let mut out = String::new();
    let mut last_dash = false;
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if !last_dash && !out.is_empty() {
            out.push('-');
            last_dash = true;
        }
        if out.len() >= 64 {
            break;
        }
    }
    let trimmed = out.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "source".to_string()
    } else {
        trimmed
    }
}

/// Human-readable, lexicographically sortable version directory name:
/// `2026-12-14-10-12-50` (UTC, matching the timestamps in the manifest).
pub fn version_dir_name(created_at: DateTime<Utc>) -> String {
    created_at.format("%Y-%m-%d-%H-%M-%S").to_string()
}

/// Root directory that holds a source's versions. A per-source `backup_dir`
/// relative path is resolved against the global backup root.
pub fn source_root(backup_root: &Path, source: &Source) -> PathBuf {
    match source
        .backup_dir
        .as_deref()
        .filter(|d| !d.trim().is_empty())
    {
        Some(dir) => {
            let path = Path::new(dir);
            if path.is_absolute() {
                path.to_path_buf()
            } else {
                backup_root.join(path)
            }
        }
        None => backup_root.join(slugify(&source.name)),
    }
}

/// Directory for a new version. Names have second resolution, so a second
/// backup of the same source inside the same second gets the version id's
/// first characters appended instead of sharing an existing directory.
pub fn version_dir(
    backup_root: &Path,
    source: &Source,
    created_at: DateTime<Utc>,
    id: Uuid,
) -> PathBuf {
    let root = source_root(backup_root, source);
    let name = version_dir_name(created_at);
    let dir = root.join(&name);
    if dir.exists() {
        return root.join(format!("{name}-{}", &id.to_string()[..4]));
    }
    dir
}

pub fn remove_version_dir(version: &BackupVersion) -> AppResult<()> {
    let dir = PathBuf::from(&version.dir);
    match std::fs::remove_dir_all(&dir) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(AppError::Internal(format!(
            "failed to delete '{}': {e}",
            dir.display()
        ))),
    }
}

/// Remove a source's default version root when it is empty (best effort; a
/// non-empty directory is left untouched, as are permission errors). Custom
/// `backup_dir` folders are user-nominated, so they are never removed
/// automatically.
pub fn remove_empty_source_root(backup_root: &Path, source: &Source) {
    if source
        .backup_dir
        .as_deref()
        .is_some_and(|dir| !dir.trim().is_empty())
    {
        return;
    }
    let _ = std::fs::remove_dir(source_root(backup_root, source));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn demo_source() -> Source {
        Source::new(crate::models::SourceDraft {
            name: "Demo App".into(),
            engine: crate::models::EngineKind::Sqlite,
            host: None,
            port: None,
            database: "/tmp/demo.db".into(),
            username: None,
            options: Default::default(),
            backup_dir: None,
            keystone: None,
            keystone_target_id: None,
            keystone_bucket: None,
        })
    }

    fn utc(value: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(value)
            .unwrap()
            .with_timezone(&Utc)
    }

    #[test]
    fn slugify_is_stable_and_safe() {
        assert_eq!(slugify("My App / Prod"), "my-app-prod");
        assert_eq!(slugify("--Hello__World--"), "hello-world");
        assert_eq!(slugify(""), "source");
        assert_eq!(slugify("✅"), "source");
        assert!(slugify(&"a".repeat(200)).len() <= 64);
    }

    #[test]
    fn version_dir_name_is_readable_and_sortable() {
        let created = utc("2026-12-11T19:50:00Z");
        assert_eq!(version_dir_name(created), "2026-12-11-19-50-00");
        assert!(version_dir_name(created) < version_dir_name(utc("2026-12-12T03:00:00Z")));
        assert!(version_dir_name(utc("2026-12-11T09:59:59Z")) < version_dir_name(created));
    }

    #[test]
    fn a_taken_second_gets_a_unique_suffix() {
        let root = std::env::temp_dir().join(format!("vuckup-paths-{}", Uuid::new_v4()));
        let source = demo_source();
        let created = utc("2026-12-11T19:50:00Z");
        let id = Uuid::parse_str("ab12cd34-0000-0000-0000-000000000000").unwrap();

        let first = version_dir(&root, &source, created, id);
        assert_eq!(
            first.file_name().and_then(|n| n.to_str()),
            Some("2026-12-11-19-50-00")
        );
        std::fs::create_dir_all(&first).unwrap();

        let second = version_dir(&root, &source, created, id);
        assert_eq!(
            second.file_name().and_then(|n| n.to_str()),
            Some("2026-12-11-19-50-00-ab12")
        );
        // The next second is unaffected by the earlier collision.
        let third = version_dir(&root, &source, utc("2026-12-11T19:50:01Z"), id);
        assert_eq!(
            third.file_name().and_then(|n| n.to_str()),
            Some("2026-12-11-19-50-01")
        );

        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn backup_dirs_accept_dot_prefixes_and_reject_traversal() {
        assert_eq!(
            normalize_backup_dir(Some("./database1".into())).unwrap(),
            Some("database1".to_string())
        );
        assert_eq!(
            normalize_backup_dir(Some("  db/two/ ".into())).unwrap(),
            Some("db/two".to_string())
        );
        assert_eq!(normalize_backup_dir(Some("   ".into())).unwrap(), None);
        assert!(normalize_backup_dir(Some("../escape".into())).is_err());
        assert!(normalize_backup_dir(Some("a/../b".into())).is_err());
    }

    #[test]
    fn source_root_resolves_custom_backup_folders() {
        let source = demo_source();
        let root = Path::new("/backups");
        assert_eq!(
            source_root(root, &source),
            PathBuf::from("/backups/demo-app")
        );

        let mut custom = source.clone();
        custom.backup_dir = Some("database1".into());
        assert_eq!(
            source_root(root, &custom),
            PathBuf::from("/backups/database1")
        );

        custom.backup_dir = Some("/mnt/database2".into());
        assert_eq!(source_root(root, &custom), PathBuf::from("/mnt/database2"));
    }
}
