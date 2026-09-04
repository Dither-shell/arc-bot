use dashmap::DashMap;
use std::time::{Duration, Instant};
use twilight_cache_inmemory::InMemoryCache;
use twilight_model::{
    channel::{
        ChannelType,
        message::{
            EmojiReactionType, MessageFlags,
            component::{ActionRow, Button, ButtonStyle, Component, SelectMenu, SelectMenuType},
        },
        permission_overwrite::{
            PermissionOverwrite as ChannelOverwrite,
            PermissionOverwriteType as ChannelOverwriteType,
        },
    },
    gateway::payload::incoming::InteractionCreate,
    guild::Permissions,
    http::{
        interaction::{InteractionResponse, InteractionResponseType},
        permission_overwrite::{
            PermissionOverwrite as HttpOverwrite, PermissionOverwriteType as HttpOverwriteType,
        },
    },
    id::{
        Id,
        marker::{ChannelMarker, GuildMarker, UserMarker},
    },
    voice::VoiceState,
};
use twilight_util::builder::InteractionResponseDataBuilder;

use crate::{
    AppContext,
    components::{ContainerBuilder, IS_COMPONENTS_V2, text_display},
    error::Result,
};

#[derive(Debug, Clone)]
pub struct TempVoiceChannel {
    pub channel_id: Id<ChannelMarker>,
    pub guild_id: Id<GuildMarker>,
    pub owner_id: Id<UserMarker>,
    pub is_locked: bool,
    pub is_ghosted: bool,
    pub user_limit: u16,
    pub created_at: Instant,
}

#[derive(Debug, Default)]
pub struct TempVoiceState {
    pub channels: DashMap<Id<ChannelMarker>, TempVoiceChannel>,
}

impl TempVoiceState {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

pub async fn handle_voice_state_update(ctx: &AppContext, voice_state: &VoiceState) -> Result<()> {
    let guild_id = match voice_state.guild_id {
        Some(gid) => gid,
        None => return Ok(()),
    };

    let user_id = voice_state.user_id;

    let target_hub_id = {
        let channels = ctx.channels.read().await;
        channels.voice_channel_id.or(ctx.config.voice_channel_id)
    };

    // Case 1: User connected to the Join to Create voice hub
    if let (Some(hub_id), Some(joined_channel_id)) = (target_hub_id, voice_state.channel_id) {
        if joined_channel_id == hub_id {
            create_temp_channel(ctx, guild_id, hub_id, user_id, voice_state).await?;
        }
    }

    // Case 2: Cleanup empty temporary voice channels
    cleanup_empty_channels(ctx, guild_id).await;

    Ok(())
}

async fn create_temp_channel(
    ctx: &AppContext,
    guild_id: Id<GuildMarker>,
    hub_id: Id<ChannelMarker>,
    user_id: Id<UserMarker>,
    voice_state: &VoiceState,
) -> Result<()> {
    // Get category parent from the hub voice channel
    let parent_category_id = if let Ok(resp) = ctx.http.channel(hub_id).await {
        resp.model().await.ok().and_then(|ch| ch.parent_id)
    } else {
        None
    };

    // Derive name from member
    let user_name = voice_state
        .member
        .as_ref()
        .map(|m| m.nick.as_deref().unwrap_or(&m.user.name))
        .unwrap_or("Member");

    let channel_name = format!("{user_name}'s room");

    // Unlocked on spawn: everyone can join; the owner can lock it from the control panel
    let overwrites = vec![
        ChannelOverwrite {
            allow: Permissions::CONNECT,
            deny: Permissions::empty(),
            id: guild_id.cast(),
            kind: ChannelOverwriteType::Role,
        },
        ChannelOverwrite {
            allow: Permissions::CONNECT
                | Permissions::VIEW_CHANNEL
                | Permissions::MANAGE_CHANNELS
                | Permissions::MOVE_MEMBERS,
            deny: Permissions::empty(),
            id: user_id.cast(),
            kind: ChannelOverwriteType::Member,
        },
    ];

    let mut builder = ctx
        .http
        .create_guild_channel(guild_id, &channel_name)
        .kind(ChannelType::GuildVoice)
        .permission_overwrites(&overwrites);

    if let Some(parent_id) = parent_category_id {
        builder = builder.parent_id(parent_id);
    }

    let created_channel = match builder.await {
        Ok(resp) => resp.model().await?,
        Err(e) => {
            tracing::error!(error = ?e, "Failed to create temporary voice channel");
            return Ok(());
        }
    };

    let new_channel_id = created_channel.id;

    // Move the user to the newly created channel
    if let Err(e) = ctx
        .http
        .update_guild_member(guild_id, user_id)
        .channel_id(Some(new_channel_id))
        .await
    {
        tracing::warn!(error = ?e, "Failed to move member to temporary voice channel");
    }

    // Save channel state
    ctx.temp_voice_state.channels.insert(
        new_channel_id,
        TempVoiceChannel {
            channel_id: new_channel_id,
            guild_id,
            owner_id: user_id,
            is_locked: false,
            is_ghosted: false,
            user_limit: 0,
            created_at: Instant::now(),
        },
    );

    // Send Components V2 control panel to the channel text chat
    let panel_components = build_control_panel(&ctx.cache, user_id);

    if let Err(e) = ctx
        .http
        .create_message(new_channel_id)
        .flags(IS_COMPONENTS_V2)
        .components(&panel_components)
        .await
    {
        tracing::warn!(error = ?e, "Failed to post control panel to temporary voice channel");
    }

    Ok(())
}

async fn cleanup_empty_channels(ctx: &AppContext, _guild_id: Id<GuildMarker>) {
    let mut to_delete = Vec::new();

    for entry in ctx.temp_voice_state.channels.iter() {
        let channel_id = *entry.key();
        let created_at = entry.value().created_at;

        // Allow 3 seconds grace period right after creation for user to move in
        if created_at.elapsed() < Duration::from_secs(3) {
            continue;
        }

        let count = ctx
            .cache
            .voice_channel_states(channel_id)
            .map(|iter| iter.count())
            .unwrap_or(0);
        if count == 0 {
            to_delete.push(channel_id);
        }
    }

    for ch_id in to_delete {
        if ctx.temp_voice_state.channels.remove(&ch_id).is_some() {
            let _ = ctx.http.delete_channel(ch_id).await;
            tracing::info!(channel_id = %ch_id, "Cleaned up empty temporary voice channel");
        }
    }
}

pub fn build_control_panel(cache: &InMemoryCache, _owner_id: Id<UserMarker>) -> Vec<Component> {
    let lock_e = resolve_emoji_mention(cache, "locked");
    let unlock_e = resolve_emoji_mention(cache, "unlocked");
    let ghost_e = resolve_emoji_mention(cache, "ghost");
    let visible_e = resolve_emoji_mention(cache, "visible");
    let claim_e = resolve_emoji_mention(cache, "person_search");
    let disconnect_e = resolve_emoji_mention(cache, "disconnect");
    let limit_inc_e = resolve_emoji_mention(cache, "add_size");
    let limit_dec_e = resolve_emoji_mention(cache, "decrease_size");

    let text = format!(
        "# Voice Control Panel\n\
        Use the buttons below to control your temporary voice channel.\n\n\
        -# {lock_e} **Lock** / {unlock_e} **Unlock** • Toggle connection permissions\n\
        -# {ghost_e} **Ghost** / {visible_e} **Reveal** • Toggle channel visibility\n\
        -# {claim_e} **Claim** • Transfer ownership if host leaves\n\
        -# {disconnect_e} **Disconnect** • Disconnect a member from the room\n\
        -# {limit_inc_e} **Limit +** / {limit_dec_e} **Limit -** • Adjust maximum member capacity"
    );

    let row1 = Component::ActionRow(ActionRow {
        id: None,
        components: vec![
            make_button("tempvc:lock", resolve_custom_emoji(cache, "locked"), "Lock"),
            make_button(
                "tempvc:unlock",
                resolve_custom_emoji(cache, "unlocked"),
                "Unlock",
            ),
            make_button(
                "tempvc:ghost",
                resolve_custom_emoji(cache, "ghost"),
                "Ghost",
            ),
            make_button(
                "tempvc:reveal",
                resolve_custom_emoji(cache, "visible"),
                "Reveal",
            ),
            make_button(
                "tempvc:claim",
                resolve_custom_emoji(cache, "person_search"),
                "Claim",
            ),
        ],
    });

    let row2 = Component::ActionRow(ActionRow {
        id: None,
        components: vec![
            make_button(
                "tempvc:disconnect",
                resolve_custom_emoji(cache, "disconnect"),
                "Disconnect",
            ),
            make_button("tempvc:info", resolve_custom_emoji(cache, "info"), "Info"),
            make_button(
                "tempvc:increase",
                resolve_custom_emoji(cache, "add_size"),
                "+1 Limit",
            ),
            make_button(
                "tempvc:decrease",
                resolve_custom_emoji(cache, "decrease_size"),
                "-1 Limit",
            ),
        ],
    });

    vec![
        ContainerBuilder::new()
            .accent_color(0x5865F2)
            .component(text_display(text))
            .component(row1)
            .component(row2)
            .build(),
    ]
}

fn make_button(custom_id: &str, emoji: Option<EmojiReactionType>, label: &str) -> Component {
    Component::Button(Button {
        custom_id: Some(custom_id.to_string()),
        disabled: false,
        emoji: emoji.clone(),
        label: if emoji.is_none() {
            Some(label.to_string())
        } else {
            None
        },
        sku_id: None,
        style: ButtonStyle::Secondary,
        url: None,
        id: None,
    })
}

fn resolve_custom_emoji(cache: &InMemoryCache, name: &str) -> Option<EmojiReactionType> {
    for guild in cache.iter().guilds() {
        if let Some(guild_emojis) = cache.guild_emojis(guild.id()) {
            for emoji_id in guild_emojis.iter() {
                if let Some(emoji) = cache.emoji(*emoji_id) {
                    if emoji.name() == name
                        || (name == "locked" && emoji.name() == "lock")
                        || (name == "unlocked" && emoji.name() == "unlock")
                    {
                        return Some(EmojiReactionType::Custom {
                            animated: emoji.animated(),
                            id: emoji.id(),
                            name: Some(emoji.name().to_string()),
                        });
                    }
                }
            }
        }
    }
    None
}

fn resolve_emoji_mention(cache: &InMemoryCache, name: &str) -> String {
    for guild in cache.iter().guilds() {
        if let Some(guild_emojis) = cache.guild_emojis(guild.id()) {
            for emoji_id in guild_emojis.iter() {
                if let Some(emoji) = cache.emoji(*emoji_id) {
                    if emoji.name() == name
                        || (name == "locked" && emoji.name() == "lock")
                        || (name == "unlocked" && emoji.name() == "unlock")
                    {
                        let prefix = if emoji.animated() { "a" } else { "" };
                        return format!("<{prefix}:{}:{}>", emoji.name(), emoji.id());
                    }
                }
            }
        }
    }
    format!(":{name}:")
}

pub async fn handle_temp_voice_interaction(
    ctx: &AppContext,
    interaction: &InteractionCreate,
    custom_id: &str,
) -> Result<()> {
    let interaction_client = ctx.http.interaction(ctx.application_id);

    let channel_id = match interaction.channel {
        Some(ref ch) => ch.id,
        None => {
            send_ephemeral(
                &interaction_client,
                interaction,
                "-# Could not resolve voice channel.",
            )
            .await?;
            return Ok(());
        }
    };

    let caller_id = match interaction.author_id() {
        Some(id) => id,
        None => return Ok(()),
    };

    let guild_id = match interaction.guild_id {
        Some(gid) => gid,
        None => return Ok(()),
    };

    // Extract channel snapshot to avoid holding DashMap lock across .await points (async-no-lock-await)
    let Some(channel_info) = ctx
        .temp_voice_state
        .channels
        .get(&channel_id)
        .map(|r| r.value().clone())
    else {
        send_ephemeral(
            &interaction_client,
            interaction,
            "-# This channel is not an active temporary voice channel.",
        )
        .await?;
        return Ok(());
    };

    let is_admin = interaction
        .member
        .as_ref()
        .and_then(|m| m.permissions)
        .map(|p| p.contains(Permissions::ADMINISTRATOR | Permissions::MANAGE_CHANNELS))
        .unwrap_or(false);

    let is_owner = channel_info.owner_id == caller_id;

    if custom_id == "tempvc:claim" {
        // Check if current owner is still in the voice channel
        let owner_still_present = ctx
            .cache
            .voice_channel_states(channel_id)
            .map(|mut iter| iter.any(|v| v.user_id() == channel_info.owner_id))
            .unwrap_or(false);

        if owner_still_present && !is_owner {
            send_ephemeral(
                &interaction_client,
                interaction,
                &format!(
                    "-# <@{}> is still inside the voice channel.",
                    channel_info.owner_id
                ),
            )
            .await?;
            return Ok(());
        }

        if let Some(mut entry) = ctx.temp_voice_state.channels.get_mut(&channel_id) {
            entry.owner_id = caller_id;
        }

        // Grant new owner permissions
        let overwrite = HttpOverwrite {
            allow: Some(
                Permissions::CONNECT
                    | Permissions::VIEW_CHANNEL
                    | Permissions::MANAGE_CHANNELS
                    | Permissions::MOVE_MEMBERS,
            ),
            deny: Some(Permissions::empty()),
            id: caller_id.cast(),
            kind: HttpOverwriteType::Member,
        };

        let _ = ctx
            .http
            .update_channel_permission(channel_id, &overwrite)
            .await;

        send_ephemeral(
            &interaction_client,
            interaction,
            "-# You are now the host of this voice channel.",
        )
        .await?;
        return Ok(());
    }

    if !is_owner && !is_admin {
        send_ephemeral(
            &interaction_client,
            interaction,
            &format!(
                "-# Only the channel host (<@{}>) can control this room.",
                channel_info.owner_id
            ),
        )
        .await?;
        return Ok(());
    }

    match custom_id {
        "tempvc:lock" => {
            let overwrite = HttpOverwrite {
                allow: Some(Permissions::empty()),
                deny: Some(Permissions::CONNECT),
                id: guild_id.cast(),
                kind: HttpOverwriteType::Role,
            };
            let _ = ctx
                .http
                .update_channel_permission(channel_id, &overwrite)
                .await;
            if let Some(mut entry) = ctx.temp_voice_state.channels.get_mut(&channel_id) {
                entry.is_locked = true;
            }
            send_ephemeral(
                &interaction_client,
                interaction,
                "-# Channel is now **Locked** (members cannot join).",
            )
            .await?;
        }

        "tempvc:unlock" => {
            let overwrite = HttpOverwrite {
                allow: Some(Permissions::CONNECT),
                deny: Some(Permissions::empty()),
                id: guild_id.cast(),
                kind: HttpOverwriteType::Role,
            };
            let _ = ctx
                .http
                .update_channel_permission(channel_id, &overwrite)
                .await;
            if let Some(mut entry) = ctx.temp_voice_state.channels.get_mut(&channel_id) {
                entry.is_locked = false;
            }
            send_ephemeral(
                &interaction_client,
                interaction,
                "-# Channel is now **Unlocked** (everyone can join).",
            )
            .await?;
        }

        "tempvc:ghost" => {
            let overwrite = HttpOverwrite {
                allow: Some(Permissions::empty()),
                deny: Some(Permissions::VIEW_CHANNEL),
                id: guild_id.cast(),
                kind: HttpOverwriteType::Role,
            };
            let _ = ctx
                .http
                .update_channel_permission(channel_id, &overwrite)
                .await;
            if let Some(mut entry) = ctx.temp_voice_state.channels.get_mut(&channel_id) {
                entry.is_ghosted = true;
            }
            send_ephemeral(
                &interaction_client,
                interaction,
                "-# Channel is now **Hidden** from the channel list.",
            )
            .await?;
        }

        "tempvc:reveal" => {
            let overwrite = HttpOverwrite {
                allow: Some(Permissions::VIEW_CHANNEL),
                deny: Some(Permissions::empty()),
                id: guild_id.cast(),
                kind: HttpOverwriteType::Role,
            };
            let _ = ctx
                .http
                .update_channel_permission(channel_id, &overwrite)
                .await;
            if let Some(mut entry) = ctx.temp_voice_state.channels.get_mut(&channel_id) {
                entry.is_ghosted = false;
            }
            send_ephemeral(
                &interaction_client,
                interaction,
                "-# Channel is now **Visible** to everyone.",
            )
            .await?;
        }

        "tempvc:increase" => {
            let new_limit = (channel_info.user_limit + 1).min(99);
            if let Some(mut entry) = ctx.temp_voice_state.channels.get_mut(&channel_id) {
                entry.user_limit = new_limit;
            }
            let _ = ctx
                .http
                .update_channel(channel_id)
                .user_limit(new_limit)
                .await;
            send_ephemeral(
                &interaction_client,
                interaction,
                &format!("-# User limit set to **{new_limit}**."),
            )
            .await?;
        }

        "tempvc:decrease" => {
            let new_limit = channel_info.user_limit.saturating_sub(1);
            if let Some(mut entry) = ctx.temp_voice_state.channels.get_mut(&channel_id) {
                entry.user_limit = new_limit;
            }
            let _ = ctx
                .http
                .update_channel(channel_id)
                .user_limit(new_limit)
                .await;
            let limit_str = if new_limit == 0 {
                "Unlimited".to_string()
            } else {
                new_limit.to_string()
            };
            send_ephemeral(
                &interaction_client,
                interaction,
                &format!("-# User limit set to **{limit_str}**."),
            )
            .await?;
        }

        "tempvc:info" => {
            let members_count = ctx
                .cache
                .voice_channel_states(channel_id)
                .map(|i| i.count())
                .unwrap_or(1);
            let limit_str = if channel_info.user_limit == 0 {
                "Unlimited".to_string()
            } else {
                channel_info.user_limit.to_string()
            };
            let locked_str = if channel_info.is_locked {
                "Locked"
            } else {
                "Unlocked"
            };
            let ghost_str = if channel_info.is_ghosted {
                "Hidden"
            } else {
                "Visible"
            };

            let content = format!(
                "**Voice Channel Information**\n\
                -# Host: <@{}>\n\
                -# Status: `{locked_str}` • `{ghost_str}`\n\
                -# Capacity: `{members_count} / {limit_str}`",
                channel_info.owner_id
            );

            send_ephemeral(&interaction_client, interaction, &content).await?;
        }

        "tempvc:disconnect" => {
            let select_row = Component::ActionRow(ActionRow {
                id: None,
                components: vec![Component::SelectMenu(SelectMenu {
                    custom_id: "tempvc:kick_select".to_string(),
                    disabled: false,
                    id: None,
                    kind: SelectMenuType::User,
                    max_values: Some(1),
                    min_values: Some(1),
                    options: None,
                    placeholder: Some("Select a member to disconnect...".to_string()),
                    default_values: None,
                    channel_types: None,
                    required: None,
                })],
            });

            let response = InteractionResponse {
                kind: InteractionResponseType::ChannelMessageWithSource,
                data: Some(
                    InteractionResponseDataBuilder::new()
                        .content("-# Select a member to disconnect from this channel:")
                        .flags(MessageFlags::EPHEMERAL)
                        .components(vec![select_row])
                        .build(),
                ),
            };

            interaction_client
                .create_response(interaction.id, &interaction.token, &response)
                .await?;
        }

        _ => {}
    }

    Ok(())
}

pub async fn handle_temp_voice_select(
    ctx: &AppContext,
    interaction: &InteractionCreate,
    selected_user_id: Id<UserMarker>,
) -> Result<()> {
    let interaction_client = ctx.http.interaction(ctx.application_id);

    let channel_id = match interaction.channel {
        Some(ref ch) => ch.id,
        None => return Ok(()),
    };

    let guild_id = match interaction.guild_id {
        Some(gid) => gid,
        None => return Ok(()),
    };

    // Disconnect the member
    let _ = ctx
        .http
        .update_guild_member(guild_id, selected_user_id)
        .channel_id(None)
        .await;

    send_ephemeral(
        &interaction_client,
        interaction,
        &format!("-# Disconnected <@{selected_user_id}> from <#{channel_id}>."),
    )
    .await?;

    Ok(())
}

async fn send_ephemeral(
    client: &twilight_http::client::InteractionClient<'_>,
    interaction: &InteractionCreate,
    message: &str,
) -> Result<()> {
    let response = InteractionResponse {
        kind: InteractionResponseType::ChannelMessageWithSource,
        data: Some(
            InteractionResponseDataBuilder::new()
                .content(message)
                .flags(MessageFlags::EPHEMERAL)
                .build(),
        ),
    };
    client
        .create_response(interaction.id, &interaction.token, &response)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_temp_voice_state_creation() {
        let state = TempVoiceState::new();
        assert!(state.channels.is_empty());
    }

    #[test]
    fn test_build_control_panel_structure() {
        let cache = InMemoryCache::new();
        let components = build_control_panel(&cache, Id::new(1));
        assert_eq!(components.len(), 1);
        if let Component::Container(container) = &components[0] {
            assert_eq!(container.accent_color, Some(Some(0x5865F2)));
            assert_eq!(container.components.len(), 3);
        } else {
            panic!("Expected Container root component");
        }
    }
}
