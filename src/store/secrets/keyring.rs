use std::path::PathBuf;

/// Determine whether a Secret Service / native keyring is likely available.
///
/// On Linux the Secret Service lives behind the session D-Bus. On headless
/// hosts there is no such bus, so we avoid paying a connection timeout and go
/// straight to the encrypted-file fallback.
pub(super) fn keyring_reachable() -> bool {
    #[cfg(target_os = "linux")]
    {
        if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some() {
            return true;
        }
        if let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR") {
            return PathBuf::from(runtime).join("bus").exists();
        }
        false
    }
    #[cfg(not(target_os = "linux"))]
    {
        true
    }
}
