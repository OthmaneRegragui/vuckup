use std::net::IpAddr;

use clap::{Args, Parser, Subcommand};

use crate::models::EngineKind;

#[derive(Debug, Parser)]
#[command(
    name = "vuckup",
    version,
    about = "Versioned SQL database backups (PostgreSQL, MySQL, SQLite)",
    long_about = "Back up SQL databases into timestamped version directories, optionally upload \
                  them to a Keystone bucket through a bot API key, and restore them on demand."
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[allow(clippy::large_enum_variant)] // Parsed once at startup; stack size is irrelevant.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// Create the data directory, metadata database, and secret storage.
    Init,
    /// Start the HTTP API and web UI.
    Serve(ServeArgs),
    /// Manage database sources.
    Source {
        #[command(subcommand)]
        command: SourceCommand,
    },
    /// Back up one source.
    Backup(BackupArgs),
    /// Back up every configured source.
    BackupAll(BackupAllArgs),
    /// List versions for a source, newest first.
    Versions(VersionsArgs),
    /// Print a version's metadata and manifest as JSON.
    Show { version: String },
    /// Delete old versions by keep-count and/or age.
    Prune(PruneArgs),
    /// Restore a version into a target database.
    Restore(RestoreArgs),
    /// Keystone bot operations.
    Keystone {
        #[command(subcommand)]
        command: KeystoneCommand,
    },
    /// Print store statistics.
    Stat,
    /// Mark versions left pending by a crash as failed.
    Repair,
}

#[derive(Debug, Args)]
pub struct ServeArgs {
    /// Bind address (default 0.0.0.0, every interface).
    #[arg(long)]
    pub host: Option<IpAddr>,
    /// HTTP port (default 8080).
    #[arg(long)]
    pub port: Option<u16>,
}

#[allow(clippy::large_enum_variant)] // Parsed once at startup; stack size is irrelevant.
#[derive(Debug, Subcommand)]
pub enum SourceCommand {
    /// Add a database source.
    Add(AddSourceArgs),
    /// List configured sources.
    List,
    /// Show one source.
    Show { source: String },
    /// Remove a source (and, by default, its local versions).
    Remove {
        source: String,
        #[arg(long)]
        keep_versions: bool,
    },
    /// Test connectivity to the source database.
    Test { source: String },
    /// Store or rotate a source's database password.
    SetPassword {
        source: String,
        /// Read the password from stdin instead of prompting.
        #[arg(long)]
        stdin: bool,
    },
    /// Configure the Keystone upload target for a source.
    SetKeystone(SetKeystoneArgs),
    /// Change where a source's versions are written.
    SetBackupDir {
        source: String,
        /// Empty string resets to the default backup root.
        dir: String,
    },
    /// Configure or disable automatic backups.
    Schedule(SetScheduleArgs),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum ScheduleFrequency {
    Daily,
    Weekly,
    Monthly,
}

#[derive(Debug, Args)]
pub struct SetScheduleArgs {
    pub source: String,
    /// How often to run: daily, weekly, or monthly.
    #[arg(long, value_enum)]
    pub frequency: Option<ScheduleFrequency>,
    /// Weekday for weekly runs (1 = Monday … 7 = Sunday).
    #[arg(long)]
    pub weekday: Option<u8>,
    /// Day of month for monthly runs (1..=31).
    #[arg(long)]
    pub day: Option<u8>,
    /// Local time of day, 24-hour HH:MM.
    #[arg(long)]
    pub time: Option<String>,
    /// IANA time zone for the wall-clock time (default keeps the current one,
    /// or UTC for a new schedule).
    #[arg(long)]
    pub timezone: Option<String>,
    /// Turn automatic backups off for this source.
    #[arg(long)]
    pub disable: bool,
}

#[derive(Debug, Args)]
pub struct AddSourceArgs {
    #[arg(long)]
    pub name: String,
    #[arg(long, value_enum)]
    pub engine: EngineKind,
    #[arg(long)]
    pub host: Option<String>,
    #[arg(long)]
    pub port: Option<u16>,
    /// Database name (PostgreSQL/MySQL) or file path (SQLite).
    #[arg(long, alias = "path")]
    pub database: String,
    #[arg(long)]
    pub username: Option<String>,
    /// Password on the command line. Prefer --password-stdin or the prompt.
    #[arg(long)]
    pub password: Option<String>,
    /// Read the database password from stdin.
    #[arg(long)]
    pub password_stdin: bool,
    #[arg(long)]
    pub sslmode: Option<String>,
    /// MySQL/MariaDB TLS: prefer (encrypt, do not verify — the default),
    /// verify (validate the certificate), or disable.
    #[arg(long)]
    pub mysql_tls: Option<String>,
    /// Also export PostgreSQL roles (without passwords).
    #[arg(long)]
    pub include_globals: bool,
    /// Also write a binary SQLite snapshot alongside the SQL dump.
    #[arg(long)]
    pub sqlite_snapshot: bool,
    /// Abort a dump that runs longer than this many seconds.
    #[arg(long)]
    pub timeout_secs: Option<u64>,
    /// Extra argument passed to the native dump tool (repeatable).
    #[arg(long = "extra-arg")]
    pub extra_args: Vec<String>,
    #[arg(long)]
    pub backup_dir: Option<String>,
    #[arg(long)]
    pub keystone_url: Option<String>,
    /// Bucket that receives this source's uploads.
    #[arg(long)]
    pub keystone_bucket: Option<String>,
    #[arg(long)]
    pub keystone_bot_key: Option<String>,
    #[arg(long)]
    pub keystone_bot_key_stdin: bool,
}

#[derive(Debug, Args)]
pub struct BackupArgs {
    pub source: String,
    #[arg(long)]
    pub label: Option<String>,
    /// Skip the Keystone upload even when a target is configured.
    #[arg(long)]
    pub no_upload: bool,
}

#[derive(Debug, Args)]
pub struct BackupAllArgs {
    #[arg(long)]
    pub label: Option<String>,
    #[arg(long)]
    pub no_upload: bool,
}

#[derive(Debug, Args)]
pub struct VersionsArgs {
    pub source: String,
    #[arg(long, default_value_t = 20)]
    pub limit: usize,
}

#[derive(Debug, Args)]
pub struct PruneArgs {
    pub source: String,
    #[arg(long)]
    pub keep: Option<usize>,
    #[arg(long)]
    pub older_than_days: Option<u64>,
    #[arg(long)]
    pub dry_run: bool,
}

#[derive(Debug, Args)]
pub struct RestoreArgs {
    pub version: String,
    /// Target database name (or a PostgreSQL connection URI / libpq conninfo
    /// string). Defaults to connecting to the server recorded in the backup
    /// manifest unless --host/--port/--username or PG*/MYSQL_* env vars override.
    #[arg(long, aliases = ["database", "dbname", "target-db"])]
    pub target: String,
    /// Target database server hostname or Docker service name.
    #[arg(long, aliases = ["target-host", "db-host"])]
    pub host: Option<String>,
    /// Target database server port (for example 5433).
    #[arg(long, aliases = ["target-port", "db-port"])]
    pub port: Option<u16>,
    /// Target database username.
    #[arg(long, aliases = ["target-username", "user", "target-user"])]
    pub username: Option<String>,
    /// PostgreSQL sslmode for the restore connection.
    #[arg(long, aliases = ["target-sslmode"])]
    pub sslmode: Option<String>,
    /// Override the engine recorded in the version manifest.
    #[arg(long, value_enum)]
    pub engine: Option<EngineKind>,
    #[arg(long)]
    pub artifact: Option<String>,
    /// Target database password (otherwise PGPASSWORD/MYSQL_PWD, the source's
    /// stored password, or native auth).
    #[arg(long)]
    pub target_password: Option<String>,
    /// Confirm the destructive restore.
    #[arg(long)]
    pub yes: bool,
}

#[derive(Debug, Args)]
pub struct SetKeystoneArgs {
    pub source: String,
    #[arg(long)]
    pub url: Option<String>,
    /// Bucket that receives this source's uploads.
    #[arg(long)]
    pub bucket: Option<String>,
    #[arg(long)]
    pub bot_key: Option<String>,
    #[arg(long)]
    pub bot_key_stdin: bool,
    #[arg(long)]
    pub no_manifest: bool,
    /// Remove the Keystone target from this source.
    #[arg(long)]
    pub clear: bool,
}

#[derive(Debug, Subcommand)]
pub enum KeystoneCommand {
    /// Verify the bot key and bucket access.
    Test {
        /// Use this source's target and stored bot key.
        source: Option<String>,
        #[arg(long)]
        url: Option<String>,
        #[arg(long)]
        bucket: Option<String>,
        #[arg(long)]
        bot_key: Option<String>,
    },
    /// Upload an existing local version to Keystone.
    Upload { version: String },
}
