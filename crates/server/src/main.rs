//! mmmpm registry server

use actix_web::{get, web, App, HttpResponse, HttpServer, Responder};
use anyhow::Result;
use sea_orm::{Database, DbConn};
use std::sync::Arc;

/// Application state containing database connection
pub struct AppState {
    pub db: DbConn,
}

#[get("/health")]
async fn health(_data: web::Data<Arc<AppState>>) -> impl Responder {
    HttpResponse::Ok().json(serde_json::json!({
        "status": "ok",
        "database": "connected"
    }))
}

/// Initialize database connection
async fn init_db() -> Result<DbConn> {
    let database_url = std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "postgres://mmmpm:mmmpm_dev_password@localhost:5432/mmmpm_registry".to_string());
    
    println!("Connecting to database: {}", database_url);
    let db = Database::connect(&database_url).await?;
    println!("Database connected successfully");
    
    Ok(db)
}

#[actix_web::main]
async fn main() -> std::io::Result<()> {
    println!("Starting mmmpm server on http://127.0.0.1:8080");

    // Initialize database connection
    let db = init_db().await
        .expect("Failed to connect to database");
    
    let state = Arc::new(AppState { db });

    HttpServer::new(move || {
        App::new()
            .app_data(web::Data::new(state.clone()))
            .service(health)
    })
    .bind(("127.0.0.1", 8080))?
    .run()
    .await
}
