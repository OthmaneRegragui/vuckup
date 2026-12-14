//! Version layout, artifact hashing, and retention. Callers keep using
//! `services::versions::*`; the implementation is split by concern.

mod artifacts;
mod paths;
mod prune;

pub use artifacts::{artifact_infos, artifact_path, manifest_checksum, write_manifest};
pub use paths::{
    normalize_backup_dir, remove_empty_source_root, remove_version_dir, slugify, source_root,
    version_dir, version_dir_name,
};
pub use prune::{delete_one, prune, PruneReport};
