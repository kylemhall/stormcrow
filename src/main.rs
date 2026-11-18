use std::net::SocketAddr;
use std::process::ExitCode;
use std::time::Duration;

use stormcrow::{app, config, telemetry, web};
use tokio::net::TcpListener;

const USAGE: &str = "usage: stormcrow [serve | migrate | openapi | healthcheck]

  serve        run the web server (the default)
  migrate      apply database migrations, then exit
  openapi      print the OpenAPI document
  healthcheck  exit 0 if the server on PORT is live, for container health checks";

#[tokio::main]
async fn main() -> ExitCode {
    let command = std::env::args().nth(1).unwrap_or_else(|| "serve".into());
    match command.as_str() {
        "openapi" => {
            print!("{}", app::openapi_json());
            ExitCode::SUCCESS
        }
        "healthcheck" => healthcheck().await,
        "migrate" | "serve" => {
            telemetry::init_logging();
            let config = match config::from_env() {
                Ok(config) => config,
                Err(errors) => {
                    for error in errors {
                        tracing::error!("{error}");
                    }
                    return ExitCode::FAILURE;
                }
            };
            let result = if command == "migrate" { migrate(config).await } else { serve(config).await };
            match result {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    tracing::error!(error = format!("{e:#}"), "{command} failed");
                    ExitCode::FAILURE
                }
            }
        }
        _ => {
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
    }
}

async fn migrate(config: config::Config) -> anyhow::Result<()> {
    let pool = app::connect(&config).await?;
    web::MIGRATOR.run(&pool).await?;
    let version = web::MIGRATOR.iter().map(|m| m.version).max().unwrap_or(0);
    tracing::info!(version, "database schema is current");
    Ok(())
}

async fn serve(config: config::Config) -> anyhow::Result<()> {
    let metrics = telemetry::init_metrics();
    let pool = app::connect(&config).await?;
    let state = app::AppState::new(pool.clone(), config.clone())?;

    let listener = TcpListener::bind(("0.0.0.0", config.port)).await?;
    let metrics_listener = TcpListener::bind(("0.0.0.0", config.metrics_port)).await?;
    tracing::info!(port = config.port, metrics_port = config.metrics_port, "listening");

    let metrics_server =
        tokio::spawn(async move { axum::serve(metrics_listener, telemetry::metrics_router(metrics)).await });
    axum::serve(listener, app::router(state).into_make_service_with_connect_info::<SocketAddr>())
        .with_graceful_shutdown(shutdown_signal())
        .await?;
    metrics_server.abort();
    pool.close().await;
    tracing::info!("stopped");
    Ok(())
}

/// Waits for SIGTERM (what container runtimes send) or Ctrl-C. In-flight
/// requests then finish before the process exits.
async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    tokio::select! {
        () = ctrl_c => {},
        () = terminate => {},
    }
    tracing::info!("shutting down, finishing in-flight requests");
}

async fn healthcheck() -> ExitCode {
    let port = std::env::var("PORT").ok().and_then(|p| p.parse::<u16>().ok()).unwrap_or(8080);
    let check = async {
        let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port)).await?;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        stream.write_all(b"GET /livez HTTP/1.0\r\nHost: localhost\r\n\r\n").await?;
        let mut response = Vec::new();
        stream.read_to_end(&mut response).await?;
        Ok::<bool, std::io::Error>(response.starts_with(b"HTTP/1.0 200") || response.starts_with(b"HTTP/1.1 200"))
    };
    match tokio::time::timeout(Duration::from_secs(3), check).await {
        Ok(Ok(true)) => ExitCode::SUCCESS,
        _ => ExitCode::FAILURE,
    }
}
