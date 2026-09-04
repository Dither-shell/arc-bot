use twilight_model::{
    application::{
        command::{Command, CommandOptionChoice, CommandOptionChoiceValue, CommandType},
        interaction::application_command::{CommandData, CommandOptionValue},
    },
    channel::message::MessageFlags,
    gateway::payload::incoming::InteractionCreate,
    guild::Permissions,
    http::interaction::{InteractionResponse, InteractionResponseType},
    id::{Id, marker::ChannelMarker},
};
use twilight_util::builder::{
    InteractionResponseDataBuilder,
    command::{ChannelBuilder, CommandBuilder, StringBuilder},
};

use crate::{
    config::Config,
    context::AppContext,
    error::{BotError, Result},
};

pub fn create_setchannel_command() -> Command {
    CommandBuilder::new(
        "setchannel",
        "Configure designated channels for bot features (Admin only).",
        CommandType::ChatInput,
    )
    .default_member_permissions(Permissions::MANAGE_GUILD | Permissions::ADMINISTRATOR)
    .option(
        StringBuilder::new("feature", "The feature to configure")
            .required(true)
            .choices([
                ("GitHub Mentions & Links (#123, @sha)", "mentions"),
                ("Help Forum (turn into #help post)", "help"),
                ("Join to Create Voice Channel", "voice"),
                ("CI Workflow Runs (GitHub Actions)", "ci"),
                ("Commit Push Feed", "commits"),
                ("Pull Requests Feed", "prs"),
                ("Issues Feed", "issues"),
                ("Audit & Bot Logs", "logs"),
                ("Show All Configured Channels", "show"),
            ]),
    )
    .option(
        ChannelBuilder::new(
            "channel",
            "The target channel (required unless feature is 'show')",
        )
        .required(false),
    )
    .build()
}

pub async fn handle_setchannel_command(
    ctx: &AppContext,
    interaction: &InteractionCreate,
    command: &CommandData,
) -> Result<()> {
    let interaction_client = ctx.http.interaction(ctx.application_id);

    let mut selected_feature: Option<&str> = None;
    let mut selected_channel: Option<Id<ChannelMarker>> = None;

    for opt in &command.options {
        match (&opt.name[..], &opt.value) {
            ("feature", CommandOptionValue::String(val)) => selected_feature = Some(val.as_str()),
            ("channel", CommandOptionValue::Channel(id)) => selected_channel = Some(*id),
            _ => {}
        }
    }

    let Some(feature) = selected_feature else {
        return Err(BotError::InvalidInteraction("Missing feature option"));
    };

    if feature == "show" {
        return handle_show_channels(ctx, interaction).await;
    }

    let Some(channel_id) = selected_channel else {
        let response = InteractionResponse {
            kind: InteractionResponseType::ChannelMessageWithSource,
            data: Some(
                InteractionResponseDataBuilder::new()
                    .content("❌ Please specify a channel option when setting a feature channel.")
                    .flags(MessageFlags::EPHEMERAL)
                    .build(),
            ),
        };
        interaction_client
            .create_response(interaction.id, &interaction.token, &response)
            .await?;
        return Ok(());
    };

    let (env_key, display_name) = match feature {
        "mentions" => ("GITHUB_CHANNELS", "GitHub Mentions & Links"),
        "help" => ("HELP_CHANNEL_ID", "Help Forum"),
        "voice" => ("VOICE_CHANNEL_ID", "Join to Create Voice Channel"),
        "ci" => ("CI_CHANNEL_ID", "CI Workflow Runs"),
        "commits" => ("COMMITS_CHANNEL_ID", "Commit Push Feed"),
        "prs" => ("PRS_CHANNEL_ID", "Pull Requests Feed"),
        "issues" => ("ISSUES_CHANNEL_ID", "Issues Feed"),
        "logs" => ("LOGS_CHANNEL_ID", "Audit & Bot Logs"),
        _ => return Err(BotError::InvalidInteraction("Unknown feature option")),
    };

    if let Err(e) = Config::update_env_file(env_key, &channel_id.to_string()) {
        tracing::error!(error = ?e, env_key, "Failed to persist channel setting to .env");
    }

    ctx.update_channel(feature, channel_id);

    let content = format!(
        "✅ Successfully updated **{display_name}** to <#{channel_id}>.\n-# Saved permanently to `.env`."
    );

    let response = InteractionResponse {
        kind: InteractionResponseType::ChannelMessageWithSource,
        data: Some(
            InteractionResponseDataBuilder::new()
                .content(content)
                .flags(MessageFlags::EPHEMERAL)
                .build(),
        ),
    };

    interaction_client
        .create_response(interaction.id, &interaction.token, &response)
        .await?;

    Ok(())
}

async fn handle_show_channels(ctx: &AppContext, interaction: &InteractionCreate) -> Result<()> {
    let interaction_client = ctx.http.interaction(ctx.application_id);

    fn fmt_ch(ch: Option<Id<ChannelMarker>>) -> String {
        match ch {
            Some(id) => format!("<#{id}> (`{id}`)"),
            None => "*Not set*".to_string(),
        }
    }

    fn fmt_list(chs: &[Id<ChannelMarker>]) -> String {
        if chs.is_empty() {
            "*Active in all channels*".to_string()
        } else {
            chs.iter()
                .map(|id| format!("<#{id}>"))
                .collect::<Vec<_>>()
                .join(", ")
        }
    }

    let channels_state = ctx.channels.read().await;

    let content = format!(
        "## 🛠️ Loftie Configured Channels\n\n\
        • **GitHub Mentions**: {}\n\
        • **Help Forum**: {}\n\
        • **Voice Hub**: {}\n\
        • **CI Workflow Runs**: {}\n\
        • **Commit Push Feed**: {}\n\
        • **Pull Requests Feed**: {}\n\
        • **Issues Feed**: {}\n\
        • **Audit Logs**: {}\n\n\
        -# Use `/setchannel feature:... channel:...` to modify any entry.",
        fmt_list(&channels_state.github_channels),
        fmt_ch(channels_state.help_channel_id),
        fmt_ch(channels_state.voice_channel_id),
        fmt_ch(channels_state.ci_channel_id),
        fmt_ch(channels_state.commits_channel_id),
        fmt_ch(channels_state.prs_channel_id),
        fmt_ch(channels_state.issues_channel_id),
        fmt_ch(channels_state.logs_channel_id),
    );

    let response = InteractionResponse {
        kind: InteractionResponseType::ChannelMessageWithSource,
        data: Some(
            InteractionResponseDataBuilder::new()
                .content(content)
                .flags(MessageFlags::EPHEMERAL)
                .build(),
        ),
    };

    interaction_client
        .create_response(interaction.id, &interaction.token, &response)
        .await?;

    Ok(())
}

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
                    .content("❌ Please provide both the feature and tag ID.")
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
                    .content(format!("❌ Invalid Snowflake ID: `{tag_id_str}`."))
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
                        "✅ Successfully configured **Solved Help Forum Tag** to `{tag_id_str}` (persisted to `.env`)."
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
    fn test_create_setchannel_command() {
        let cmd = create_setchannel_command();
        assert_eq!(cmd.name, "setchannel");
        assert_eq!(cmd.options.len(), 2);
    }

    #[test]
    fn test_create_settag_command() {
        let cmd = create_settag_command();
        assert_eq!(cmd.name, "settag");
        assert_eq!(cmd.options.len(), 2);
    }
}
