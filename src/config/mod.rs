//! Deployment settings parsed from the environment. `Settings` is re-exported
//! here so existing `config::Settings` paths keep working.

mod secrets;
mod server;
mod settings;

pub use secrets::SecretBackend;
pub use server::ServerConfig;
pub use settings::Settings;
