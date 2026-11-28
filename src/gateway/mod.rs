use futures_util::StreamExt;
use std::{sync::Arc, time::Duration};
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;
use twilight_gateway::{CloseFrame, ConfigBuilder, Intents, Message};
use twilight_model::gateway::{
    event::DispatchEvent,
    payload::outgoing::{identify::IdentifyProperties, update_presence::UpdatePresencePayload},
};

use crate::{commands::handle_interaction, context::AppContext, error::Result, github, voice};

pub async fn run_gateway(ctx: Arc<AppContext>, shutdown_token: CancellationToken) -> Result<()> {
    let token = ctx.config.token.clone();
    let intents = Intents::GUILDS
        | Intents::GUILD_MESSAGES
        | Intents::MESSAGE_CONTENT
        | Intents::GUILD_VOICE_STATES;

    let mut gateway_config = ConfigBuilder::new(token, intents);

    // Mobile device presence (iOS indicator)
    if ctx.config.presence.mobile {
        gateway_config = gateway_config.identify_properties(IdentifyProperties::new(
            "Discord iOS",
            "Discord iOS",
            "iOS",
        ));
        tracing::info!("Mobile presence enabled (Discord iOS)");
    }

    // Bot presence and activity
    if let Some(ref activity_name) = ctx.config.presence.activity_name {
        use twilight_model::gateway::presence::Activity;

        let activity = if ctx.config.presence.activity_type
            == twilight_model::gateway::presence::ActivityType::Custom
        {
            Activity {
                application_id: None,
                assets: None,
                buttons: Vec::new(),
                created_at: None,
                details: None,
                emoji: None,
                flags: None,
                id: None,
                instance: None,
                kind: twilight_model::gateway::presence::ActivityType::Custom,
                name: "Custom Status".to_string(),
                party: None,
                secrets: None,
                state: Some(activity_name.clone()),
                timestamps: None,
                url: None,
            }
        } else {
            Activity {
                application_id: None,
                assets: None,
                buttons: Vec::new(),
                created_at: None,
                details: None,
                emoji: None,
                flags: None,
                id: None,
                instance: None,
                kind: ctx.config.presence.activity_type,
                name: activity_name.clone(),
                party: None,
                secrets: None,
                state: None,
                timestamps: None,
                url: None,
            }
        };

        if let Ok(presence) =
            UpdatePresencePayload::new(vec![activity], false, None, ctx.config.presence.status)
        {
            gateway_config = gateway_config.presence(presence);
        }
    }

    // Create recommended shards
    let shards: Vec<twilight_gateway::Shard> =
        twilight_gateway::create_recommended(&ctx.http, gateway_config.build(), |_, builder| {
            builder.build()
        })
        .await?
        .collect();

    let shard_count = shards.len();
    tracing::info!(shard_count, "Starting gateway shards");

    let mut shard_handles = Vec::with_capacity(shard_count);

    for (shard_index, mut shard) in shards.into_iter().enumerate() {
        let ctx = Arc::clone(&ctx);
        let shard_cancel_token = shutdown_token.clone();

        let handle = tokio::spawn(async move {
            tracing::info!(shard_index, "Shard started");

            loop {
                tokio::select! {
                    _ = shard_cancel_token.cancelled() => {
                        tracing::info!(shard_index, "Shard shutting down gracefully");
                        shard.close(CloseFrame::NORMAL);
                        let _ = timeout(Duration::from_secs(3), async {
                            while let Some(item) = shard.next().await {
                                if matches!(item, Ok(Message::Close(_))) {
                                    break;
                                }
                            }
                        }).await;
                        break;
                    }

                    event_result = shard.next() => {
                        let msg = match event_result {
                            Some(Ok(msg)) => msg,
                            Some(Err(e)) => {
                                tracing::warn!(shard_index, error = ?e, "Shard receive error");
                                continue;
                            }
                            None => break,
                        };

                        match msg {
                            Message::Close(_) => {
                                tracing::info!(shard_index, "Received gateway close frame");
                                break;
                            }
                            Message::Text(text) => {
                                let event = twilight_gateway::parse(
                                    text,
                                    twilight_gateway::EventTypeFlags::INTERACTION_CREATE
                                        | twilight_gateway::EventTypeFlags::MESSAGE_CREATE
                                        | twilight_gateway::EventTypeFlags::MESSAGE_UPDATE
                                        | twilight_gateway::EventTypeFlags::MESSAGE_DELETE
                                        | twilight_gateway::EventTypeFlags::GUILD_CREATE
                                        | twilight_gateway::EventTypeFlags::GUILD_EMOJIS_UPDATE
                                        | twilight_gateway::EventTypeFlags::CHANNEL_CREATE
                                        | twilight_gateway::EventTypeFlags::CHANNEL_UPDATE
                                        | twilight_gateway::EventTypeFlags::CHANNEL_DELETE
                                        | twilight_gateway::EventTypeFlags::VOICE_STATE_UPDATE,
                                );

                                let Some(event) = event.ok().flatten() else {
                                    continue;
                                };

                                if let twilight_model::gateway::event::GatewayEvent::Dispatch(_, dispatch) = event {
                                    match &dispatch {
                                        DispatchEvent::GuildCreate(e) => { ctx.cache.update(e.as_ref()); }
                                        DispatchEvent::GuildEmojisUpdate(e) => { ctx.cache.update(e); }
                                        DispatchEvent::ChannelCreate(e) => { ctx.cache.update(e.as_ref()); }
                                        DispatchEvent::ChannelUpdate(e) => { ctx.cache.update(e.as_ref()); }
                                        DispatchEvent::ChannelDelete(e) => { ctx.cache.update(e.as_ref()); }
                                        DispatchEvent::VoiceStateUpdate(e) => { ctx.cache.update(e.as_ref()); }
                                        _ => {}
                                    }

                                    match dispatch {
                                        DispatchEvent::InteractionCreate(interaction) => {
                                            let ctx = Arc::clone(&ctx);
                                            tokio::spawn(async move {
                                                if let Err(e) = handle_interaction(&ctx, interaction).await {
                                                    tracing::error!(error = ?e, "Interaction handler error");
                                                }
                                            });
                                        }
                                        DispatchEvent::VoiceStateUpdate(vs) => {
                                            let ctx = Arc::clone(&ctx);
                                            tokio::spawn(async move {
                                                if let Err(e) = voice::handle_voice_state_update(&ctx, &vs).await {
                                                    tracing::error!(error = ?e, "Temp voice state update error");
                                                }
                                            });
                                        }
                                        DispatchEvent::MessageCreate(msg) => {
                                            let ctx = Arc::clone(&ctx);
                                            tokio::spawn(async move {
                                                // Ignore messages from bots to prevent feedback loops
                                                if msg.author.bot {
                                                    return;
                                                }

                                                let active_channels = {
                                                    let ch = ctx.channels.read().await;
                                                    ch.github_channels.clone()
                                                };
                                                github::handle_message_create(
                                                    &ctx.http,
                                                    &ctx.github_client,
                                                    &ctx.github_linker,
                                                    &ctx.config,
                                                    &active_channels,
                                                    &Some(Arc::clone(&ctx.cache)),
                                                    &msg,
                                                )
                                                .await;
                                            });
                                        }
                                        DispatchEvent::MessageUpdate(update) => {
                                            let ctx = Arc::clone(&ctx);
                                            tokio::spawn(async move {
                                                github::handle_message_update(
                                                    &ctx.http,
                                                    &ctx.github_client,
                                                    &ctx.github_linker,
                                                    &ctx.config,
                                                    &Some(Arc::clone(&ctx.cache)),
                                                    &update,
                                                )
                                                .await;
                                            });
                                        }
                                        DispatchEvent::MessageDelete(delete) => {
                                            let ctx = Arc::clone(&ctx);
                                            tokio::spawn(async move {
                                                github::handle_message_delete(
                                                    &ctx.http,
                                                    &ctx.github_linker,
                                                    &delete,
                                                )
                                                .await;
                                            });
                                        }
                                        _ => {}
                                    }
                                }
                            }
                        }
                    }
                }
            }

            tracing::info!(shard_index, "Shard stopped");
        });

        shard_handles.push(handle);
    }

    tracing::info!("Bot is online and listening for interactions");

    // Wait for shutdown signal
    shutdown_token.cancelled().await;
    tracing::info!("Shutdown initiated, awaiting shard tasks...");

    // Wait up to 5 seconds for all shards to complete shutdown
    let shutdown_timeout = timeout(Duration::from_secs(5), async {
        for handle in shard_handles {
            let _ = handle.await;
        }
    });

    if shutdown_timeout.await.is_err() {
        tracing::warn!("Shutdown timed out waiting for shards");
    } else {
        tracing::info!("All shards shut down successfully");
    }

    Ok(())
}
