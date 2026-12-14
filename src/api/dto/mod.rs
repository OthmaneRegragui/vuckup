//! Request/response shapes for the HTTP API, grouped by resource.

mod common;
mod settings;
mod source;
mod version;

pub use common::{MessageResponse, StatsDto, TestResponse};
pub use settings::{
    keystone_target_dto, KeystoneTargetDto, KeystoneTargetRequest, SettingsDto,
    TestKeystoneRequest, UpdateKeystoneDefaultsRequest,
};
pub use source::{
    keystone_dto, source_dto, CreateSourceRequest, KeystoneDto, KeystoneRequest, SourceDto,
    UpdateSourceRequest,
};
pub use version::{
    BackupResponse, CreateBackupRequest, PruneRequest, VersionDetailDto, VersionDto, VersionsQuery,
};
