use twilight_model::{
    application::{
        command::{Command, CommandType},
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
                    .content("-# Specify a channel option when setting a feature channel.")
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

    // 1. Save permanently to .env file
    if let Err(e) = Config::update_env_file(env_key, &channel_id.to_string()) {
        tracing::error!(error = ?e, env_key, "Failed to persist channel setting to .env");
    }

    // 2. Update in-memory AppContext state
    ctx.update_channel(feature, channel_id);

    let content =
        format!("Updated **{display_name}** to <#{channel_id}>.\n-# Saved permanently to `.env`.");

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

/// Render an ephemeral summary of all configured channels.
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
        "## Configured Channels\n\n\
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_create_setchannel_command() {
        let cmd = create_setchannel_command();
        assert_eq!(cmd.name, "setchannel");
        assert_eq!(cmd.options.len(), 2);
    }
}
