//! Higher-level application services: running backups, version management,
//! restores, and Keystone uploads. Each service is independent of the CLI and
//! HTTP layers so both can share it.

pub mod backup;
pub mod keystone;
pub mod restore;
pub mod schedule;
pub mod versions;
