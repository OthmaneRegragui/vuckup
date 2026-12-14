use crate::error::{AppError, AppResult};

/// Normalize a slash-separated Keystone folder path. `./database1` becomes
/// `database1`; empty segments and `.` components are dropped; `..` and
/// backslashes are rejected.
pub fn normalize_folder(folder: Option<String>) -> AppResult<Option<String>> {
    let folder = match folder {
        Some(folder) => folder,
        None => return Ok(None),
    };
    let mut segments = Vec::new();
    for segment in folder.split('/') {
        let segment = segment.trim();
        if segment.is_empty() || segment == "." {
            continue;
        }
        if segment == ".." || segment.contains('\\') {
            return Err(AppError::BadRequest(format!(
                "invalid Keystone folder segment '{segment}'"
            )));
        }
        segments.push(segment.to_string());
    }
    if segments.is_empty() {
        Ok(None)
    } else {
        Ok(Some(segments.join("/")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_normalization_strips_slashes_and_rejects_traversal() {
        assert_eq!(
            normalize_folder(Some("/backups/postgres/".into())).unwrap(),
            Some("backups/postgres".to_string())
        );
        assert_eq!(
            normalize_folder(Some("./database1".into())).unwrap(),
            Some("database1".to_string())
        );
        assert_eq!(normalize_folder(Some("   ".into())).unwrap(), None);
        assert!(normalize_folder(Some("a/../b".into())).is_err());
        assert!(normalize_folder(Some("a\\b".into())).is_err());
    }
}
