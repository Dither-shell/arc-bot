//! Context menu command and handler to convert a message into a forum help thread.

use std::sync::Arc;
use twilight_http::Client;
use twilight_model::{
    application::command::{Command, CommandType},
    channel::Message,
    guild::Permissions,
    http::interaction::InteractionResponse,
    id::{
        Id,
        marker::{ChannelMarker, GuildMarker, MessageMarker},
    },
};
use twilight_util::builder::command::CommandBuilder;

use crate::components::ephemeral_response;

/// Create the Twilight Command object for "turn into #help post".
#[must_use]
pub fn create_help_command() -> Command {
    CommandBuilder::new("turn into #help post", "", CommandType::Message)
        .default_member_permissions(Permissions::MANAGE_MESSAGES)
        .build()
}

/// Handle the `turn into #help post` context menu command.
pub async fn handle_help_post(
    http: &Arc<Client>,
    help_channel_id: Option<Id<ChannelMarker>>,
    _guild_id: Option<Id<GuildMarker>>,
    message_id: Option<Id<MessageMarker>>,
    channel_id: Option<Id<ChannelMarker>>,
    resolved_message: Option<&Message>,
) -> InteractionResponse {
    let (Some(msg_id), Some(ch_id)) = (message_id, channel_id) else {
        return ephemeral_response("-# Could not resolve source message or channel.");
    };

    let Some(help_channel_id) = help_channel_id else {
        return ephemeral_response(
            "-# No help forum channel is configured. Configure one via `/setchannel feature:help`.",
        );
    };

    let Some(msg) = resolved_message else {
        return ephemeral_response("-# Could not read source message content.");
    };

    let author_name = msg
        .author
        .global_name
        .as_deref()
        .unwrap_or(&msg.author.name);

    // Format post title (max 100 characters for Discord thread names)
    let title = if msg.content.is_empty() {
        format!("Help request from {author_name}")
    } else if msg.content.chars().count() > 95 {
        let truncated: String = msg.content.chars().take(95).collect();
        format!("{truncated}…")
    } else {
        msg.content.clone()
    };

    // Format thread opening body with origin attribution
    let body = format!(
        "**Originally posted by <@{}>** in <#{ch_id}>:\n\n{}",
        msg.author.id, msg.content
    );

    let thread_builder = http
        .create_forum_thread(help_channel_id, &title)
        .message()
        .content(&body);

    match thread_builder.await {
        Ok(resp) => match resp.model().await {
            Ok(thread) => {
                // Delete original message in source channel
                let _ = http.delete_message(ch_id, msg_id).await;

                ephemeral_response(format!("-# Created help post: <#{}>", thread.channel.id))
            }
            Err(e) => {
                tracing::error!(error = ?e, "Failed to deserialize created forum thread");
                ephemeral_response(format!("-# Failed to parse created help post: {e}"))
            }
        },
        Err(e) => {
            tracing::error!(error = ?e, "Failed to create forum thread");
            ephemeral_response(format!(
                "-# Failed to create help post in forum channel: {e}"
            ))
        }
    }
}
