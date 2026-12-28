//! Command that runs the registry server

use actix_web::{web, App, HttpServer};
use migration::{Migrator, MigratorTrait};
use mmmpm_server::{configure, with_sources, Registry};
use sea_orm::{Database, DbErr};
use std::env;
use std::process::ExitCode;
use thiserror::Error;

const DEFAULT_ADDRESS: &str = "127.0.0.1:8080";
const DEFAULT_REGISTRY_URL: &str = "http://127.0.0.1:8080";
const DEFAULT_DATABASE_URL: &str =
    "postgres://mmmpm:mmmpm_dev_password@localhost:5432/mmmpm_registry";

/// Reason why the server stops
#[derive(Debug, Error)]
enum ServerError {
    #[error("Failed to connect to the database")]
    Connect(#[source] DbErr),
    #[error("Failed to update the tables of the database")]
    Migrate(#[source] DbErr),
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
    let db = Database::connect(setting("DATABASE_URL", DEFAULT_DATABASE_URL))
        .await
        .map_err(ServerError::Connect)?;
    Migrator::up(&db, None)
        .await
        .map_err(ServerError::Migrate)?;

    println!("Serving the registry {url} on {address}");
    let registry = web::Data::new(Registry::new(db, url));
    HttpServer::new(move || App::new().app_data(registry.clone()).configure(configure))
        .bind(&address)
        .map_err(|source| ServerError::Listen { address, source })?
        .run()
        .await
        .map_err(ServerError::Run)
}

fn setting(variable: &str, default: &str) -> String {
    env::var(variable).unwrap_or_else(|_| default.to_string())
}
