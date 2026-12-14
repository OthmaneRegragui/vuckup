//! Command-line interface. `args` holds the clap surface, each other module
//! owns one command family. `cli::run` is the single entry point from
//! `main.rs`.

mod args;
mod backups;
mod common;
mod keystone;
mod restore;
mod server;
mod sources;
mod versions;

pub use args::Cli;

use crate::error::AppResult;

use args::Command;

pub async fn run(cli: Cli) -> AppResult<()> {
    match cli.command {
        Command::Init => server::init().await,
        Command::Serve(args) => server::serve(args).await,
        Command::Source { command } => sources::source_command(command).await,
        Command::Backup(args) => backups::backup_one(args).await,
        Command::BackupAll(args) => backups::backup_all(args).await,
        Command::Versions(args) => versions::list_versions(args).await,
        Command::Show { version } => versions::show_version(&version).await,
        Command::Prune(args) => versions::prune(args).await,
        Command::Restore(args) => restore::restore_version(args).await,
        Command::Keystone { command } => keystone::keystone_command(command).await,
        Command::Stat => versions::stat().await,
        Command::Repair => keystone::repair().await,
    }
}
