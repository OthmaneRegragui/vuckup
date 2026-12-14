//! HTTP handlers, grouped by resource. Shared validation/response helpers live
//! in `common`.

mod common;

pub mod auth;
pub mod backups;
pub mod keystone_targets;
pub mod settings;
pub mod sources;
pub mod system;
pub mod ui;
pub mod versions;
