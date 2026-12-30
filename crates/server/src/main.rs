//! Command that runs the registry server

use actix_web::{web, App, HttpServer};
use clap::{Parser, Subcommand};
use migration::{Migrator, MigratorTrait};
use mmmpm_common::crypto::PublicKey;
use mmmpm_common::dsse::Envelope;
use mmmpm_server::{
    configure, with_sources, Limits, Policy, Protection, Registry, RegistryError, Storage,
    StorageError, Turnstile,
};
use sea_orm::{ConnectOptions, Database, DbConn, DbErr};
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

/// Connections to the database. Receiving a release needs one while its files are stored, so there
/// have to be more than releases that are received at the same time.
const MAX_CONNECTIONS: u32 = 20;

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
    /// Accept no new names, releases and keys in the whole registry
    Pause {
        /// Explanation, which authors can read
        #[arg(long)]
        reason: String,
    },
    /// End a pause
    Resume,
    /// Let a key register names without the check in the browser
    ConfirmKey {
        /// Output of `mmmpm key show`
        key: PublicKey,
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
    #[error("Failed to prepare the check for new keys")]
    Turnstile(#[source] reqwest::Error),
    #[error("Set both MMMPM_TURNSTILE_SITE_KEY and MMMPM_TURNSTILE_SECRET_KEY, or none of them")]
    IncompleteTurnstile,
    #[error("Failed to read the policy {path}")]
    Policy { path: String, source: io::Error },
    #[error("Set both MMMPM_POLICY_FILE and MMMPM_POLICY_VERSION, or none of them")]
    IncompletePolicy,
    #[error("MMMPM_TRUST_PROXY has to be 'true' or 'false', not '{0}'")]
    TrustProxy(String),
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
        Some(Command::Pause { reason }) => {
            open_registry(connect().await?)?.pause(&reason).await?;
            println!("The registry accepts nothing new until 'mmmpm-server resume'");
            Ok(())
        }
        Some(Command::Resume) => {
            open_registry(connect().await?)?.resume().await?;
            println!("The registry accepts new releases again");
            Ok(())
        }
        Some(Command::ConfirmKey { key }) => {
            open_registry(connect().await?)?.confirm_key(&key).await?;
            println!("{key} can register names. If the registry has a policy, its owner still has to agree to it");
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
    let protection = protection()?;
    if protection.turnstile.is_none() {
        eprintln!("Every key can register names, because MMMPM_TURNSTILE_SITE_KEY and MMMPM_TURNSTILE_SECRET_KEY are not set");
    }
    let registry = open_registry(db)?.with_protection(protection);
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
    let mut options = ConnectOptions::new(setting("DATABASE_URL", DEFAULT_DATABASE_URL));
    options.max_connections(MAX_CONNECTIONS);
    Database::connect(options)
        .await
        .map_err(ServerError::Connect)
}

/// Registry with the settings from the environment
/// Registry without the protection against misuse, which the commands of the operator do not need
fn open_registry(db: DbConn) -> Result<Registry, ServerError> {
    let url = setting("MMMPM_REGISTRY_URL", DEFAULT_REGISTRY_URL);
    let storage = Storage::open(&setting("MMMPM_STORAGE", DEFAULT_STORAGE), aws_options())?;
    let defaults = Limits::default();
    let limits = Limits {
        package: size("MMMPM_MAX_PACKAGE_SIZE", defaults.package)?,
        release: size("MMMPM_MAX_RELEASE_SIZE", defaults.release)?,
    };
    let registry = Registry::new(db, url, storage).with_limits(limits);
    Ok(match optional("MMMPM_DOWNLOAD_URL") {
        Some(url) => registry.with_download_url(url),
        None => registry,
    })
}

/// Settings against misuse from the environment
fn protection() -> Result<Protection, ServerError> {
    let turnstile = match (
        optional("MMMPM_TURNSTILE_SITE_KEY"),
        optional("MMMPM_TURNSTILE_SECRET_KEY"),
    ) {
        (Some(site_key), Some(secret_key)) => {
            let turnstile = Turnstile::new(site_key, secret_key).map_err(ServerError::Turnstile)?;
            Some(match optional("MMMPM_TURNSTILE_VERIFY_URL") {
                Some(url) => turnstile.with_verify_url(url),
                None => turnstile,
            })
        }
        (None, None) => None,
        _ => return Err(ServerError::IncompleteTurnstile),
    };
    let policy = match (
        optional("MMMPM_POLICY_FILE"),
        optional("MMMPM_POLICY_VERSION"),
    ) {
        (Some(path), Some(version)) => {
            let text = std::fs::read_to_string(&path)
                .map_err(|source| ServerError::Policy { path, source })?;
            Some(Policy::new(version, text))
        }
        (None, None) => None,
        _ => return Err(ServerError::IncompletePolicy),
    };
    let trust_proxy = match optional("MMMPM_TRUST_PROXY").as_deref() {
        None | Some("false") => false,
        Some("true") => true,
        Some(other) => return Err(ServerError::TrustProxy(other.to_string())),
    };
    let defaults = Protection::default();
    Ok(Protection {
        turnstile,
        policy,
        trust_proxy,
        package_total: size("MMMPM_MAX_PACKAGE_TOTAL", defaults.package_total)?,
        registry_total: size("MMMPM_MAX_REGISTRY_TOTAL", defaults.registry_total)?,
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
        .filter(|(_, value)| !value.is_empty())
}

fn size(variable: &'static str, default: u64) -> Result<u64, ServerError> {
    optional(variable).map_or(Ok(default), |value| {
        value.parse().map_err(|source| ServerError::Size {
            variable,
            value,
            source,
        })
    })
}

fn setting(variable: &str, default: &str) -> String {
    optional(variable).unwrap_or_else(|| default.to_string())
}

/// Value of an environment variable. An empty one counts as not set.
fn optional(variable: &str) -> Option<String> {
    env::var(variable).ok().filter(|value| !value.is_empty())
}
