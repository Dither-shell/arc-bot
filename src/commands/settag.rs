use twilight_model::{
    application::{
        command::{Command, CommandOptionChoice, CommandOptionChoiceValue, CommandType},
        interaction::application_command::{CommandData, CommandOptionValue},
    },
    channel::message::MessageFlags,
    gateway::payload::incoming::InteractionCreate,
    guild::Permissions,
    http::interaction::{InteractionResponse, InteractionResponseType},
    id::Id,
};
use twilight_util::builder::{
    InteractionResponseDataBuilder,
    command::{CommandBuilder, StringBuilder},
};

use crate::{config::Config, context::AppContext, error::Result};

pub fn create_settag_command() -> Command {
    CommandBuilder::new(
        "settag",
        "Configure designated tag IDs for forum features (Admin only).",
        CommandType::ChatInput,
    )
    .default_member_permissions(Permissions::MANAGE_GUILD | Permissions::ADMINISTRATOR)
    .option(
        StringBuilder::new("feature", "The tag feature to configure")
            .required(true)
            .choices([("Solved Help Forum Tag", "solved_tag")]),
    )
    .option(
        StringBuilder::new(
            "tag",
            "Select or search for the forum tag from the help forum",
        )
        .required(true)
        .autocomplete(true),
    )
    .build()
}

pub async fn handle_settag_autocomplete(
    ctx: &AppContext,
    interaction: &InteractionCreate,
    command: &CommandData,
) -> Result<()> {
    let interaction_client = ctx.http.interaction(ctx.application_id);

    let current_input = command
        .options
        .iter()
        .find(|opt| opt.name == "tag" || opt.name == "id")
        .and_then(|opt| match &opt.value {
            CommandOptionValue::String(val) => Some(val.as_str()),
            _ => None,
        })
        .unwrap_or("");

    let help_channel_id = {
        let state = ctx.channels.read().await;
        state.help_channel_id.or(ctx.config.help_channel_id)
    };

    let mut choices = Vec::new();

    if let Some(help_channel_id) = help_channel_id {
        if let Ok(resp) = ctx.http.channel(help_channel_id).await {
            if let Ok(channel) = resp.model().await {
                if let Some(available_tags) = channel.available_tags {
                    for tag in available_tags {
                        if current_input.is_empty()
                            || tag
                                .name
                                .to_lowercase()
                                .contains(&current_input.to_lowercase())
                        {
                            let display_name = if let Some(emoji_name) = &tag.emoji_name {
                                format!("{emoji_name} {}", tag.name)
                            } else {
                                tag.name.clone()
                            };

                            choices.push(CommandOptionChoice {
                                name: display_name,
                                name_localizations: None,
                                value: CommandOptionChoiceValue::String(tag.id.to_string()),
                            });
                        }
                    }
                }
            }
        }
    }

    let response = InteractionResponse {
        kind: InteractionResponseType::ApplicationCommandAutocompleteResult,
        data: Some(
            InteractionResponseDataBuilder::new()
                .choices(choices)
                .build(),
        ),
    };

    interaction_client
        .create_response(interaction.id, &interaction.token, &response)
        .await?;

    Ok(())
}

pub async fn handle_settag_command(
    ctx: &AppContext,
    interaction: &InteractionCreate,
    command: &CommandData,
) -> Result<()> {
    let interaction_client = ctx.http.interaction(ctx.application_id);

    let mut selected_feature: Option<&str> = None;
    let mut selected_id: Option<&str> = None;

    for opt in &command.options {
        match (&opt.name[..], &opt.value) {
            ("feature", CommandOptionValue::String(val)) => selected_feature = Some(val.as_str()),
            ("tag" | "id", CommandOptionValue::String(val)) => selected_id = Some(val.as_str()),
            _ => {}
        }
    }

    let (Some(feature), Some(tag_id_str)) = (selected_feature, selected_id) else {
        let response = InteractionResponse {
            kind: InteractionResponseType::ChannelMessageWithSource,
            data: Some(
                InteractionResponseDataBuilder::new()
                    .content("-# Provide both the feature and tag ID.")
                    .flags(MessageFlags::EPHEMERAL)
                    .build(),
            ),
        };
        interaction_client
            .create_response(interaction.id, &interaction.token, &response)
            .await?;
        return Ok(());
    };

    let Ok(raw_id) = tag_id_str.trim().parse::<u64>() else {
        let response = InteractionResponse {
            kind: InteractionResponseType::ChannelMessageWithSource,
            data: Some(
                InteractionResponseDataBuilder::new()
                    .content(format!("-# Invalid snowflake ID: `{tag_id_str}`."))
                    .flags(MessageFlags::EPHEMERAL)
                    .build(),
            ),
        };
        interaction_client
            .create_response(interaction.id, &interaction.token, &response)
            .await?;
        return Ok(());
    };

    let tag_id = Id::new(raw_id);

    if feature == "solved_tag" {
        ctx.update_tag("help_solved", tag_id);
        let _ = Config::update_env_file("HELP_SOLVED_TAG_ID", tag_id_str);

        let response = InteractionResponse {
            kind: InteractionResponseType::ChannelMessageWithSource,
            data: Some(
                InteractionResponseDataBuilder::new()
                    .content(format!(
                        "Configured **Solved Help Forum Tag** to `{tag_id_str}`.\n-# Saved permanently to `.env`."
                    ))
                    .flags(MessageFlags::EPHEMERAL)
                    .build(),
            ),
        };
        interaction_client
            .create_response(interaction.id, &interaction.token, &response)
            .await?;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_create_settag_command() {
        let cmd = create_settag_command();
        assert_eq!(cmd.name, "settag");
        assert_eq!(cmd.options.len(), 2);
    }
}
