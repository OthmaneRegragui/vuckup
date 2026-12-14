use std::net::IpAddr;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerConfig {
    pub host: IpAddr,
    pub port: u16,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            // Listen on every interface. `--host 127.0.0.1` or
            // VUCKUP_SERVER_HOST keeps it on loopback when that is wanted.
            host: IpAddr::from([0, 0, 0, 0]),
            port: 8080,
        }
    }
}

impl ServerConfig {
    pub fn address(&self) -> String {
        format!("{}:{}", self.host, self.port)
    }

    pub fn is_loopback(&self) -> bool {
        self.host.is_loopback()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_address_is_host_colon_port() {
        let server = ServerConfig {
            host: IpAddr::from([127, 0, 0, 1]),
            port: 9000,
        };
        assert_eq!(server.address(), "127.0.0.1:9000");
        assert!(server.is_loopback());
    }

    #[test]
    fn default_binds_every_interface_on_8080() {
        let server = ServerConfig::default();
        assert_eq!(server.address(), "0.0.0.0:8080");
        assert!(!server.is_loopback());
    }
}
