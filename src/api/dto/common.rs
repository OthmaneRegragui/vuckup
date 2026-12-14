use serde::Serialize;

use super::VersionDto;

#[derive(Debug, Serialize)]
pub struct MessageResponse {
    pub message: String,
}

#[derive(Debug, Serialize)]
pub struct TestResponse {
    pub ok: bool,
    pub message: String,
}

#[derive(Debug, Serialize)]
pub struct StatsDto {
    pub sources: i64,
    pub versions: i64,
    pub total_bytes: i64,
    pub recent_versions: Vec<VersionDto>,
}
