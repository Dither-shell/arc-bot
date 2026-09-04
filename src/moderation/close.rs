use std::sync::Arc;
use twilight_http::Client;
use twilight_model::{
    application::{
        command::{Command, CommandType},
        interaction::application_command::{CommandData, CommandOptionValue},
    },
    channel::{ChannelType, message::MessageFlags},
    gateway::payload::incoming::InteractionCreate,
    guild::Permissions,
    http::interaction::{InteractionResponse, InteractionResponseType},
    id::{
        Id,
        marker::{ChannelMarker, TagMarker, UserMarker},
    },
};
use twilight_util::builder::{
    InteractionResponseDataBuilder,
    command::{CommandBuilder, SubCommandBuilder},
};

use crate::{context::AppContext, error::Result};

pub fn create_close_command() -> Command {
    CommandBuilder::new(
        "close",
        "Manage and resolve help forum posts",
        CommandType::ChatInput,
    )
    .option(SubCommandBuilder::new(
        "solved",
        "Mark current help post as solved",
    ))
    .option(
        SubCommandBuilder::new(
            "duplicate",
            "Mark current help post as a duplicate of an existing issue or PR",
        )
        .option(
            twilight_util::builder::command::StringBuilder::new(
                "target",
                "The issue, PR, or reference number (e.g. 123)",
            )
            .required(true),
        ),
    )
    .build()
}

pub async fn handle_close_command(
    ctx: &AppContext,
    interaction: &InteractionCreate,
    command: &CommandData,
) -> Result<()> {
    let interaction_client = ctx.http.interaction(ctx.application_id);
    let channel_id = match interaction.channel {
        Some(ref ch) => ch.id,
        None => {
            send_ephemeral(
                &interaction_client,
                interaction,
                "-# Could not determine current channel.",
            )
            .await?;
            return Ok(());
        }
    };

    let (help_channel_id, solved_tag_id) = {
        let state = ctx.channels.read().await;
        (state.help_channel_id, state.help_solved_tag_id)
    };

    let Some(help_channel_id) = help_channel_id else {
        send_ephemeral(
            &interaction_client,
            interaction,
            "-# No help forum channel is configured. Configure one via `/setchannel feature:help`.",
        )
        .await?;
        return Ok(());
    };

    // Fetch channel details to verify it is a thread under the configured help forum
    let channel = match ctx.http.channel(channel_id).await {
        Ok(resp) => resp.model().await?,
        Err(e) => {
            send_ephemeral(
                &interaction_client,
                interaction,
                &format!("-# Failed to inspect channel: {e}"),
            )
            .await?;
            return Ok(());
        }
    };

    let is_thread = matches!(
        channel.kind,
        ChannelType::PublicThread | ChannelType::PrivateThread | ChannelType::AnnouncementThread
    );

    if !is_thread || channel.parent_id != Some(help_channel_id) {
        send_ephemeral(
            &interaction_client,
            interaction,
            &format!("-# This command can only be used inside posts in the help forum (<#{help_channel_id}>)."),
        )
        .await?;
        return Ok(());
    }

    // Permission check: author or moderator (Manage Messages / Administrator)
    let caller_id = interaction.author_id().unwrap_or_else(|| Id::new(1));

    let is_owner = channel.owner_id == Some(caller_id);
    let is_mod = interaction
        .member
        .as_ref()
        .and_then(|m| m.permissions)
        .map(|p| p.contains(Permissions::MANAGE_MESSAGES | Permissions::ADMINISTRATOR))
        .unwrap_or(false);

    if !is_owner && !is_mod {
        send_ephemeral(
            &interaction_client,
            interaction,
            "-# Only the author of this post or moderators can close it.",
        )
        .await?;
        return Ok(());
    }

    let subcmd = command.options.first();
    let subcmd_name = subcmd.map(|s| s.name.as_str()).unwrap_or("solved");
    let current_tags = channel.applied_tags.as_deref().unwrap_or(&[]);

    // If already solved with the tag, return ephemeral message without repeating public post
    if subcmd_name == "solved" {
        if let Some(tag_id) = solved_tag_id {
            if current_tags.contains(&tag_id) {
                send_ephemeral(
                    &interaction_client,
                    interaction,
                    "-# This post is already marked as solved.",
                )
                .await?;
                return Ok(());
            }
        }
    }

    match subcmd_name {
        "solved" => {
            close_post(
                &ctx.http,
                &interaction_client,
                interaction,
                ClosePostOptions {
                    channel_id,
                    caller_id,
                    current_tags,
                    solved_tag_id,
                    duplicate_ref: None,
                },
            )
            .await?;
        }
        "duplicate" => {
            let target_ref = subcmd
                .and_then(|s| match &s.value {
                    CommandOptionValue::SubCommand(opts) => opts.first(),
                    _ => None,
                })
                .and_then(|opt| match &opt.value {
                    CommandOptionValue::String(val) => Some(val.as_str()),
                    _ => None,
                })
                .unwrap_or("existing issue");

            close_post(
                &ctx.http,
                &interaction_client,
                interaction,
                ClosePostOptions {
                    channel_id,
                    caller_id,
                    current_tags,
                    solved_tag_id,
                    duplicate_ref: Some(target_ref),
                },
            )
            .await?;
        }
        _ => {
            send_ephemeral(&interaction_client, interaction, "-# Unknown subcommand.").await?;
        }
    }

    Ok(())
}

struct ClosePostOptions<'a> {
    channel_id: Id<ChannelMarker>,
    caller_id: Id<UserMarker>,
    current_tags: &'a [Id<TagMarker>],
    solved_tag_id: Option<Id<TagMarker>>,
    duplicate_ref: Option<&'a str>,
}

async fn close_post(
    http: &Arc<Client>,
    interaction_client: &twilight_http::client::InteractionClient<'_>,
    interaction: &InteractionCreate,
    opts: ClosePostOptions<'_>,
) -> Result<()> {
    let mut updated_tags: Vec<Id<TagMarker>> = opts.current_tags.to_vec();
    if let Some(tag_id) = opts.solved_tag_id {
        if !updated_tags.contains(&tag_id) {
            updated_tags.push(tag_id);
        }
    }

    let caller_id = opts.caller_id;
    let message_content = match opts.duplicate_ref {
        Some(target) => {
            format!("Duplicate of: #{target}\n-# Marked as duplicate by <@{caller_id}>")
        }
        None => format!("-# Marked as solved by <@{caller_id}>"),
    };

    let response = InteractionResponse {
        kind: InteractionResponseType::ChannelMessageWithSource,
        data: Some(
            InteractionResponseDataBuilder::new()
                .content(message_content)
                .build(),
        ),
    };

    interaction_client
        .create_response(interaction.id, &interaction.token, &response)
        .await?;

    let channel_id = opts.channel_id;

    // Update thread: apply solved tag and archive (DO NOT modify the title)
    let mut update = http.update_thread(channel_id);
    if !updated_tags.is_empty() {
        update = update.applied_tags(Some(&updated_tags));
    }
    update = update.archived(true);

    if let Err(e) = update.await {
        tracing::warn!(error = ?e, %channel_id, "Failed to update thread tags / archive status");
    }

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
    fn test_create_close_command() {
        let cmd = create_close_command();
        assert_eq!(cmd.name, "close");
        assert_eq!(cmd.options.len(), 2);
    }
}
