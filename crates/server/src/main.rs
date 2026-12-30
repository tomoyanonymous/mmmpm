//! Command that runs the registry server

use actix_web::{web, App, HttpServer};
use migration::{Migrator, MigratorTrait};
use mmmpm_server::{configure, with_sources, Limits, Registry, Storage, StorageError};
use sea_orm::{Database, DbErr};
use std::env;
use std::process::ExitCode;
use thiserror::Error;

const DEFAULT_ADDRESS: &str = "127.0.0.1:8080";
const DEFAULT_REGISTRY_URL: &str = "http://127.0.0.1:8080";
const DEFAULT_STORAGE: &str = "mmmpm-files";
const DEFAULT_DATABASE_URL: &str =
    "postgres://mmmpm:mmmpm_dev_password@localhost:5432/mmmpm_registry";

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
    let address = setting("MMMPM_LISTEN", DEFAULT_ADDRESS);
    let url = setting("MMMPM_REGISTRY_URL", DEFAULT_REGISTRY_URL);
    let storage = Storage::open(&setting("MMMPM_STORAGE", DEFAULT_STORAGE), aws_options())?;
    let defaults = Limits::default();
    let limits = Limits {
        package: size("MMMPM_MAX_PACKAGE_SIZE", defaults.package)?,
        release: size("MMMPM_MAX_RELEASE_SIZE", defaults.release)?,
    };
    let db = Database::connect(setting("DATABASE_URL", DEFAULT_DATABASE_URL))
        .await
        .map_err(ServerError::Connect)?;
    Migrator::up(&db, None)
        .await
        .map_err(ServerError::Migrate)?;

    println!("Serving the registry {url} on {address}");
    let registry = Registry::new(db, url, storage).with_limits(limits);
    let registry = web::Data::new(match env::var("MMMPM_DOWNLOAD_URL") {
        Ok(url) => registry.with_download_url(url),
        Err(_) => registry,
    });
    HttpServer::new(move || App::new().app_data(registry.clone()).configure(configure))
        .bind(&address)
        .map_err(|source| ServerError::Listen { address, source })?
        .run()
        .await
        .map_err(ServerError::Run)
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
