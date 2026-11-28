use twilight_model::{
    application::{
        command::{Command, CommandOptionChoice, CommandOptionChoiceValue, CommandType},
        interaction::application_command::{CommandData, CommandOptionValue},
    },
    channel::message::MessageFlags,
    gateway::payload::incoming::InteractionCreate,
    http::interaction::{InteractionResponse, InteractionResponseType},
};
use twilight_util::builder::{
    InteractionResponseDataBuilder,
    command::{CommandBuilder, StringBuilder},
};

use crate::{context::AppContext, error::Result, github::resolve_emoji};

pub fn create_issues_command() -> Command {
    CommandBuilder::new(
        "issues",
        "Search and view GitHub issues.",
        CommandType::ChatInput,
    )
    .option(
        StringBuilder::new("issue", "Issue to view (number or title)")
            .required(false)
            .autocomplete(true),
    )
    .option(
        StringBuilder::new(
            "repo",
            "GitHub repository (owner/repo). Defaults to configured repo.",
        )
        .required(false),
    )
    .build()
}

pub async fn handle_issue_autocomplete(
    ctx: &AppContext,
    interaction: &InteractionCreate,
    command: &CommandData,
) -> Result<()> {
    let interaction_client = ctx.http.interaction(ctx.application_id);

    let mut user_input = "";
    let mut custom_repo: Option<&str> = None;

    for opt in &command.options {
        match (&opt.name[..], &opt.value) {
            ("issue", CommandOptionValue::String(val)) => user_input = val.trim(),
            ("repo", CommandOptionValue::String(val)) => custom_repo = Some(val.trim()),
            _ => {}
        }
    }

    let default_repo = ctx.config.github_default_repo.as_deref();
    let target_repo = custom_repo.or(default_repo).unwrap_or("");

    let Some((owner, repo)) = target_repo.split_once('/') else {
        let response = InteractionResponse {
            kind: InteractionResponseType::ApplicationCommandAutocompleteResult,
            data: Some(
                InteractionResponseDataBuilder::new()
                    .choices(vec![])
                    .build(),
            ),
        };
        interaction_client
            .create_response(interaction.id, &interaction.token, &response)
            .await?;
        return Ok(());
    };

    let owner = owner.trim();
    let repo = repo.trim().trim_end_matches('/');

    let issues = match ctx.github_client.list_issues(owner, repo).await {
        Ok(list) => list,
        Err(e) => {
            tracing::warn!(error = ?e, owner, repo, "Failed to fetch issues for autocomplete");
            vec![]
        }
    };

    let needle = user_input.trim_start_matches('#');
    let needle_lower = needle.to_lowercase();
    let mut choices = Vec::with_capacity(25);

    for issue in issues {
        let num_str = issue.number.to_string();
        let matches = needle.is_empty()
            || num_str.starts_with(needle)
            || issue.title.to_lowercase().contains(&needle_lower);

        if matches {
            let state_icon = if issue.state == "closed" {
                if issue.state_reason.as_deref() == Some("not_planned") {
                    "⚪ "
                } else {
                    "🟣 "
                }
            } else {
                "🟢 "
            };
            let raw_label = format!("{state_icon}#{}: {}", issue.number, issue.title);
            let label = if raw_label.chars().count() > 95 {
                let truncated: String = raw_label.chars().take(92).collect();
                format!("{truncated}...")
            } else {
                raw_label
            };

            choices.push(CommandOptionChoice {
                name: label,
                name_localizations: None,
                value: CommandOptionChoiceValue::String(issue.number.to_string()),
            });

            if choices.len() >= 25 {
                break;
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

pub async fn handle_issue_command(
    ctx: &AppContext,
    interaction: &InteractionCreate,
    command: &CommandData,
) -> Result<()> {
    let interaction_client = ctx.http.interaction(ctx.application_id);

    let mut issue_raw = None;
    let mut custom_repo: Option<&str> = None;

    for opt in &command.options {
        match (&opt.name[..], &opt.value) {
            ("issue", CommandOptionValue::String(val)) => issue_raw = Some(val.trim()),
            ("repo", CommandOptionValue::String(val)) => custom_repo = Some(val.trim()),
            _ => {}
        }
    }

    let default_repo = ctx.config.github_default_repo.as_deref();
    let target_repo = custom_repo.or(default_repo).unwrap_or("");

    let Some((owner, repo)) = target_repo.split_once('/') else {
        let response = InteractionResponse {
            kind: InteractionResponseType::ChannelMessageWithSource,
            data: Some(
                InteractionResponseDataBuilder::new()
                    .content("No repository specified and no default repository configured.")
                    .flags(MessageFlags::EPHEMERAL)
                    .build(),
            ),
        };
        interaction_client
            .create_response(interaction.id, &interaction.token, &response)
            .await?;
        return Ok(());
    };

    let owner = owner.trim();
    let repo = repo.trim().trim_end_matches('/');

    // Case 1: Specific issue requested
    if let Some(raw) = issue_raw {
        let cleaned_num = raw
            .trim_start_matches('#')
            .split(|c: char| !c.is_ascii_digit())
            .next()
            .unwrap_or("");

        let Ok(issue_num) = cleaned_num.parse::<u64>() else {
            let response = InteractionResponse {
                kind: InteractionResponseType::ChannelMessageWithSource,
                data: Some(
                    InteractionResponseDataBuilder::new()
                        .content(format!("Invalid issue number: `{raw}`"))
                        .flags(MessageFlags::EPHEMERAL)
                        .build(),
                ),
            };
            interaction_client
                .create_response(interaction.id, &interaction.token, &response)
                .await?;
            return Ok(());
        };

        let issue = match ctx
            .github_client
            .fetch_issue_or_pr(owner, repo, issue_num)
            .await
        {
            Ok(item) => item,
            Err(e) => {
                let response = InteractionResponse {
                    kind: InteractionResponseType::ChannelMessageWithSource,
                    data: Some(
                        InteractionResponseDataBuilder::new()
                            .content(format!(
                                "Failed to fetch issue #{issue_num} from `{owner}/{repo}`: {e}"
                            ))
                            .flags(MessageFlags::EPHEMERAL)
                            .build(),
                    ),
                };
                interaction_client
                    .create_response(interaction.id, &interaction.token, &response)
                    .await?;
                return Ok(());
            }
        };

        let emoji_name = if issue.is_pull_request {
            if issue.merged {
                "pull_merged"
            } else if issue.draft {
                "pull_draft"
            } else if issue.state == "closed" {
                "pull_closed"
            } else {
                "pull_open"
            }
        } else if issue.state == "closed" {
            if issue.state_reason.as_deref() == Some("not_planned") {
                "issue_closed_unplanned"
            } else {
                "issue_closed_completed"
            }
        } else {
            "issue_open"
        };

        let icon = resolve_emoji(&Some(ctx.cache.clone()), interaction.guild_id, emoji_name);
        let kind = if issue.is_pull_request {
            "Pull Request"
        } else {
            "Issue"
        };

        let timestamp_str = if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(&issue.created_at)
        {
            let unix_ts = dt.timestamp();
            format!(" on <t:{unix_ts}:D> (<t:{unix_ts}:R>)")
        } else {
            String::new()
        };

        let mut content = format!(
            "{icon} **{kind} [#{issue_num}](<{}>):** {}\n\
            -# by [@{}](<{}>) in [`{owner}/{repo}`](<https://github.com/{owner}/{repo}>){timestamp_str}\n",
            issue.html_url, issue.title, issue.author_login, issue.author_url,
        );

        let labels_str = if issue.labels.is_empty() {
            String::new()
        } else {
            let formatted = issue
                .labels
                .iter()
                .take(4)
                .map(|l| format!("`{l}`"))
                .collect::<Vec<_>>()
                .join(", ");
            format!(" • labels: {formatted}")
        };

        let state_label = match issue.state.as_str() {
            "closed" => "closed",
            _ => "open",
        };

        content.push_str(&format!("-# status: `{state_label}`{labels_str}\n"));

        if let Some(ref body) = issue.body {
            let trimmed = body.trim();
            if !trimmed.is_empty() {
                let preview: String = trimmed.lines().take(4).collect::<Vec<_>>().join("\n");
                let bound = if preview.len() > 300 {
                    format!("{}...", &preview[..297])
                } else {
                    preview
                };

                content.push_str(&format!("\n> {}", bound.replace('\n', "\n> ")));
            }
        }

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

        return Ok(());
    }

    // Case 2: No specific issue given — list recent open issues
    let issues = match ctx.github_client.list_issues(owner, repo).await {
        Ok(list) => list,
        Err(e) => {
            let response = InteractionResponse {
                kind: InteractionResponseType::ChannelMessageWithSource,
                data: Some(
                    InteractionResponseDataBuilder::new()
                        .content(format!("Failed to list issues from `{owner}/{repo}`: {e}"))
                        .flags(MessageFlags::EPHEMERAL)
                        .build(),
                ),
            };
            interaction_client
                .create_response(interaction.id, &interaction.token, &response)
                .await?;
            return Ok(());
        }
    };

    let open_issues: Vec<_> = issues
        .into_iter()
        .filter(|i| i.state == "open")
        .take(10)
        .collect();

    let icon = resolve_emoji(&Some(ctx.cache.clone()), interaction.guild_id, "issue_open");
    let mut content = format!(
        "{icon} **Recent Open Issues in [`{owner}/{repo}`](<https://github.com/{owner}/{repo}>):**\n\n"
    );

    if open_issues.is_empty() {
        content.push_str("-# *No open issues found.*");
    } else {
        for issue in open_issues {
            let raw_title = if issue.title.len() > 60 {
                format!("{}...", &issue.title[..57])
            } else {
                issue.title
            };
            content.push_str(&format!(
                "-# • [#{num}](<https://github.com/{owner}/{repo}/issues/{num}>): {title}\n",
                num = issue.number,
                title = raw_title
            ));
        }
    }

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
    fn test_create_issues_command() {
        let cmd = create_issues_command();
        assert_eq!(cmd.name, "issues");
        assert_eq!(cmd.options.len(), 2);
        assert_eq!(cmd.options[0].name, "issue");
        assert!(cmd.options[0].autocomplete.unwrap_or(false));
    }
}
