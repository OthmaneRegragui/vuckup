//! Keystone bot API integration: HTTP client, folder scaffolding, artifact
//! uploads, and target verification.

mod client;
mod folder;
mod target;
mod upload;

pub use client::{KbBucket, KeystoneClient, UploadedFile};
pub use folder::normalize_folder;
pub use target::{resolve_keystone, test_target, ResolvedKeystone};
pub use upload::{upload_stored_version, upload_version};
