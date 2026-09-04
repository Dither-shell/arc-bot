//! Strongly-typed configuration loaded from environment variables (.env).

use std::env;
use twilight_model::{
    gateway::presence::{ActivityType, Status},
    id::{
        Id,
        marker::{ApplicationMarker, ChannelMarker, GuildMarker, TagMarker},
    },
};

use crate::error::{BotError, Result};

#[derive(Debug, Clone)]
pub struct Config {
    pub token: String,
    pub application_id: Id<ApplicationMarker>,
    pub guild_id: Option<Id<GuildMarker>>,
    pub help_channel_id: Option<Id<ChannelMarker>>,
    pub help_solved_tag_id: Option<Id<TagMarker>>,
    pub voice_channel_id: Option<Id<ChannelMarker>>,
    pub logs_channel_id: Option<Id<ChannelMarker>>,
    pub ci_channel_id: Option<Id<ChannelMarker>>,
    pub commits_channel_id: Option<Id<ChannelMarker>>,
    pub prs_channel_id: Option<Id<ChannelMarker>>,
    pub issues_channel_id: Option<Id<ChannelMarker>>,
    pub webhook_port: Option<u16>,
    pub webhook_secret: Option<String>,
    pub presence: PresenceConfig,
    pub github_token: Option<String>,
    pub github_default_repo: Option<String>,
    pub github_channels: Vec<Id<ChannelMarker>>,
}

#[derive(Debug, Clone)]
pub struct PresenceConfig {
    pub status: Status,
    pub activity_type: ActivityType,
    pub activity_name: Option<String>,
    pub mobile: bool,
}

impl Default for PresenceConfig {
    fn default() -> Self {
        Self {
            status: Status::Online,
            activity_type: ActivityType::Playing,
            activity_name: Some("Loftie".to_string()),
            mobile: true,
        }
    }
}

impl Config {
    /// Load configuration from environment variables (with .env support).
    pub fn from_env() -> Result<Self> {
        let token = env::var("DISCORD_TOKEN")
            .or_else(|_| env::var("TOKEN"))
            .map_err(|_| BotError::MissingEnv("DISCORD_TOKEN"))?;

        if token.trim().is_empty() {
            return Err(BotError::MissingEnv("DISCORD_TOKEN"));
        }

        let application_id = parse_required_snowflake::<ApplicationMarker>("APPLICATION_ID")
            .or_else(|_| parse_required_snowflake::<ApplicationMarker>("DISCORD_APPLICATION_ID"))?;

        let guild_id = parse_optional_snowflake::<GuildMarker>("GUILD_ID")?;
        let help_channel_id = parse_optional_snowflake::<ChannelMarker>("HELP_CHANNEL_ID")
            .or_else(|_| parse_optional_snowflake::<ChannelMarker>("DISCORD_HELP_CHANNEL_ID"))?;
        let help_solved_tag_id = parse_optional_snowflake::<TagMarker>("HELP_SOLVED_TAG_ID")?;
        let voice_channel_id = parse_optional_snowflake::<ChannelMarker>("VOICE_CHANNEL_ID")
            .or_else(|_| parse_optional_snowflake::<ChannelMarker>("TEMP_VOICE_CHANNEL_ID"))?;
        let logs_channel_id = parse_optional_snowflake::<ChannelMarker>("LOGS_CHANNEL_ID")?;
        let ci_channel_id = parse_optional_snowflake::<ChannelMarker>("CI_CHANNEL_ID")?;
        let commits_channel_id = parse_optional_snowflake::<ChannelMarker>("COMMITS_CHANNEL_ID")?;
        let prs_channel_id = parse_optional_snowflake::<ChannelMarker>("PRS_CHANNEL_ID")?;
        let issues_channel_id = parse_optional_snowflake::<ChannelMarker>("ISSUES_CHANNEL_ID")?;

        let webhook_port = env::var("GITHUB_WEBHOOK_PORT")
            .or_else(|_| env::var("WEBHOOK_PORT"))
            .or_else(|_| env::var("PORT"))
            .ok()
            .and_then(|s| s.trim().parse::<u16>().ok());

        let webhook_secret = env::var("GITHUB_WEBHOOK_SECRET")
            .or_else(|_| env::var("WEBHOOK_SECRET"))
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        let github_token = env::var("GITHUB_TOKEN")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        let github_default_repo = env::var("GITHUB_DEFAULT_REPO")
            .or_else(|_| env::var("GITHUB_REPO"))
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        let github_channels = env::var("GITHUB_CHANNELS")
            .ok()
            .map(|raw| {
                raw.split(',')
                    .filter_map(|s| s.trim().parse::<u64>().ok().map(Id::new))
                    .collect::<Vec<Id<ChannelMarker>>>()
            })
            .unwrap_or_default();

        let status_str = env::var("BOT_STATUS").unwrap_or_else(|_| "online".to_string());
        let status = match status_str.to_ascii_lowercase().as_str() {
            "idle" => Status::Idle,
            "dnd" | "do_not_disturb" => Status::DoNotDisturb,
            "invisible" => Status::Invisible,
            _ => Status::Online,
        };

        let activity_type_str =
            env::var("BOT_ACTIVITY_TYPE").unwrap_or_else(|_| "playing".to_string());
        let activity_type = match activity_type_str.to_ascii_lowercase().as_str() {
            "streaming" => ActivityType::Streaming,
            "listening" => ActivityType::Listening,
            "watching" => ActivityType::Watching,
            "custom" => ActivityType::Custom,
            _ => ActivityType::Playing,
        };

        let activity_name = env::var("BOT_ACTIVITY_NAME")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| Some("Loftie".to_string()));

        let mobile = env::var("BOT_MOBILE_PRESENCE")
            .map(|v| v.eq_ignore_ascii_case("true") || v == "1")
            .unwrap_or(true);

        Ok(Self {
            token,
            application_id,
            guild_id,
            help_channel_id,
            help_solved_tag_id,
            voice_channel_id,
            logs_channel_id,
            ci_channel_id,
            commits_channel_id,
            prs_channel_id,
            issues_channel_id,
            webhook_port,
            webhook_secret,
            presence: PresenceConfig {
                status,
                activity_type,
                activity_name,
                mobile,
            },
            github_token,
            github_default_repo,
            github_channels,
        })
    }

    /// Update a key-value pair in `.env` on disk, preserving comments and format.
    pub fn update_env_file(key: &str, value: &str) -> Result<()> {
        let env_path = std::path::Path::new(".env");
        let content = std::fs::read_to_string(env_path).unwrap_or_default();
        let mut new_lines = Vec::new();
        let mut found = false;
        let prefix = format!("{key}=");

        for line in content.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with(&prefix)
                || (trimmed.starts_with('#')
                    && trimmed
                        .trim_start_matches('#')
                        .trim_start()
                        .starts_with(&prefix))
            {
                new_lines.push(format!("{key}={value}"));
                found = true;
            } else {
                new_lines.push(line.to_string());
            }
        }

        if !found {
            new_lines.push(format!("{key}={value}"));
        }

        let mut output = new_lines.join("\n");
        if !output.ends_with('\n') {
            output.push('\n');
        }

        std::fs::write(env_path, output)
            .map_err(|e| BotError::Custom(format!("Failed to write .env: {e}")))?;
        Ok(())
    }
}

/// Helper to parse a required snowflake ID from an environment variable.
fn parse_required_snowflake<M>(env_var: &'static str) -> Result<Id<M>> {
    let raw = env::var(env_var).map_err(|_| BotError::MissingEnv(env_var))?;
    let raw_trimmed = raw.trim();
    if raw_trimmed.is_empty() {
        return Err(BotError::MissingEnv(env_var));
    }
    raw_trimmed
        .parse::<u64>()
        .map(Id::new)
        .map_err(|_| BotError::InvalidSnowflake {
            field: env_var,
            value: raw,
        })
}

/// Helper to parse an optional snowflake ID from an environment variable.
fn parse_optional_snowflake<M>(env_var: &'static str) -> Result<Option<Id<M>>> {
    match env::var(env_var) {
        Ok(val) => {
            let trimmed = val.trim();
            if trimmed.is_empty() {
                Ok(None)
            } else {
                trimmed
                    .parse::<u64>()
                    .map(|id| Some(Id::new(id)))
                    .map_err(|_| BotError::InvalidSnowflake {
                        field: env_var,
                        value: val,
                    })
            }
        }
        Err(_) => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_presence_default() {
        let presence = PresenceConfig::default();
        assert_eq!(presence.status, Status::Online);
        assert_eq!(presence.activity_type, ActivityType::Playing);
        assert_eq!(presence.activity_name, Some("Loftie".to_string()));
        assert!(presence.mobile);
    }
}
