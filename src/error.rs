//! Error types for the bot application.

use thiserror::Error;

/// The central error type for all bot operations.
#[derive(Debug, Error)]
pub enum BotError {
    #[error("configuration error: {0}")]
    Config(String),

    #[error("missing required environment variable: {0}")]
    MissingEnv(&'static str),

    #[error("invalid snowflake id for '{field}': '{value}'")]
    InvalidSnowflake { field: &'static str, value: String },

    #[error("environment variable error: {0}")]
    Env(#[from] std::env::VarError),

    #[error("twilight http error: {0}")]
    Http(#[from] twilight_http::Error),

    #[error("twilight http deserialize error: {0}")]
    DeserializeBody(#[from] twilight_http::response::DeserializeBodyError),

    #[error("twilight gateway receive error: {0}")]
    GatewayReceive(#[from] twilight_gateway::error::ReceiveMessageError),

    #[error("twilight gateway start error: {0}")]
    GatewayStartRecommended(#[from] twilight_gateway::error::StartRecommendedError),

    #[error("operation not authorized: {0}")]
    Unauthorized(&'static str),

    #[error("resource not found: {0}")]
    NotFound(&'static str),

    #[error("invalid interaction payload: {0}")]
    InvalidInteraction(&'static str),

    #[error("reqwest http error: {0}")]
    Reqwest(#[from] reqwest::Error),

    #[error("github api error: {0}")]
    GitHub(String),

    #[error("{0}")]
    Custom(String),
}

/// Convenience type alias for Results returning [`BotError`].
pub type Result<T, E = BotError> = std::result::Result<T, E>;
