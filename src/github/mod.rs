//! GitHub integration subsystem for Discord: entity mentions, commit previews, code slices, and edit/delete sync.

pub mod client;
pub mod emojis;
pub mod linker;
pub mod parser;
pub mod webhooks;

pub use client::GitHubClient;
pub use linker::MessageLinker;
pub use parser::{GitHubTarget, parse_message_entities};
pub use webhooks::start_webhook_server;

use std::sync::Arc;
use twilight_cache_inmemory::InMemoryCache;
use twilight_http::Client;
use twilight_model::{
    channel::message::MessageFlags,
    gateway::payload::incoming::{MessageCreate, MessageDelete, MessageUpdate},
    id::{
        Id,
        marker::{ChannelMarker, GuildMarker},
    },
};

use crate::config::Config;

pub fn resolve_emoji(
    cache: &Option<Arc<InMemoryCache>>,
    guild_id: Option<Id<GuildMarker>>,
    name: &str,
) -> String {
    // Bot-owned application emojis never consume a guild's emoji slots.
    if let Some(mention) = emojis::resolve(name) {
        return mention;
    }

    let Some(c) = cache else {
        return format!(":{name}:");
    };

    if let Some(gid) = guild_id {
        if let Some(guild_emojis) = c.guild_emojis(gid) {
            for emoji_id in guild_emojis.iter() {
                if let Some(emoji) = c.emoji(*emoji_id) {
                    if emoji.name() == name {
                        let prefix = if emoji.animated() { "a" } else { "" };
                        return format!("<{prefix}:{name}:{}>", emoji.id());
                    }
                }
            }
        }
    }

    // Fallback: search all other guilds in cache
    for guild in c.iter().guilds() {
        if Some(guild.id()) == guild_id {
            continue;
        }
        if let Some(guild_emojis) = c.guild_emojis(guild.id()) {
            for emoji_id in guild_emojis.iter() {
                if let Some(emoji) = c.emoji(*emoji_id) {
                    if emoji.name() == name {
                        let prefix = if emoji.animated() { "a" } else { "" };
                        return format!("<{prefix}:{name}:{}>", emoji.id());
                    }
                }
            }
        }
    }

    format!(":{name}:")
}

fn escape_markdown(text: &str) -> String {
    text.replace('*', "\\*")
        .replace('_', "\\_")
        .replace('`', "\\`")
        .replace('~', "\\~")
        .replace('<', "\\<")
        .replace('>', "\\>")
}

pub fn format_issue_pr(
    data: &client::GitHubIssuePr,
    owner: &str,
    repo: &str,
    cache: &Option<Arc<InMemoryCache>>,
    guild_id: Option<Id<GuildMarker>>,
) -> String {
    let emoji_name = if data.is_pull_request {
        if data.merged {
            "pull_merged"
        } else if data.draft {
            "pull_draft"
        } else if data.state == "closed" {
            "pull_closed"
        } else {
            "pull_open"
        }
    } else if data.state == "closed" {
        if data.state_reason.as_deref() == Some("not_planned") {
            "issue_closed_unplanned"
        } else {
            "issue_closed_completed"
        }
    } else {
        "issue_open"
    };

    let emoji = resolve_emoji(cache, guild_id, emoji_name);
    let kind = if data.is_pull_request {
        "Pull Request"
    } else {
        "Issue"
    };

    let escaped_title = escape_markdown(&data.title);
    let mut out = format!(
        "{emoji} **{kind} [#{}]({}):** {escaped_title}\n",
        data.number,
        format_args!("<{}>", data.html_url)
    );

    let subtext_user = if data.author_url.is_empty() {
        format!("`@{}`", data.author_login)
    } else {
        format!(
            "[@{}]({})",
            data.author_login,
            format_args!("<{}>", data.author_url)
        )
    };

    let timestamp_str = if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(&data.created_at) {
        let unix_ts = dt.timestamp();
        format!(" on <t:{unix_ts}:D> (<t:{unix_ts}:R>)")
    } else {
        String::new()
    };

    out.push_str(&format!(
        "-# by {subtext_user} in [`{owner}/{repo}`](<https://github.com/{owner}/{repo}>){timestamp_str}"
    ));

    if data.is_pull_request {
        if let (Some(add), Some(del), Some(files)) =
            (data.additions, data.deletions, data.changed_files)
        {
            if files > 0 && (add > 0 || del > 0) {
                out.push_str(&format!(
                    "\n-# diff size: `+{add}` `-{del}` ({files} files changed)"
                ));
            }
        }
    } else if !data.labels.is_empty() {
        let label_count = data.labels.len();
        let display_labels = data
            .labels
            .iter()
            .take(3)
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        if label_count > 3 {
            out.push_str(&format!(" • labels: {display_labels} +{}", label_count - 3));
        } else {
            out.push_str(&format!(" • labels: {display_labels}"));
        }
    }

    out
}

pub fn format_commit(
    data: &client::GitHubCommit,
    owner: &str,
    repo: &str,
    cache: &Option<Arc<InMemoryCache>>,
    guild_id: Option<Id<GuildMarker>>,
) -> String {
    let emoji = resolve_emoji(cache, guild_id, "commit");
    let short_sha = if data.sha.len() >= 7 {
        &data.sha[..7]
    } else {
        &data.sha
    };

    let escaped_headline = escape_markdown(&data.message_headline);
    let mut out = format!(
        "{emoji} **Commit [{owner}/{repo}@{short_sha}]({}):** {escaped_headline}\n",
        data.html_url
    );

    let author_text = match &data.author_login {
        Some(login) => format!("[@{login}](https://github.com/{login})"),
        None => format!("`{}`", data.author_name),
    };

    out.push_str(&format!(
        "-# by {author_text} in [{owner}/{repo}](https://github.com/{owner}/{repo})"
    ));

    if data.additions > 0 || data.deletions > 0 || data.total_files > 0 {
        out.push_str(&format!(
            " • diff: +{} -{} ({} files)",
            data.additions, data.deletions, data.total_files
        ));
    }

    if let Some(ref patch) = data.patch {
        if !patch.trim().is_empty() {
            let trimmed = if patch.len() > 1000 {
                format!("{}...\n# Truncated diff", &patch[..1000])
            } else {
                patch.clone()
            };
            out.push_str(&format!("\n```diff\n{trimmed}\n```"));
        }
    }

    out
}

pub fn format_code_snippet(
    data: &client::GitHubSnippet,
    owner: &str,
    repo: &str,
    path: &str,
) -> String {
    let mut out = format!(
        "📄 **[{owner}/{repo}](https://github.com/{owner}/{repo}) • `{path}` (L{}-L{})**\n",
        data.start_line, data.end_line
    );

    let ext = &data.extension;
    let code_trimmed = if data.code.len() > 1700 {
        format!("{}...\n// Truncated (too long)", &data.code[..1700])
    } else {
        data.code.clone()
    };

    out.push_str(&format!("```{ext}\n{code_trimmed}\n```"));
    out
}

pub async fn handle_message_create(
    http: &Arc<Client>,
    gh_client: &GitHubClient,
    linker: &MessageLinker,
    config: &Config,
    active_channels: &[Id<ChannelMarker>],
    cache: &Option<Arc<InMemoryCache>>,
    msg: &MessageCreate,
) {
    if msg.author.bot {
        return;
    }

    if !active_channels.is_empty() && !active_channels.contains(&msg.channel_id) {
        return;
    }

    let targets = parse_message_entities(&msg.content, config.github_default_repo.as_deref());
    if targets.is_empty() {
        return;
    }

    let mut rendered_sections = Vec::new();

    for target in targets {
        match target {
            GitHubTarget::IssueOrPr {
                owner,
                repo,
                number,
            } => match gh_client.fetch_issue_or_pr(&owner, &repo, number).await {
                Ok(data) => {
                    rendered_sections.push(format_issue_pr(
                        &data,
                        &owner,
                        &repo,
                        cache,
                        msg.guild_id,
                    ));
                }
                Err(e) => {
                    tracing::debug!(error = ?e, owner, repo, number, "Could not fetch GitHub Issue/PR");
                }
            },
            GitHubTarget::Commit { owner, repo, sha } => {
                match gh_client.fetch_commit(&owner, &repo, &sha).await {
                    Ok(data) => {
                        rendered_sections.push(format_commit(
                            &data,
                            &owner,
                            &repo,
                            cache,
                            msg.guild_id,
                        ));
                    }
                    Err(e) => {
                        tracing::debug!(error = ?e, owner, repo, sha, "Could not fetch GitHub Commit");
                    }
                }
            }
            GitHubTarget::CodeSnippet {
                owner,
                repo,
                revision,
                path,
                start_line,
                end_line,
            } => {
                match gh_client
                    .fetch_code_snippet(&owner, &repo, &revision, &path, start_line, end_line)
                    .await
                {
                    Ok(data) => {
                        rendered_sections.push(format_code_snippet(&data, &owner, &repo, &path));
                    }
                    Err(e) => {
                        tracing::debug!(error = ?e, owner, repo, path, "Could not fetch GitHub Code Snippet");
                    }
                }
            }
        }
    }

    if rendered_sections.is_empty() {
        return;
    }

    let combined_reply = rendered_sections.join("\n\n");

    // Reply to the user message with SUPPRESS_EMBEDS to prevent secondary user profile embeds
    match http
        .create_message(msg.channel_id)
        .reply(msg.id)
        .flags(MessageFlags::SUPPRESS_EMBEDS)
        .content(&combined_reply)
        .await
    {
        Ok(resp) => {
            if let Ok(bot_msg) = resp.model().await {
                // Link user message to bot reply for 24h edit/delete sync
                linker.link(
                    msg.id,
                    bot_msg.id,
                    msg.channel_id,
                    msg.author.id,
                    msg.content.clone(),
                );

                // Suppress default Discord URL embed on user message after a short moment if it had a URL
                if msg.content.contains("http://") || msg.content.contains("https://") {
                    let http_clone = Arc::clone(http);
                    let channel_id = msg.channel_id;
                    let message_id = msg.id;
                    tokio::spawn(async move {
                        tokio::time::sleep(std::time::Duration::from_secs(3)).await;
                        let _ = http_clone
                            .update_message(channel_id, message_id)
                            .flags(MessageFlags::SUPPRESS_EMBEDS)
                            .await;
                    });
                }
            }
        }
        Err(e) => {
            tracing::error!(error = ?e, "Failed to send GitHub reply message");
        }
    }
}

/// Handle `MessageUpdate` event for real-time edit synchronization.
pub async fn handle_message_update(
    http: &Arc<Client>,
    gh_client: &GitHubClient,
    linker: &MessageLinker,
    config: &Config,
    cache: &Option<Arc<InMemoryCache>>,
    update: &MessageUpdate,
) {
    let Some(linked) = linker.get(update.id) else {
        return;
    };

    let content = &update.content;
    if content.trim().is_empty() || linked.last_content == *content {
        return; // Ignore flag/embed updates that didn't change the actual message text
    }

    let targets = parse_message_entities(content, config.github_default_repo.as_deref());
    if targets.is_empty() {
        return;
    }

    linker.update_content(update.id, content.clone());

    let mut rendered_sections = Vec::new();
    for target in targets {
        match target {
            GitHubTarget::IssueOrPr {
                owner,
                repo,
                number,
            } => {
                if let Ok(data) = gh_client.fetch_issue_or_pr(&owner, &repo, number).await {
                    rendered_sections.push(format_issue_pr(
                        &data,
                        &owner,
                        &repo,
                        cache,
                        update.guild_id,
                    ));
                }
            }
            GitHubTarget::Commit { owner, repo, sha } => {
                if let Ok(data) = gh_client.fetch_commit(&owner, &repo, &sha).await {
                    rendered_sections.push(format_commit(
                        &data,
                        &owner,
                        &repo,
                        cache,
                        update.guild_id,
                    ));
                }
            }
            GitHubTarget::CodeSnippet {
                owner,
                repo,
                revision,
                path,
                start_line,
                end_line,
            } => {
                if let Ok(data) = gh_client
                    .fetch_code_snippet(&owner, &repo, &revision, &path, start_line, end_line)
                    .await
                {
                    rendered_sections.push(format_code_snippet(&data, &owner, &repo, &path));
                }
            }
        }
    }

    if !rendered_sections.is_empty() {
        let new_reply = rendered_sections.join("\n\n");
        let _ = http
            .update_message(linked.channel_id, linked.bot_message_id)
            .flags(MessageFlags::SUPPRESS_EMBEDS)
            .content(Some(&new_reply))
            .await;
    }
}

/// Handle `MessageDelete` event for automatic bot reply cleanup.
pub async fn handle_message_delete(
    http: &Arc<Client>,
    linker: &MessageLinker,
    delete: &MessageDelete,
) {
    if let Some(linked) = linker.remove(delete.id) {
        let _ = http
            .delete_message(linked.channel_id, linked.bot_message_id)
            .await;
    }
}
