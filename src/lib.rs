//! # Arc
//!
//! A high-performance, idiomatic Discord bot built on the **twilight-rs** ecosystem.

pub mod commands;
pub mod components;
pub mod config;
pub mod context;
pub mod error;
pub mod gateway;
pub mod github;
pub mod moderation;
pub mod voice;

use std::sync::Arc;
use tokio::sync::RwLock;
use tokio_util::sync::CancellationToken;
use twilight_cache_inmemory::{InMemoryCache, ResourceType};
use twilight_http::Client;

pub use config::Config;
pub use context::{AppContext, DynamicChannels};
pub use error::{BotError, Result};
pub use moderation::move_message::MoveMessageState;
pub use voice::TempVoiceState;

pub async fn run(config: Config, shutdown_token: CancellationToken) -> Result<()> {
    let token = config.token.clone();
    let application_id = config.application_id;
    let guild_id = config.guild_id;

    let http = Arc::new(Client::new(token));

    // Register slash and context menu commands
    commands::register_commands(&http, application_id, guild_id).await?;

    // Load or upload the bot-owned application emojis in the background.
    // These do not use any guild's emoji slots.
    {
        let http = Arc::clone(&http);
        tokio::spawn(async move {
            github::emojis::sync(&http, application_id).await;
        });
    }

    // In-memory cache for guilds, channels, emojis, and voice states
    let cache = Arc::new(
        InMemoryCache::builder()
            .resource_types(
                ResourceType::GUILD
                    | ResourceType::CHANNEL
                    | ResourceType::USER_CURRENT
                    | ResourceType::EMOJI
                    | ResourceType::VOICE_STATE,
            )
            .build(),
    );

    let github_client = Arc::new(github::GitHubClient::new(config.github_token.clone()));
    let github_linker = Arc::new(github::MessageLinker::new());

    let channels = Arc::new(RwLock::new(DynamicChannels {
        help_channel_id: config.help_channel_id,
        help_solved_tag_id: config.help_solved_tag_id,
        voice_channel_id: config.voice_channel_id,
        logs_channel_id: config.logs_channel_id,
        ci_channel_id: config.ci_channel_id,
        commits_channel_id: config.commits_channel_id,
        prs_channel_id: config.prs_channel_id,
        issues_channel_id: config.issues_channel_id,
        github_channels: config.github_channels.clone(),
    }));

    let ctx = Arc::new(AppContext {
        http: Arc::clone(&http),
        application_id,
        config: Arc::new(config),
        channels: Arc::clone(&channels),
        move_state: Arc::new(MoveMessageState::new()),
        temp_voice_state: Arc::new(TempVoiceState::new()),
        cache: Arc::clone(&cache),
        github_client,
        github_linker,
    });

    // Start GitHub Webhook server if port is configured
    if let Some(port) = ctx.config.webhook_port {
        let http = Arc::clone(&http);
        let dynamic_channels = Arc::clone(&channels);
        let server_shutdown = shutdown_token.clone();
        let server_cache = Some(Arc::clone(&cache));
        let server_secret = ctx.config.webhook_secret.clone();

        tokio::spawn(async move {
            let get_ci = {
                let c = Arc::clone(&dynamic_channels);
                move || c.try_read().ok().and_then(|s| s.ci_channel_id)
            };
            let get_commits = {
                let c = Arc::clone(&dynamic_channels);
                move || c.try_read().ok().and_then(|s| s.commits_channel_id)
            };
            let get_prs = {
                let c = Arc::clone(&dynamic_channels);
                move || c.try_read().ok().and_then(|s| s.prs_channel_id)
            };
            let get_issues = {
                let c = Arc::clone(&dynamic_channels);
                move || c.try_read().ok().and_then(|s| s.issues_channel_id)
            };

            if let Err(e) = github::start_webhook_server(github::webhooks::WebhookServerOptions {
                port,
                http,
                cache: server_cache,
                guild_id,
                webhook_secret: server_secret,
                get_ci_channel: get_ci,
                get_commits_channel: get_commits,
                get_prs_channel: get_prs,
                get_issues_channel: get_issues,
                shutdown_token: server_shutdown,
            })
            .await
            {
                tracing::warn!(error = ?e, "GitHub Webhook server failed to start");
            }
        });
    }

    // Run gateway shards and event loops
    gateway::run_gateway(ctx, shutdown_token).await
}
