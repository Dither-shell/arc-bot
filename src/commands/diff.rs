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

pub fn create_diff_command() -> Command {
    CommandBuilder::new(
        "diff",
        "View the git diff of a GitHub pull request.",
        CommandType::ChatInput,
    )
    .option(
        StringBuilder::new("pr", "Pull request to inspect (number or title)")
            .required(true)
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

pub async fn handle_diff_autocomplete(
    ctx: &AppContext,
    interaction: &InteractionCreate,
    command: &CommandData,
) -> Result<()> {
    let interaction_client = ctx.http.interaction(ctx.application_id);

    let mut user_input = "";
    let mut custom_repo: Option<&str> = None;

    for opt in &command.options {
        match (&opt.name[..], &opt.value) {
            ("pr", CommandOptionValue::String(val)) => user_input = val.trim(),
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

    let prs = match ctx.github_client.list_pull_requests(owner, repo).await {
        Ok(list) => list,
        Err(e) => {
            tracing::warn!(error = ?e, owner, repo, "Failed to fetch PRs for autocomplete");
            vec![]
        }
    };

    let needle = user_input.trim_start_matches('#');
    let needle_lower = needle.to_lowercase();
    let mut choices = Vec::with_capacity(25);

    for pr in prs {
        let num_str = pr.number.to_string();
        let matches = needle.is_empty()
            || num_str.starts_with(needle)
            || pr.title.to_lowercase().contains(&needle_lower);

        if matches {
            let state_icon = if pr.draft {
                "⚪ [Draft] "
            } else if pr.merged {
                "🟣 "
            } else if pr.state == "closed" {
                "🔴 "
            } else {
                "🟢 "
            };
            let raw_label = format!("{state_icon}#{}: {}", pr.number, pr.title);
            let label = if raw_label.chars().count() > 95 {
                let truncated: String = raw_label.chars().take(92).collect();
                format!("{truncated}...")
            } else {
                raw_label
            };

            choices.push(CommandOptionChoice {
                name: label,
                name_localizations: None,
                value: CommandOptionChoiceValue::String(pr.number.to_string()),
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

pub async fn handle_diff_command(
    ctx: &AppContext,
    interaction: &InteractionCreate,
    command: &CommandData,
) -> Result<()> {
    let interaction_client = ctx.http.interaction(ctx.application_id);

    let mut pr_raw = String::new();
    let mut custom_repo: Option<&str> = None;

    for opt in &command.options {
        match (&opt.name[..], &opt.value) {
            ("pr", CommandOptionValue::String(val)) => pr_raw = val.trim().to_string(),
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

    let cleaned_num = pr_raw
        .trim_start_matches('#')
        .split(|c: char| !c.is_ascii_digit())
        .next()
        .unwrap_or("");

    let Ok(pr_number) = cleaned_num.parse::<u64>() else {
        let response = InteractionResponse {
            kind: InteractionResponseType::ChannelMessageWithSource,
            data: Some(
                InteractionResponseDataBuilder::new()
                    .content(format!("Invalid PR number: `{pr_raw}`"))
                    .flags(MessageFlags::EPHEMERAL)
                    .build(),
            ),
        };
        interaction_client
            .create_response(interaction.id, &interaction.token, &response)
            .await?;
        return Ok(());
    };

    let pr = match ctx
        .github_client
        .fetch_issue_or_pr(owner, repo, pr_number)
        .await
    {
        Ok(item) => item,
        Err(e) => {
            let response = InteractionResponse {
                kind: InteractionResponseType::ChannelMessageWithSource,
                data: Some(
                    InteractionResponseDataBuilder::new()
                        .content(format!(
                            "Failed to fetch PR details for #{pr_number} from `{owner}/{repo}`: {e}"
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

    if !pr.is_pull_request {
        let response = InteractionResponse {
            kind: InteractionResponseType::ChannelMessageWithSource,
            data: Some(
                InteractionResponseDataBuilder::new()
                    .content(format!(
                        "#{pr_number} in `{owner}/{repo}` is an Issue, not a Pull Request. Use `/issues` instead."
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

    let diff_text = match ctx
        .github_client
        .fetch_pr_diff(owner, repo, pr_number)
        .await
    {
        Ok(text) => text,
        Err(e) => {
            let response = InteractionResponse {
                kind: InteractionResponseType::ChannelMessageWithSource,
                data: Some(
                    InteractionResponseDataBuilder::new()
                        .content(format!("Failed to fetch diff for PR #{pr_number}: {e}"))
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

    let emoji_name = if pr.merged {
        "pull_merged"
    } else if pr.draft {
        "pull_draft"
    } else if pr.state == "closed" {
        "pull_closed"
    } else {
        "pull_open"
    };

    let icon = resolve_emoji(&Some(ctx.cache.clone()), interaction.guild_id, emoji_name);

    let diff_stats = match (pr.additions, pr.deletions, pr.changed_files) {
        (Some(add), Some(del), Some(files)) if files > 0 && (add > 0 || del > 0) => {
            format!("\n-# diff size: `+{add}` `-{del}` ({files} files changed)")
        }
        _ => String::new(),
    };

    let timestamp_str = if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(&pr.created_at) {
        let unix_ts = dt.timestamp();
        format!(" on <t:{unix_ts}:D> (<t:{unix_ts}:R>)")
    } else {
        String::new()
    };

    let author_formatted = if pr.author_url.is_empty() {
        format!("`@{}`", pr.author_login)
    } else {
        format!(
            "[@{}]({})",
            pr.author_login,
            format_args!("<{}>", pr.author_url)
        )
    };

    let header = format!(
        "{icon} **Diff for Pull Request [#{pr_number}](<{}>):** {}\n\
        -# by {author_formatted} in [`{owner}/{repo}`](<https://github.com/{owner}/{repo}>){timestamp_str}{diff_stats}",
        pr.html_url, pr.title,
    );

    let content = format_diff_message(&header, &diff_text, &pr.html_url);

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

/// Clean raw unified diff for Discord display:
/// - Strips git blob index lines (e.g. `index 0000000..b68ddcc 100644`) to save space.
/// - Escapes backtick sequences to prevent escaping codeblocks.
pub fn clean_git_diff(raw_diff: &str) -> String {
    let mut cleaned = String::with_capacity(raw_diff.len());

    for line in raw_diff.lines() {
        if line.starts_with("index ") && line.contains("..") {
            continue;
        }
        cleaned.push_str(line);
        cleaned.push('\n');
    }

    if cleaned.ends_with('\n') {
        cleaned.pop();
    }

    cleaned.replace("```", "ˋˋˋ")
}

/// Format the diff message ensuring it never exceeds Discord's 2000-char message limit.
pub fn format_diff_message(header: &str, diff_text: &str, pr_url: &str) -> String {
    const MAX_DISCORD_CHARS: usize = 1950;

    let clean_diff = clean_git_diff(diff_text);
    if clean_diff.trim().is_empty() {
        return format!("{header}\n\n```diff\n# No code changes\n```");
    }

    // Try full diff first
    let full_block = format!("```diff\n{clean_diff}\n```");
    let full_candidate = format!("{header}\n\n{full_block}");
    if full_candidate.chars().count() <= MAX_DISCORD_CHARS {
        return full_candidate;
    }

    // Must truncate safely within budget
    let prefix = "```diff\n";
    let suffix = format!(
        "\n```\n-# *Diff truncated to fit Discord message limit. [View full diff on GitHub](<{pr_url}/files>)*"
    );

    let overhead = header.chars().count() + 2 + prefix.chars().count() + suffix.chars().count();
    let budget = MAX_DISCORD_CHARS.saturating_sub(overhead);

    let candidate_str: String = clean_diff.chars().take(budget).collect();

    // Prefer cutting at a newline if there's one reasonably far in (> 100 chars)
    let cut_str = if let Some(last_nl) = candidate_str.rfind('\n') {
        if last_nl > 100 {
            &candidate_str[..last_nl]
        } else {
            &candidate_str
        }
    } else {
        &candidate_str
    };

    let result = format!("{header}\n\n{prefix}{cut_str}{suffix}");

    if result.chars().count() > 2000 {
        let hard_safe: String = result.chars().take(1900).collect();
        format!("{hard_safe}\n```\n-# *Diff truncated.*")
    } else {
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_create_diff_command() {
        let cmd = create_diff_command();
        assert_eq!(cmd.name, "diff");
        assert_eq!(cmd.options.len(), 2);
        assert_eq!(cmd.options[0].name, "pr");
        assert!(cmd.options[0].autocomplete.unwrap_or(false));
    }

    #[test]
    fn test_format_diff_message_empty() {
        let res = format_diff_message("Header", "", "https://github.com/a/b/pull/1");
        assert!(res.contains("# No code changes"));
        assert!(res.chars().count() < 2000);
    }

    #[test]
    fn test_format_diff_message_small() {
        let diff = "+ line 1\n- line 2";
        let res = format_diff_message("Header", diff, "https://github.com/a/b/pull/1");
        assert!(res.contains("+ line 1"));
        assert!(!res.contains("Diff truncated"));
        assert!(res.chars().count() < 2000);
    }

    #[test]
    fn test_format_diff_message_huge() {
        let header = "Icon Header info for PR #3 in owner/repo";
        let huge_diff = "+ Added line with lots of text\n".repeat(500);
        let res = format_diff_message(header, &huge_diff, "https://github.com/a/b/pull/1");
        assert!(res.contains("Diff truncated"));
        assert!(res.chars().count() <= 1950);
    }

    #[test]
    fn test_clean_git_diff() {
        let raw = "diff --git a/file b/file\nindex 1234567..89abcdef 100644\n--- a/file\n+++ b/file\n+new line";
        let cleaned = clean_git_diff(raw);
        assert!(!cleaned.contains("index "));
        assert!(cleaned.contains("+new line"));
    }
}
