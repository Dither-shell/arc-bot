use tokio_util::sync::CancellationToken;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    rustls::crypto::ring::default_provider()
        .install_default()
        .expect("failed to install rustls crypto provider");

    dotenvy::dotenv().ok();
    tracing_subscriber::fmt::init();

    let config = loftie::Config::from_env()?;
    let shutdown_token = CancellationToken::new();

    let shutdown_signal = shutdown_token.clone();
    tokio::spawn(async move {
        if let Ok(()) = tokio::signal::ctrl_c().await {
            tracing::info!("Received shutdown signal (Ctrl+C)");
            shutdown_signal.cancel();
        }
    });

    loftie::run(config, shutdown_token).await?;

    Ok(())
}
