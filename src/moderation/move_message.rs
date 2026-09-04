//! Context menu commands and interaction handlers for moving messages and managing moved messages.

use dashmap::DashMap;
use std::sync::Arc;
use twilight_http::Client;
use twilight_model::{
    application::{
        command::{Command, CommandType},
        interaction::modal::{ModalInteractionComponent, ModalInteractionData},
    },
    channel::{
        Webhook,
        message::{
            MessageFlags, MessageType,
            component::{
                ActionRow, Button, ButtonStyle, Component, Label, SelectMenu, SelectMenuType,
                TextInput, TextInputStyle,
            },
        },
    },
    guild::Permissions,
    http::interaction::{InteractionResponse, InteractionResponseType},
    id::{
        Id,
        marker::{ChannelMarker, GuildMarker, MessageMarker, UserMarker, WebhookMarker},
    },
};
use twilight_util::builder::{InteractionResponseDataBuilder, command::CommandBuilder};

use crate::components::ephemeral_response;

pub const WEBHOOK_NAME: &str = "Loftie Moderator";

#[derive(Debug, Clone)]
pub struct PendingMove {
    pub source_channel_id: Id<ChannelMarker>,
    pub source_message_id: Id<MessageMarker>,
    pub guild_id: Id<GuildMarker>,
}

#[derive(Debug, Clone)]
pub struct MovedMessageInfo {
    pub webhook_id: Id<WebhookMarker>,
    pub webhook_token: String,
    pub original_author_id: Id<UserMarker>,
    pub target_channel_id: Id<ChannelMarker>,
}

#[derive(Debug, Default)]
pub struct MoveMessageState {
    pub pending_moves: DashMap<String, PendingMove>,
    pub moved_messages: DashMap<Id<MessageMarker>, MovedMessageInfo>,
}

impl MoveMessageState {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

#[must_use]
pub fn create_move_commands() -> Vec<Command> {
    vec![
        CommandBuilder::new("move message", "", CommandType::Message)
            .default_member_permissions(Permissions::MANAGE_MESSAGES)
            .build(),
        CommandBuilder::new("moved message actions", "", CommandType::Message).build(),
    ]
}

#[must_use]
pub fn message_can_be_moved(msg_type: MessageType) -> bool {
    matches!(
        msg_type,
        MessageType::Regular
            | MessageType::Reply
            | MessageType::ChatInputCommand
            | MessageType::ContextMenuCommand
    )
}

#[must_use]
pub fn format_subtext(
    author_id: Id<UserMarker>,
    source_channel_id: Id<ChannelMarker>,
    mover_id: Option<Id<UserMarker>>,
) -> String {
    let mut text = format!("-# Authored by <@{author_id}> • Moved from <#{source_channel_id}>");
    if let Some(mover) = mover_id {
        text.push_str(&format!(" by <@{mover}>"));
    }
    text
}

/// Extract original author ID from a moved message's subtext footer.
#[must_use]
pub fn extract_author_from_subtext(content: &str) -> Option<Id<UserMarker>> {
    let prefix = "-# Authored by <@";
    let start = content.find(prefix)?;
    let rest = &content[start + prefix.len()..];
    let end = rest.find('>')?;
    let id_str = &rest[..end];
    id_str.parse::<u64>().ok().map(Id::new)
}

/// Handle the `move message` context menu command.
pub fn handle_move_command(
    state: &MoveMessageState,
    guild_id: Option<Id<GuildMarker>>,
    message_id: Option<Id<MessageMarker>>,
    channel_id: Option<Id<ChannelMarker>>,
    resolved_message: Option<&twilight_model::channel::Message>,
) -> InteractionResponse {
    let (Some(guild_id), Some(msg_id), Some(ch_id)) = (guild_id, message_id, channel_id) else {
        return ephemeral_response("Could not resolve context menu parameters.");
    };

    if let Some(msg) = resolved_message {
        if !message_can_be_moved(msg.kind) {
            return ephemeral_response("This message type cannot be moved.");
        }
    }

    // Save pending move state
    state.pending_moves.insert(
        msg_id.get().to_string(),
        PendingMove {
            source_channel_id: ch_id,
            source_message_id: msg_id,
            guild_id,
        },
    );

    // Build Channel Select menu
    let select = SelectMenu {
        custom_id: format!("move:{}", msg_id.get()),
        disabled: false,
        kind: SelectMenuType::Channel,
        options: None,
        placeholder: Some("Select target channel...".into()),
        min_values: Some(1),
        max_values: Some(1),
        channel_types: None,
        default_values: None,
        id: None,
        required: None,
    };

    let action_row = ActionRow {
        id: None,
        components: vec![Component::SelectMenu(select)],
    };

    InteractionResponse {
        kind: InteractionResponseType::ChannelMessageWithSource,
        data: Some(
            InteractionResponseDataBuilder::new()
                .content("Select the channel to move this message to:")
                .components(vec![Component::ActionRow(action_row)])
                .flags(MessageFlags::EPHEMERAL)
                .build(),
        ),
    }
}

/// Handle the `moved message actions` context menu command.
pub fn handle_actions_command(
    state: &MoveMessageState,
    channel_id: Option<Id<ChannelMarker>>,
    message_id: Option<Id<MessageMarker>>,
    user_id: Option<Id<UserMarker>>,
    resolved_message: Option<&twilight_model::channel::Message>,
) -> InteractionResponse {
    let (Some(msg_id), Some(requester_id)) = (message_id, user_id) else {
        return ephemeral_response("Could not resolve message or user.");
    };

    let tracked = state.moved_messages.get(&msg_id).map(|r| r.value().clone());
    let author_from_subtext =
        resolved_message.and_then(|m| extract_author_from_subtext(&m.content));

    if tracked.is_none() && author_from_subtext.is_none() {
        return ephemeral_response("This message does not appear to have been moved.");
    }

    // Verify ownership: only original author is allowed
    let is_authorized = match (&tracked, author_from_subtext) {
        (Some(info), _) => info.original_author_id == requester_id,
        (None, Some(author_id)) => author_id == requester_id,
        (None, None) => false,
    };

    if !is_authorized {
        return ephemeral_response(
            "Only the original author of this message can use these actions.",
        );
    }

    let (edit_id, delete_id) = match channel_id {
        Some(ch) => (
            format!("moved_edit:{}:{}", ch.get(), msg_id.get()),
            format!("moved_delete:{}:{}", ch.get(), msg_id.get()),
        ),
        None => (
            format!("moved_edit:{}", msg_id.get()),
            format!("moved_delete:{}", msg_id.get()),
        ),
    };

    // Render Edit and Delete buttons
    let edit_btn = Button {
        custom_id: Some(edit_id),
        disabled: false,
        emoji: None,
        label: Some("Edit".into()),
        style: ButtonStyle::Primary,
        url: None,
        id: None,
        sku_id: None,
    };

    let delete_btn = Button {
        custom_id: Some(delete_id),
        disabled: false,
        emoji: None,
        label: Some("Delete".into()),
        style: ButtonStyle::Danger,
        url: None,
        id: None,
        sku_id: None,
    };

    let action_row = ActionRow {
        id: None,
        components: vec![Component::Button(edit_btn), Component::Button(delete_btn)],
    };

    InteractionResponse {
        kind: InteractionResponseType::ChannelMessageWithSource,
        data: Some(
            InteractionResponseDataBuilder::new()
                .content("What would you like to do with your moved message?")
                .components(vec![Component::ActionRow(action_row)])
                .flags(MessageFlags::EPHEMERAL)
                .build(),
        ),
    }
}

/// Helper to parse channel and message IDs from a custom_id string.
fn parse_channel_and_msg_ids(raw: &str) -> Option<(Option<Id<ChannelMarker>>, Id<MessageMarker>)> {
    if let Some((ch_str, msg_str)) = raw.split_once(':') {
        let ch_id = ch_str.parse::<u64>().ok().map(Id::new);
        let msg_id = msg_str.parse::<u64>().ok().map(Id::new)?;
        Some((ch_id, msg_id))
    } else {
        let msg_id = raw.parse::<u64>().ok().map(Id::new)?;
        Some((None, msg_id))
    }
}

/// Resolve webhook information for a moved message from memory or recover it via Discord API.
async fn resolve_moved_message_info(
    http: &Arc<Client>,
    state: &MoveMessageState,
    channel_id: Option<Id<ChannelMarker>>,
    msg_id: Id<MessageMarker>,
    user_id: Id<UserMarker>,
) -> Result<MovedMessageInfo, &'static str> {
    // 1. Fast path: check in-memory cache
    if let Some(info) = state.moved_messages.get(&msg_id) {
        if info.original_author_id != user_id {
            return Err("Only the original author can perform this action.");
        }
        return Ok(info.clone());
    }

    // 2. Recovery path (across bot restarts): query Discord
    let Some(ch_id) = channel_id else {
        return Err("Could not resolve the channel for this message.");
    };

    let msg = match http.message(ch_id, msg_id).await {
        Ok(resp) => match resp.model().await {
            Ok(m) => m,
            Err(_) => return Err("Could not parse message from Discord."),
        },
        Err(_) => return Err("Could not fetch message from Discord."),
    };

    let Some(author_id) = extract_author_from_subtext(&msg.content) else {
        return Err("This message does not appear to have been moved by the bot.");
    };

    if author_id != user_id {
        return Err("Only the original author can perform this action.");
    }

    let wh = match get_or_create_webhook(http, ch_id).await {
        Ok(w) => w,
        Err(_) => return Err("Could not resolve channel webhook."),
    };

    let Some(wh_token) = wh.token else {
        return Err("Channel webhook has no token available.");
    };

    let info = MovedMessageInfo {
        webhook_id: wh.id,
        webhook_token: wh_token,
        original_author_id: author_id,
        target_channel_id: ch_id,
    };

    state.moved_messages.insert(msg_id, info.clone());

    Ok(info)
}

/// Handle channel selection from the `move message` select menu.
pub async fn handle_channel_select(
    http: &Arc<Client>,
    state: &MoveMessageState,
    custom_id: &str,
    mover_id: Id<UserMarker>,
    selected_channels: &[Id<ChannelMarker>],
) -> InteractionResponse {
    let Some(msg_id_str) = custom_id.strip_prefix("move:") else {
        return ephemeral_response("Invalid component custom_id.");
    };

    let Some((_, pending)) = state.pending_moves.remove(msg_id_str) else {
        return ephemeral_response(
            "This move request has expired or was already processed. Please try again.",
        );
    };

    let Some(&target_channel_id) = selected_channels.first() else {
        return ephemeral_response("No channel was selected.");
    };

    if target_channel_id == pending.source_channel_id {
        return ephemeral_response("Cannot move a message to the same channel.");
    }

    // Fetch original message
    let msg = match http
        .message(pending.source_channel_id, pending.source_message_id)
        .await
    {
        Ok(resp) => match resp.model().await {
            Ok(m) => m,
            Err(e) => return ephemeral_response(format!("Failed to parse source message: {e}")),
        },
        Err(e) => return ephemeral_response(format!("Failed to fetch source message: {e}")),
    };

    if !message_can_be_moved(msg.kind) {
        return ephemeral_response("This message type cannot be moved.");
    }

    // Get or create channel webhook
    let wh = match get_or_create_webhook(http, target_channel_id).await {
        Ok(w) => w,
        Err(e) => {
            return ephemeral_response(format!(
                "Failed to resolve webhook for target channel: {e}"
            ));
        }
    };

    let Some(wh_token) = wh.token.as_deref() else {
        return ephemeral_response("Channel webhook has no token available.");
    };

    let avatar_url = msg.author.avatar.map(|hash| {
        format!(
            "https://cdn.discordapp.com/avatars/{}/{hash}.png",
            msg.author.id
        )
    });

    let display_name = msg
        .author
        .global_name
        .as_deref()
        .unwrap_or(&msg.author.name);

    let subtext = format_subtext(msg.author.id, pending.source_channel_id, Some(mover_id));
    let content = if msg.content.is_empty() {
        subtext
    } else {
        format!("{}\n{subtext}", msg.content)
    };

    let mut exec = http.execute_webhook(wh.id, wh_token).username(display_name);

    if let Some(ref url) = avatar_url {
        exec = exec.avatar_url(url);
    }

    if !content.is_empty() {
        exec = exec.content(&content);
    }

    let webhook_msg = match exec.wait().await {
        Ok(resp) => match resp.model().await {
            Ok(m) => m,
            Err(e) => return ephemeral_response(format!("Failed to parse webhook response: {e}")),
        },
        Err(e) => return ephemeral_response(format!("Failed to post webhook message: {e}")),
    };

    // Store moved message info for editing/deletion
    state.moved_messages.insert(
        webhook_msg.id,
        MovedMessageInfo {
            webhook_id: wh.id,
            webhook_token: wh_token.to_string(),
            original_author_id: msg.author.id,
            target_channel_id,
        },
    );

    // Delete original message
    let _ = http
        .delete_message(pending.source_channel_id, pending.source_message_id)
        .await;

    // Send brief redirect notice in source channel
    let notice = format!(
        "✉️ Message from <@{}> was moved to <#{}>.",
        msg.author.id, target_channel_id
    );
    let _ = http
        .create_message(pending.source_channel_id)
        .content(&notice)
        .await;

    ephemeral_response(format!("✅ Message moved to <#{target_channel_id}>."))
}

/// Handle `moved_edit:` and `moved_delete:` button interactions.
pub async fn handle_action_button(
    http: &Arc<Client>,
    state: &MoveMessageState,
    custom_id: &str,
    user_id: Id<UserMarker>,
) -> InteractionResponse {
    if let Some(raw) = custom_id.strip_prefix("moved_delete:") {
        let Some((channel_id, msg_id)) = parse_channel_and_msg_ids(raw) else {
            return ephemeral_response("Invalid message parameters.");
        };

        let info = match resolve_moved_message_info(http, state, channel_id, msg_id, user_id).await
        {
            Ok(i) => i,
            Err(e) => return ephemeral_response(e),
        };

        match http
            .delete_webhook_message(info.webhook_id, &info.webhook_token, msg_id)
            .await
        {
            Ok(_) => {
                state.moved_messages.remove(&msg_id);
                ephemeral_response("🗑️ Moved message deleted successfully.")
            }
            Err(e) => ephemeral_response(format!("Failed to delete message: {e}")),
        }
    } else if let Some(raw) = custom_id.strip_prefix("moved_edit:") {
        let Some((channel_id, msg_id)) = parse_channel_and_msg_ids(raw) else {
            return ephemeral_response("Invalid message parameters.");
        };

        let info = match resolve_moved_message_info(http, state, channel_id, msg_id, user_id).await
        {
            Ok(i) => i,
            Err(e) => return ephemeral_response(e),
        };

        let modal_custom_id = format!(
            "moved_edit_modal:{}:{}",
            info.target_channel_id.get(),
            msg_id.get()
        );

        let text_input_label = Label {
            id: None,
            label: "New content".to_string(),
            description: Some("Enter the new content for this message".to_string()),
            component: Box::new(Component::TextInput(
                #[allow(deprecated)]
                TextInput {
                    id: None,
                    custom_id: format!("moved_edit_input:{}", msg_id.get()),
                    label: None,
                    placeholder: Some("New message content...".into()),
                    value: None,
                    min_length: Some(1),
                    max_length: Some(2000),
                    required: Some(true),
                    style: TextInputStyle::Paragraph,
                },
            )),
        };

        InteractionResponse {
            kind: InteractionResponseType::Modal,
            data: Some(
                InteractionResponseDataBuilder::new()
                    .custom_id(modal_custom_id)
                    .title("Edit moved message")
                    .components(vec![Component::Label(text_input_label)])
                    .build(),
            ),
        }
    } else {
        ephemeral_response("Unknown button action.")
    }
}

/// Handle modal submission for editing a moved message.
pub async fn handle_modal_submit(
    http: &Arc<Client>,
    state: &MoveMessageState,
    custom_id: &str,
    user_id: Id<UserMarker>,
    modal_data: &ModalInteractionData,
) -> InteractionResponse {
    let Some(raw) = custom_id.strip_prefix("moved_edit_modal:") else {
        return ephemeral_response("Invalid modal custom_id.");
    };

    let Some((channel_id, msg_id)) = parse_channel_and_msg_ids(raw) else {
        return ephemeral_response("Invalid modal parameters.");
    };

    let info = match resolve_moved_message_info(http, state, channel_id, msg_id, user_id).await {
        Ok(i) => i,
        Err(e) => return ephemeral_response(e),
    };

    // Extract submitted text from modal components
    let mut new_content = None;
    for component in &modal_data.components {
        match component {
            ModalInteractionComponent::ActionRow(row) => {
                for sub in &row.components {
                    if let ModalInteractionComponent::TextInput(input) = sub {
                        new_content = Some(input.value.clone());
                        break;
                    }
                }
            }
            ModalInteractionComponent::Label(label) => {
                if let ModalInteractionComponent::TextInput(input) = label.component.as_ref() {
                    new_content = Some(input.value.clone());
                    break;
                }
            }
            ModalInteractionComponent::TextInput(input) => {
                new_content = Some(input.value.clone());
                break;
            }
            _ => {}
        }
    }

    let Some(content) = new_content.filter(|c| !c.trim().is_empty()) else {
        return ephemeral_response("Please provide valid content for the message edit.");
    };

    // Preserve the original attribution footer when editing
    let full_content = if let Ok(resp) = http.message(info.target_channel_id, msg_id).await {
        if let Ok(m) = resp.model().await {
            if let Some(idx) = m.content.find("\n-# Authored by <@") {
                format!("{}{}", content, &m.content[idx..])
            } else {
                content
            }
        } else {
            content
        }
    } else {
        content
    };

    match http
        .update_webhook_message(info.webhook_id, &info.webhook_token, msg_id)
        .content(Some(&full_content))
        .await
    {
        Ok(_) => ephemeral_response("✅ Message edited successfully."),
        Err(e) => {
            tracing::error!(error = ?e, "Failed to edit webhook message");
            ephemeral_response(format!("Failed to edit message: {e}"))
        }
    }
}

/// Retrieve an existing bot webhook in a channel or create a new one.
pub async fn get_or_create_webhook(
    http: &Arc<Client>,
    channel_id: Id<ChannelMarker>,
) -> crate::error::Result<Webhook> {
    let webhooks = http.channel_webhooks(channel_id).await?.models().await?;

    if let Some(existing) = webhooks.into_iter().find(|w| {
        w.name.as_deref() == Some(WEBHOOK_NAME) || w.name.as_deref() == Some("Evelith Moderator")
    }) {
        return Ok(existing);
    }

    let webhook = http
        .create_webhook(channel_id, WEBHOOK_NAME)
        .await?
        .model()
        .await?;

    Ok(webhook)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_format_and_extract_subtext() {
        let author_id = Id::new(123456789012345678);
        let source_channel_id = Id::new(987654321098765432);
        let mover_id = Id::new(112233445566778899);

        let subtext = format_subtext(author_id, source_channel_id, Some(mover_id));
        assert_eq!(
            subtext,
            "-# Authored by <@123456789012345678> • Moved from <#987654321098765432> by <@112233445566778899>"
        );

        let extracted = extract_author_from_subtext(&subtext);
        assert_eq!(extracted, Some(author_id));

        let with_content = format!("Here is original text\n{subtext}");
        let extracted_from_multiline = extract_author_from_subtext(&with_content);
        assert_eq!(extracted_from_multiline, Some(author_id));
    }

    #[test]
    fn test_message_can_be_moved() {
        assert!(message_can_be_moved(MessageType::Regular));
        assert!(message_can_be_moved(MessageType::Reply));
        assert!(message_can_be_moved(MessageType::ChatInputCommand));
        assert!(message_can_be_moved(MessageType::ContextMenuCommand));
        assert!(!message_can_be_moved(MessageType::RecipientAdd));
    }

    #[test]
    fn test_create_move_commands() {
        let commands = create_move_commands();
        assert_eq!(commands.len(), 2);
        assert_eq!(commands[0].name, "move message");
        assert_eq!(commands[1].name, "moved message actions");
    }
}
