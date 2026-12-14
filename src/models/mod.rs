//! Domain types, one file per model. Everything is re-exported here so callers
//! can keep using `crate::models::*` regardless of how the files are split.

mod engine;
mod keystone;
mod manifest;
mod remote;
mod schedule;
mod source;
mod version;

pub use engine::EngineKind;
pub use keystone::{KeystoneConfig, KeystoneDefaults, KeystoneTarget};
pub use manifest::{ArtifactInfo, Manifest, ManifestSource, ManifestVersion};
pub use remote::{RemoteFile, RemoteUpload};
pub use schedule::{weekday_name, Frequency, Schedule};
pub use source::{Source, SourceDraft, SourceOptions};
pub use version::{BackupVersion, VersionStatus};
