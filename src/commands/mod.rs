pub mod diff;
pub mod issue;
pub mod setchannel;
pub mod settag;

use twilight_http::Client;
use twilight_model::{
    application::{
        command::Command,
        interaction::{InteractionData, InteractionType},
    },
    gateway::payload::incoming::InteractionCreate,
    id::{
        Id,
        marker::{ApplicationMarker, ChannelMarker, GuildMarker},
    },
};

use crate::{
    components,
    context::AppContext,
    error::Result,
    moderation::{close, help_post, move_message},
    voice,
};

pub fn all_commands() -> Vec<Command> {
    let mut commands = move_message::create_move_commands();
    commands.push(help_post::create_help_command());
    commands.push(setchannel::create_setchannel_command());
    commands.push(settag::create_settag_command());
    commands.push(close::create_close_command());
    commands.push(diff::create_diff_command());
    commands.push(issue::create_issues_command());
    commands
}

pub async fn register_commands(
    http: &Client,
    application_id: Id<ApplicationMarker>,
    guild_id: Option<Id<GuildMarker>>,
) -> Result<()> {
    let interaction_client = http.interaction(application_id);
    let commands = all_commands();

    if let Some(gid) = guild_id {
        interaction_client
            .set_guild_commands(gid, &commands)
            .await?;
        tracing::info!(guild_id = %gid, count = commands.len(), "Registered guild commands");
    } else {
        interaction_client.set_global_commands(&commands).await?;
        tracing::info!(count = commands.len(), "Registered global commands");
    }

    Ok(())
}

pub async fn handle_interaction(
    ctx: &AppContext,
    interaction: Box<InteractionCreate>,
) -> Result<()> {
    let interaction_client = ctx.http.interaction(ctx.application_id);

    let Some(data) = interaction.data.as_ref() else {
        return Ok(());
    };

    match (&interaction.kind, data) {
        // Application Commands (Context Menu & Slash Commands)
        (InteractionType::ApplicationCommand, InteractionData::ApplicationCommand(command)) => {
            let name = command.name.as_str();

            let response = match name {
                "move message" => {
                    let resolved_msg = command
                        .resolved
                        .as_ref()
                        .and_then(|r| r.messages.values().next());

                    let (msg_id, ch_id) = resolved_msg
                        .map(|m| (Some(m.id), Some(m.channel_id)))
                        .unwrap_or((None, None));

                    move_message::handle_move_command(
                        &ctx.move_state,
                        interaction.guild_id,
                        msg_id,
                        ch_id,
                        resolved_msg,
                    )
                }

                "moved message actions" => {
                    let resolved_msg = command
                        .resolved
                        .as_ref()
                        .and_then(|r| r.messages.values().next());

                    let (msg_id, ch_id) = resolved_msg
                        .map(|m| (Some(m.id), Some(m.channel_id)))
                        .unwrap_or((None, None));

                    move_message::handle_actions_command(
                        &ctx.move_state,
                        ch_id,
                        msg_id,
                        interaction.author_id(),
                        resolved_msg,
                    )
                }

                "turn into #help post" => {
                    let resolved_msg = command
                        .resolved
                        .as_ref()
                        .and_then(|r| r.messages.values().next());

                    let (msg_id, ch_id) = resolved_msg
                        .map(|m| (Some(m.id), Some(m.channel_id)))
                        .unwrap_or((None, None));

                    let help_channel = ctx
                        .channels
                        .read()
                        .await
                        .help_channel_id
                        .or(ctx.config.help_channel_id);

                    help_post::handle_help_post(
                        &ctx.http,
                        help_channel,
                        interaction.guild_id,
                        msg_id,
                        ch_id,
                        resolved_msg,
                    )
                    .await
                }

                "setchannel" => {
                    return setchannel::handle_setchannel_command(ctx, &interaction, command).await;
                }

                "settag" => {
                    return settag::handle_settag_command(ctx, &interaction, command).await;
                }

                "close" => {
                    return close::handle_close_command(ctx, &interaction, command).await;
                }

                "diff" => {
                    return diff::handle_diff_command(ctx, &interaction, command).await;
                }

                "issues" => {
                    return issue::handle_issue_command(ctx, &interaction, command).await;
                }

                _ => components::ephemeral_response(format!("Unknown application command: {name}")),
            };

            interaction_client
                .create_response(interaction.id, &interaction.token, &response)
                .await?;

            tracing::info!(command = name, "Handled application command");
        }

        // Application Command Autocomplete
        (
            InteractionType::ApplicationCommandAutocomplete,
            InteractionData::ApplicationCommand(command),
        ) => match command.name.as_str() {
            "settag" => {
                return settag::handle_settag_autocomplete(ctx, &interaction, command).await;
            }
            "diff" => return diff::handle_diff_autocomplete(ctx, &interaction, command).await,
            "issues" => return issue::handle_issue_autocomplete(ctx, &interaction, command).await,
            _ => {}
        },

        // Message Components (Buttons & Select Menus)
        (InteractionType::MessageComponent, InteractionData::MessageComponent(component)) => {
            let custom_id = &component.custom_id;

            if custom_id.starts_with("tempvc:") {
                if custom_id == "tempvc:kick_select" {
                    let selected_user_id = component
                        .values
                        .first()
                        .and_then(|s| s.parse::<u64>().ok())
                        .map(Id::new);

                    if let Some(user_id) = selected_user_id {
                        return voice::handle_temp_voice_select(ctx, &interaction, user_id).await;
                    }
                } else {
                    return voice::handle_temp_voice_interaction(ctx, &interaction, custom_id)
                        .await;
                }
            }

            let response = if custom_id.starts_with("move:") {
                let selected_channels: Vec<Id<ChannelMarker>> = component
                    .resolved
                    .as_ref()
                    .map(|r| r.channels.keys().copied().collect())
                    .unwrap_or_default();

                let mover_id = interaction.author_id().unwrap_or_else(|| Id::new(1));

                move_message::handle_channel_select(
                    &ctx.http,
                    &ctx.move_state,
                    custom_id,
                    mover_id,
                    &selected_channels,
                )
                .await
            } else if custom_id.starts_with("moved_edit:") || custom_id.starts_with("moved_delete:")
            {
                let user_id = interaction.author_id().unwrap_or_else(|| Id::new(1));

                move_message::handle_action_button(&ctx.http, &ctx.move_state, custom_id, user_id)
                    .await
            } else {
                components::ephemeral_response("Unhandled component interaction.")
            };

            interaction_client
                .create_response(interaction.id, &interaction.token, &response)
                .await?;

            tracing::info!(custom_id, "Handled message component interaction");
        }

        // Modal Submissions
        (InteractionType::ModalSubmit, InteractionData::ModalSubmit(modal_data)) => {
            let custom_id = &modal_data.custom_id;

            let response = if custom_id.starts_with("moved_edit_modal:") {
                let user_id = interaction.author_id().unwrap_or_else(|| Id::new(1));

                move_message::handle_modal_submit(
                    &ctx.http,
                    &ctx.move_state,
                    custom_id,
                    user_id,
                    modal_data,
                )
                .await
            } else {
                components::ephemeral_response("Unhandled modal submission.")
            };

            interaction_client
                .create_response(interaction.id, &interaction.token, &response)
                .await?;

            tracing::info!(custom_id, "Handled modal submission");
        }

        _ => {}
    }

    Ok(())
}
