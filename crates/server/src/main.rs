//! Command that runs the registry server

use actix_web::{web, App, HttpServer};
use clap::{Parser, Subcommand};
use migration::{Migrator, MigratorTrait};
use mmmpm_common::dsse::Envelope;
use mmmpm_server::{
    configure, with_sources, Limits, Registry, RegistryError, Storage, StorageError,
};
use sea_orm::{Database, DbConn, DbErr};
use semver::Version;
use std::env;
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use thiserror::Error;

const DEFAULT_ADDRESS: &str = "127.0.0.1:8080";
const DEFAULT_REGISTRY_URL: &str = "http://127.0.0.1:8080";
const DEFAULT_STORAGE: &str = "mmmpm-files";
const DEFAULT_DATABASE_URL: &str =
    "postgres://mmmpm:mmmpm_dev_password@localhost:5432/mmmpm_registry";

/// Registry server of mmmpm
///
/// The settings are environment variables, see docs/ops/README.md. The commands for the operator
/// need the same settings as the server.
#[derive(Parser)]
#[command(name = "mmmpm-server", version)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Run the server. This is the default
    Serve,
    /// Remove a version with its files, or a whole package
    Remove {
        /// Package name
        name: String,
        /// Version to remove. Without it, all versions are removed and the name is blocked
        #[arg(long)]
        version: Option<Version>,
        /// Explanation, which everyone can read who asks for the release
        #[arg(long)]
        reason: String,
        /// Do not ask
        #[arg(long)]
        yes: bool,
    },
    /// Accept no new releases and owners for a name
    Block {
        /// Package name
        name: String,
        /// Explanation, which the owner can read
        #[arg(long)]
        reason: String,
    },
    /// Accept releases for a blocked name again
    Unblock {
        /// Package name
        name: String,
    },
    /// Give a name to a new owner, for example after all keys were lost
    ResetOwner {
        /// Output of `mmmpm key request-reset`, or `-` for the standard input
        request: PathBuf,
        /// Do not ask
        #[arg(long)]
        yes: bool,
    },
}

/// Reason why the server stops
#[derive(Debug, Error)]
enum ServerError {
    #[error("Failed to connect to the database")]
    Connect(#[source] DbErr),
    #[error("Failed to update the tables of the database")]
    Migrate(#[source] DbErr),
    #[error("Failed to open the storage")]
    Storage(#[from] StorageError),
    #[error("{variable} has to be a number of bytes, not '{value}'")]
    Size {
        variable: &'static str,
        value: String,
        source: std::num::ParseIntError,
    },
    #[error(transparent)]
    Registry(#[from] RegistryError),
    #[error("Failed to read the request")]
    ReadRequest(#[source] io::Error),
    #[error("The request is not the output of `mmmpm key request-reset`")]
    ParseRequest(#[source] serde_json::Error),
    #[error("There is no terminal for a question. Add --yes if you are sure")]
    CannotAsk,
    #[error("Failed to ask a question")]
    Ask(#[source] io::Error),
    #[error("Nothing was changed")]
    Declined,
    #[error("Failed to listen on {address}")]
    Listen {
        address: String,
        source: std::io::Error,
    },
    #[error("The server failed")]
    Run(#[source] std::io::Error),
}

#[actix_web::main]
async fn main() -> ExitCode {
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Error: {}", with_sources(&error));
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<(), ServerError> {
    match Cli::parse().command {
        None | Some(Command::Serve) => serve().await,
        Some(Command::Remove {
            name,
            version,
            reason,
            yes,
        }) => {
            let registry = open_registry(connect().await?)?;
            let what = version.as_ref().map_or_else(
                || format!("all versions of '{name}' and block the name"),
                |version| format!("version {version} of '{name}'"),
            );
            confirm(&format!("Remove {what}? This cannot be undone."), yes)?;
            let removal = registry.remove(&name, version.as_ref(), &reason).await?;
            println!(
                "Removed {} releases and {} files",
                removal.releases, removal.deleted
            );
            if removal.missing > 0 {
                eprintln!(
                    "{} files are not in the storage. If MMMPM_STORAGE is not the one of the server, correct it and repeat the command",
                    removal.missing
                );
            }
            if !removal.sharing.is_empty() {
                eprintln!(
                    "Files of the removed releases stay available, because these releases have them too: {}",
                    removal.sharing.join(", ")
                );
            }
            Ok(())
        }
        Some(Command::Block { name, reason }) => {
            let registry = open_registry(connect().await?)?;
            registry.block(&name, Some(&reason)).await?;
            println!("The registry accepts nothing new for '{name}'");
            Ok(())
        }
        Some(Command::Unblock { name }) => {
            let registry = open_registry(connect().await?)?;
            registry.block(&name, None).await?;
            println!("The owner of '{name}' can publish again");
            Ok(())
        }
        Some(Command::ResetOwner { request, yes }) => {
            let envelope = read_request(&request)?;
            let registry = open_registry(connect().await?)?;
            let reset = registry.check_reset(&envelope).await?;
            println!("Name: {}", reset.name);
            reset
                .old_keys
                .iter()
                .for_each(|key| println!("Old key: {key}"));
            reset
                .new_keys
                .iter()
                .for_each(|key| println!("New key: {key}"));
            confirm(
                "Give the name to the new keys? Compare them with the person who asked for it.",
                yes,
            )?;
            registry.reset_owner(&envelope).await?;
            println!("The name '{}' has a new owner", reset.name);
            if let Some(reason) = reset.blocked {
                println!("The name is still blocked: {reason}");
            }
            Ok(())
        }
    }
}

async fn serve() -> Result<(), ServerError> {
    let address = setting("MMMPM_LISTEN", DEFAULT_ADDRESS);
    let db = connect().await?;
    Migrator::up(&db, None)
        .await
        .map_err(ServerError::Migrate)?;
    let registry = open_registry(db)?;

    println!("Serving the registry {} on {address}", registry.url());
    let registry = web::Data::new(registry);
    HttpServer::new(move || App::new().app_data(registry.clone()).configure(configure))
        .bind(&address)
        .map_err(|source| ServerError::Listen { address, source })?
        .run()
        .await
        .map_err(ServerError::Run)
}

async fn connect() -> Result<DbConn, ServerError> {
    Database::connect(setting("DATABASE_URL", DEFAULT_DATABASE_URL))
        .await
        .map_err(ServerError::Connect)
}

/// Registry with the settings from the environment
fn open_registry(db: DbConn) -> Result<Registry, ServerError> {
    let url = setting("MMMPM_REGISTRY_URL", DEFAULT_REGISTRY_URL);
    let storage = Storage::open(&setting("MMMPM_STORAGE", DEFAULT_STORAGE), aws_options())?;
    let defaults = Limits::default();
    let limits = Limits {
        package: size("MMMPM_MAX_PACKAGE_SIZE", defaults.package)?,
        release: size("MMMPM_MAX_RELEASE_SIZE", defaults.release)?,
    };
    let registry = Registry::new(db, url, storage).with_limits(limits);
    Ok(match env::var("MMMPM_DOWNLOAD_URL") {
        Ok(url) => registry.with_download_url(url),
        Err(_) => registry,
    })
}

/// Read the signed request of a new owner from a file, or from the standard input for `-`.
fn read_request(path: &Path) -> Result<Envelope, ServerError> {
    let read = || {
        if path == Path::new("-") {
            io::read_to_string(io::stdin())
        } else {
            std::fs::read_to_string(path)
        }
    };
    let text = read().map_err(ServerError::ReadRequest)?;
    serde_json::from_str(&text).map_err(ServerError::ParseRequest)
}

/// Ask the operator, unless the command line already has the answer.
fn confirm(question: &str, yes: bool) -> Result<(), ServerError> {
    if yes {
        return Ok(());
    }
    if !io::stdin().is_terminal() {
        return Err(ServerError::CannotAsk);
    }
    print!("{question} [y/N] ");
    let answer = io::stdout()
        .flush()
        .and_then(|()| io::stdin().lines().next().transpose())
        .map_err(ServerError::Ask)?
        .unwrap_or_default();
    if matches!(answer.trim().to_lowercase().as_str(), "y" | "yes") {
        Ok(())
    } else {
        Err(ServerError::Declined)
    }
}

/// Settings of the S3 client, such as `AWS_ACCESS_KEY_ID` and `AWS_ENDPOINT`
fn aws_options() -> impl Iterator<Item = (String, String)> {
    env::vars_os()
        .filter_map(|(name, value)| Some((name.into_string().ok()?, value.into_string().ok()?)))
        .filter(|(name, _)| name.starts_with("AWS_"))
}

fn size(variable: &'static str, default: u64) -> Result<u64, ServerError> {
    env::var(variable).map_or(Ok(default), |value| {
        value.parse().map_err(|source| ServerError::Size {
            variable,
            value,
            source,
        })
    })
}

fn setting(variable: &str, default: &str) -> String {
    env::var(variable).unwrap_or_else(|_| default.to_string())
}
