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

impl BotError {
    /// User- and log-safe message: never contains internal URLs, hosts, or ports.
    ///
    /// Full inner errors stay in this type for local debugging, but anything
    /// shown in Discord or shipped in logs must go through here so internal
    /// addresses can never leak.
    #[must_use]
    pub fn user_message(&self) -> String {
        match self {
            Self::Reqwest(e) if e.is_timeout() => {
                "The request took too long (timed out). Please try again.".to_string()
            }
            Self::Reqwest(_) => {
                "Could not reach the GitHub API. Please try again in a bit.".to_string()
            }
            other => redact_urls(&other.to_string()),
        }
    }
}

/// Replace `http://...` / `https://...` runs with `[url]`, keeping
/// trailing prose punctuation like `)`, `.`, or `,` outside the redaction.
fn redact_urls(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let rest = &raw[i..];
        if rest.starts_with("http://") || rest.starts_with("https://") {
            let mut j = i;
            while j < bytes.len() && !bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            let mut end = j;
            while end > i
                && matches!(
                    bytes[end - 1],
                    b')' | b']' | b'"' | b'\'' | b'.' | b',' | b';' | b':' | b'!' | b'?'
                )
            {
                end -= 1;
            }
            out.push_str("[url]");
            out.push_str(&raw[end..j]);
            i = j;
        } else {
            // Push one full char to stay on UTF-8 boundaries.
            let ch = rest.chars().next().unwrap_or_default();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

/// Convenience type alias for Results returning [`BotError`].
pub type Result<T, E = BotError> = std::result::Result<T, E>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_redact_urls() {
        let raw = "error sending request for url (https://api.github.com/repos/a/b)";
        assert_eq!(redact_urls(raw), "error sending request for url ([url])");
        assert_eq!(redact_urls("no urls here"), "no urls here");
        assert_eq!(
            redact_urls("see https://github.com/a/b and http://x/y done"),
            "see [url] and [url] done"
        );
    }
}
