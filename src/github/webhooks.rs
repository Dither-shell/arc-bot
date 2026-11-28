//! GitHub Webhook receiver for real-time CI workflow runs, commits, PRs, and issues.

use hmac::{Hmac, Mac};
use serde::Deserialize;
use sha2::Sha256;
use std::{net::SocketAddr, sync::Arc};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};
use tokio_util::sync::CancellationToken;
use twilight_cache_inmemory::InMemoryCache;
use twilight_http::Client;
use twilight_model::{
    channel::message::MessageFlags,
    id::{
        Id,
        marker::{ChannelMarker, GuildMarker},
    },
};

use crate::{
    error::{BotError, Result},
    github::resolve_emoji,
};

type HmacSha256 = Hmac<Sha256>;

/// Payload model for GitHub `workflow_run` (CI Actions) events.
#[derive(Debug, Deserialize)]
pub struct WorkflowRunEvent {
    pub action: String,
    pub workflow_run: WorkflowRun,
    pub repository: WebhookRepo,
    pub sender: WebhookUser,
}

#[derive(Debug, Deserialize)]
pub struct WorkflowRun {
    pub id: u64,
    pub name: String,
    pub head_branch: String,
    pub head_sha: String,
    pub status: String,
    pub conclusion: Option<String>,
    pub html_url: String,
    pub actor: Option<WebhookUser>,
}

#[derive(Debug, Deserialize)]
pub struct PushEvent {
    #[serde(rename = "ref")]
    pub git_ref: String,
    pub repository: WebhookRepo,
    #[serde(default)]
    pub pusher: Option<WebhookPusher>,
    #[serde(default)]
    pub commits: Vec<PushCommit>,
}

#[derive(Debug, Deserialize)]
pub struct PushCommit {
    pub id: String,
    pub message: String,
    pub author: PushCommitAuthor,
    pub url: String,
    #[serde(default)]
    pub added: Vec<String>,
    #[serde(default)]
    pub removed: Vec<String>,
    #[serde(default)]
    pub modified: Vec<String>,
}

#[derive(Debug, Deserialize)]
pub struct PushCommitAuthor {
    pub name: String,
    #[serde(default)]
    pub username: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct PullRequestWebhookEvent {
    pub action: String,
    pub number: u64,
    pub pull_request: WebhookPullRequest,
    pub repository: WebhookRepo,
    pub sender: WebhookUser,
}

#[derive(Debug, Deserialize)]
pub struct PullRequestReviewCommentEvent {
    pub action: String,
    pub comment: WebhookReviewComment,
    pub pull_request: WebhookPullRequest,
    pub repository: WebhookRepo,
    pub sender: WebhookUser,
}

#[derive(Debug, Deserialize)]
pub struct WebhookReviewComment {
    pub id: u64,
    pub body: String,
    pub html_url: String,
    pub diff_hunk: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct WebhookPullRequest {
    pub number: Option<u64>,
    pub title: String,
    pub html_url: String,
    #[serde(default)]
    pub merged: Option<bool>,
    #[serde(default)]
    pub draft: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub struct IssuesWebhookEvent {
    pub action: String,
    pub issue: WebhookIssue,
    pub repository: WebhookRepo,
    pub sender: WebhookUser,
}

#[derive(Debug, Deserialize)]
pub struct WebhookIssue {
    pub number: u64,
    pub title: String,
    pub html_url: String,
    pub state_reason: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct WebhookRepo {
    pub full_name: String,
    pub html_url: String,
}

#[derive(Debug, Deserialize)]
pub struct WebhookUser {
    pub login: String,
    pub html_url: String,
}

#[derive(Debug, Deserialize)]
pub struct WebhookPusher {
    pub name: String,
}

pub fn format_workflow_run(
    event: &WorkflowRunEvent,
    cache: &Option<Arc<InMemoryCache>>,
    guild_id: Option<Id<GuildMarker>>,
) -> String {
    let run = &event.workflow_run;
    let repo = &event.repository;
    let short_sha = if run.head_sha.len() >= 7 {
        &run.head_sha[..7]
    } else {
        &run.head_sha
    };

    let (emoji_name, status_label) = match run.conclusion.as_deref() {
        Some("success") => ("ci_passed", "**Passed**"),
        Some("failure") => ("ci_failed", "**Failed**"),
        Some("cancelled") => ("ci_cancelled", "*Cancelled*"),
        Some("timed_out") => ("ci_warning", "**Timed Out**"),
        Some("neutral") => ("ci_warning", "*Neutral*"),
        _ => match run.status.as_str() {
            "in_progress" => ("ci_running", "*Running...*"),
            "queued" => ("ci_queued", "*Queued*"),
            _ => ("ci_warning", run.status.as_str()),
        },
    };

    let icon = resolve_emoji(cache, guild_id, emoji_name);

    let actor_name = run
        .actor
        .as_ref()
        .map(|a| format!("[@{}]({})", a.login, a.html_url))
        .unwrap_or_else(|| format!("`@{}`", event.sender.login));

    format!(
        "{icon} **CI Build: [{}]({}) • [{}]({})**\n\
        -# status: {status_label} • branch `{}` @ `{short_sha}` by {actor_name}",
        repo.full_name, repo.html_url, run.name, run.html_url, run.head_branch,
    )
}

pub fn format_push_event(
    event: &PushEvent,
    cache: &Option<Arc<InMemoryCache>>,
    guild_id: Option<Id<GuildMarker>>,
) -> Option<String> {
    if event.commits.is_empty() {
        return None;
    }

    let repo = &event.repository;
    let branch = event.git_ref.trim_start_matches("refs/heads/");
    let commit_count = event.commits.len();
    let commit_emoji = resolve_emoji(cache, guild_id, "commit");

    let mut lines = Vec::new();
    lines.push(format!(
        "{commit_emoji} **[{}]({}) • {} new commit(s) to `{branch}`**",
        repo.full_name, repo.html_url, commit_count
    ));

    for commit in event.commits.iter().take(4) {
        let short_sha = if commit.id.len() >= 7 {
            &commit.id[..7]
        } else {
            &commit.id
        };
        let headline = commit.message.lines().next().unwrap_or("No commit message");
        let author = commit
            .author
            .username
            .as_ref()
            .map(|u| format!("@{u}"))
            .unwrap_or_else(|| commit.author.name.clone());

        let total_changes = commit.added.len() + commit.removed.len() + commit.modified.len();
        lines.push(format!(
            "-# [`{short_sha}`]({}) {headline} — `{author}` ({} files)",
            commit.url, total_changes
        ));
    }

    if commit_count > 4 {
        lines.push(format!("-# *...and {} more commit(s)*", commit_count - 4));
    }

    Some(lines.join("\n"))
}

pub fn format_pr_event(
    event: &PullRequestWebhookEvent,
    cache: &Option<Arc<InMemoryCache>>,
    guild_id: Option<Id<GuildMarker>>,
) -> String {
    let pr = &event.pull_request;
    let repo = &event.repository;
    let action = &event.action;
    let is_merged = pr.merged.unwrap_or(false);
    let is_draft = pr.draft.unwrap_or(false);

    let (emoji_name, action_label) = if is_merged && action == "closed" {
        ("pull_merged", "merged")
    } else if is_draft {
        ("pull_draft", "opened draft")
    } else {
        match action.as_str() {
            "opened" => ("pull_open", "opened"),
            "closed" => ("pull_closed", "closed"),
            "reopened" => ("pull_open", "reopened"),
            other => ("pull_open", other),
        }
    };

    let icon = resolve_emoji(cache, guild_id, emoji_name);

    format!(
        "{icon} **[{}]({}) • Pull Request [#{}]({}):** {}\n\
        -# {action_label} by [@{}]({})",
        repo.full_name,
        repo.html_url,
        event.number,
        pr.html_url,
        pr.title,
        event.sender.login,
        event.sender.html_url,
    )
}

pub fn format_review_comment_event(
    event: &PullRequestReviewCommentEvent,
    cache: &Option<Arc<InMemoryCache>>,
    guild_id: Option<Id<GuildMarker>>,
) -> String {
    let pr = &event.pull_request;
    let comment = &event.comment;
    let pr_num = pr.number.unwrap_or(0);
    let is_merged = pr.merged.unwrap_or(false);
    let is_draft = pr.draft.unwrap_or(false);

    let emoji_name = if is_merged {
        "pull_merged"
    } else if is_draft {
        "pull_draft"
    } else {
        "pull_open"
    };
    let icon = resolve_emoji(cache, guild_id, emoji_name);

    let sender = &event.sender;
    let mut out = format!(
        "**[@{}]({}) left a review comment on [PR #{pr_num}]({}):**\n",
        sender.login, sender.html_url, pr.html_url
    );

    if let Some(ref hunk) = comment.diff_hunk {
        if !hunk.trim().is_empty() {
            let trimmed = if hunk.len() > 600 {
                format!("{}...\n# Truncated diff", &hunk[..600])
            } else {
                hunk.clone()
            };
            out.push_str(&format!("```diff\n{trimmed}\n```\n"));
        }
    }

    if !comment.body.trim().is_empty() {
        out.push_str(&format!("{}\n", comment.body.trim()));
    }

    out.push_str(&format!("-# {icon} PR #{pr_num}: {}", pr.title));

    out
}

pub fn format_issue_event(
    event: &IssuesWebhookEvent,
    cache: &Option<Arc<InMemoryCache>>,
    guild_id: Option<Id<GuildMarker>>,
) -> String {
    let issue = &event.issue;
    let repo = &event.repository;
    let action = &event.action;

    let (emoji_name, action_label) = match action.as_str() {
        "opened" => ("issue_open", "opened"),
        "closed" => {
            if issue.state_reason.as_deref() == Some("not_planned") {
                ("issue_closed_unplanned", "closed as not planned")
            } else {
                ("issue_closed_completed", "closed as completed")
            }
        }
        "reopened" => ("issue_open", "reopened"),
        other => ("issue_open", other),
    };

    let icon = resolve_emoji(cache, guild_id, emoji_name);

    format!(
        "{icon} **[{}]({}) • Issue [#{}]({}):** {}\n\
        -# {action_label} by [@{}]({})",
        repo.full_name,
        repo.html_url,
        issue.number,
        issue.html_url,
        issue.title,
        event.sender.login,
        event.sender.html_url,
    )
}

/// Configuration options for the GitHub Webhook HTTP listener.
pub struct WebhookServerOptions<F1, F2, F3, F4> {
    pub port: u16,
    pub http: Arc<Client>,
    pub cache: Option<Arc<InMemoryCache>>,
    pub guild_id: Option<Id<GuildMarker>>,
    pub webhook_secret: Option<String>,
    pub get_ci_channel: F1,
    pub get_commits_channel: F2,
    pub get_prs_channel: F3,
    pub get_issues_channel: F4,
    pub shutdown_token: CancellationToken,
}

/// Background HTTP server listening for GitHub webhook event payloads.
pub async fn start_webhook_server<F1, F2, F3, F4>(
    opts: WebhookServerOptions<F1, F2, F3, F4>,
) -> Result<()>
where
    F1: Fn() -> Option<Id<ChannelMarker>> + Send + Sync + 'static,
    F2: Fn() -> Option<Id<ChannelMarker>> + Send + Sync + 'static,
    F3: Fn() -> Option<Id<ChannelMarker>> + Send + Sync + 'static,
    F4: Fn() -> Option<Id<ChannelMarker>> + Send + Sync + 'static,
{
    let port = opts.port;
    let addr = SocketAddr::from(([0, 0, 0, 0], port));
    let listener = TcpListener::bind(addr).await.map_err(|e| {
        BotError::Custom(format!(
            "Failed to bind GitHub Webhook listener on {port}: {e}"
        ))
    })?;

    tracing::info!(
        port,
        "GitHub Webhook server listening on http://0.0.0.0:{port}"
    );

    let http = opts.http;
    let cache = opts.cache;
    let guild_id = opts.guild_id;
    let webhook_secret = opts.webhook_secret;
    let get_ci_channel = opts.get_ci_channel;
    let get_commits_channel = opts.get_commits_channel;
    let get_prs_channel = opts.get_prs_channel;
    let get_issues_channel = opts.get_issues_channel;
    let shutdown_token = opts.shutdown_token;

    loop {
        tokio::select! {
            _ = shutdown_token.cancelled() => {
                tracing::info!("GitHub Webhook server shutting down");
                break;
            }
            accept_result = listener.accept() => {
                let (mut socket, peer_addr) = match accept_result {
                    Ok(res) => res,
                    Err(e) => {
                        tracing::warn!(error = ?e, "Webhook accept error");
                        continue;
                    }
                };

                let http = Arc::clone(&http);
                let cache_clone = cache.clone();
                let secret_clone = webhook_secret.clone();
                let ci_channel = get_ci_channel();
                let commits_channel = get_commits_channel();
                let prs_channel = get_prs_channel();
                let issues_channel = get_issues_channel();

                tokio::spawn(async move {
                    let mut buf = Vec::with_capacity(65536);
                    let mut temp = [0u8; 8192];
                    let mut header_end = None;
                    let mut content_length = None;

                    // Read complete HTTP request up to Content-Length
                    while buf.len() < 2 * 1024 * 1024 {
                        let n = match socket.read(&mut temp).await {
                            Ok(0) => break,
                            Ok(n) => n,
                            Err(_) => break,
                        };
                        buf.extend_from_slice(&temp[..n]);

                        if header_end.is_none() {
                            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                                header_end = Some(pos + 4);
                                let header_str = String::from_utf8_lossy(&buf[..pos]);
                                if let Some(cl) = header_str.lines().find_map(|l| {
                                    let (k, v) = l.split_once(':')?;
                                    if k.trim().eq_ignore_ascii_case("content-length") {
                                        v.trim().parse::<usize>().ok()
                                    } else {
                                        None
                                    }
                                }) {
                                    content_length = Some(cl);
                                }
                            }
                        }

                        if let (Some(h_end), Some(cl)) = (header_end, content_length) {
                            if buf.len() >= h_end + cl {
                                break;
                            }
                        }

                        // Requests without a body (health checks, browsers) are
                        // complete once the headers are in. Don't wait for the
                        // peer to close the socket, or probes will time out.
                        if header_end.is_some() && content_length.is_none() {
                            break;
                        }
                    }

                    let (headers, body_bytes, body) = if let Some(h_end) = header_end {
                        let h = String::from_utf8_lossy(&buf[..h_end - 4]).to_string();
                        let body_end = content_length
                            .map(|cl| (h_end + cl).min(buf.len()))
                            .unwrap_or(buf.len());
                        let raw = buf[h_end..body_end].to_vec();
                        let b = String::from_utf8_lossy(&raw).to_string();
                        (h, raw, b)
                    } else {
                        (String::new(), Vec::new(), String::new())
                    };

                    // Respond immediately to health checks and other non-webhook
                    // requests instead of trying to verify them as GitHub payloads.
                    let method = headers
                        .lines()
                        .next()
                        .and_then(|line| line.split_whitespace().next())
                        .unwrap_or_default();
                    if !method.eq_ignore_ascii_case("POST") {
                        tracing::debug!(peer = %peer_addr, method, "HTTP probe");
                        let response = "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 2\r\nConnection: close\r\n\r\nOK";
                        let _ = socket.write_all(response.as_bytes()).await;
                        return;
                    }

                    let event_type = headers
                        .lines()
                        .find(|l| l.to_ascii_lowercase().starts_with("x-github-event:"))
                        .and_then(|l| l.split_once(':').map(|(_, v)| v.trim().to_ascii_lowercase()))
                        .unwrap_or_default();

                    if let Some(ref secret) = secret_clone {
                        let signature = headers.lines().find_map(|l| {
                            let (k, v) = l.split_once(':')?;
                            if k.trim().eq_ignore_ascii_case("x-hub-signature-256") {
                                Some(v.trim().to_string())
                            } else {
                                None
                            }
                        });
                        let valid = signature
                            .as_deref()
                            .is_some_and(|s| verify_github_signature(secret, &body_bytes, s));
                        if !valid {
                            tracing::warn!(peer = %peer_addr, "Rejected webhook with missing/invalid signature");
                            let response = "HTTP/1.1 401 Unauthorized\r\nContent-Length: 12\r\nConnection: close\r\n\r\nUnauthorized";
                            let _ = socket.write_all(response.as_bytes()).await;
                            return;
                        }
                    }

                    tracing::info!(peer = %peer_addr, event_type, "Received GitHub webhook");

                    match event_type.as_str() {
                        "workflow_run" => {
                            match serde_json::from_str::<WorkflowRunEvent>(&body) {
                                Ok(event) => {
                                    if let Some(target_ch) = ci_channel {
                                        let msg = format_workflow_run(&event, &cache_clone, guild_id);
                                        let _ = http
                                            .create_message(target_ch)
                                            .flags(MessageFlags::SUPPRESS_EMBEDS)
                                            .content(&msg)
                                            .await;
                                    }
                                }
                                Err(e) => {
                                    tracing::warn!(error = ?e, "Failed to parse workflow_run payload");
                                }
                            }
                        }
                        "push" => {
                            match serde_json::from_str::<PushEvent>(&body) {
                                Ok(event) => {
                                    if let Some(target_ch) = commits_channel {
                                        if let Some(msg) = format_push_event(&event, &cache_clone, guild_id) {
                                            let _ = http
                                                .create_message(target_ch)
                                                .flags(MessageFlags::SUPPRESS_EMBEDS)
                                                .content(&msg)
                                                .await;
                                        }
                                    }
                                }
                                Err(e) => {
                                    tracing::warn!(error = ?e, "Failed to parse push payload");
                                }
                            }
                        }
                        "pull_request" => {
                            match serde_json::from_str::<PullRequestWebhookEvent>(&body) {
                                Ok(event) => {
                                    if let Some(target_ch) = prs_channel {
                                        let msg = format_pr_event(&event, &cache_clone, guild_id);
                                        let _ = http
                                            .create_message(target_ch)
                                            .flags(MessageFlags::SUPPRESS_EMBEDS)
                                            .content(&msg)
                                            .await;
                                    }
                                }
                                Err(e) => {
                                    tracing::warn!(error = ?e, "Failed to parse pull_request payload");
                                }
                            }
                        }
                        "pull_request_review_comment" => {
                            match serde_json::from_str::<PullRequestReviewCommentEvent>(&body) {
                                Ok(event) => {
                                    if let Some(target_ch) = prs_channel {
                                        let msg = format_review_comment_event(&event, &cache_clone, guild_id);
                                        let _ = http
                                            .create_message(target_ch)
                                            .flags(MessageFlags::SUPPRESS_EMBEDS)
                                            .content(&msg)
                                            .await;
                                    }
                                }
                                Err(e) => {
                                    tracing::warn!(error = ?e, "Failed to parse pull_request_review_comment payload");
                                }
                            }
                        }
                        "issues" => {
                            match serde_json::from_str::<IssuesWebhookEvent>(&body) {
                                Ok(event) => {
                                    if let Some(target_ch) = issues_channel {
                                        let msg = format_issue_event(&event, &cache_clone, guild_id);
                                        let _ = http
                                            .create_message(target_ch)
                                            .flags(MessageFlags::SUPPRESS_EMBEDS)
                                            .content(&msg)
                                            .await;
                                    }
                                }
                                Err(e) => {
                                    tracing::warn!(error = ?e, "Failed to parse issues payload");
                                }
                            }
                        }
                        "ping" => {
                            tracing::info!("GitHub webhook ping received successfully");
                        }
                        _ => {}
                    }

                    let response = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nOK";
                    let _ = socket.write_all(response.as_bytes()).await;
                });
            }
        }
    }

    Ok(())
}

/// Verify a GitHub `X-Hub-Signature-256` header (`sha256=<hex>`) against the
/// raw request body. The comparison is constant-time via [`Hmac::verify_slice`].
pub fn verify_github_signature(secret: &str, body: &[u8], signature_header: &str) -> bool {
    let hex = signature_header.strip_prefix("sha256=").unwrap_or("");
    let expected = match decode_hex(hex) {
        Some(bytes) if bytes.len() == 32 => bytes,
        _ => return false,
    };
    let mut mac = match HmacSha256::new_from_slice(secret.as_bytes()) {
        Ok(mac) => mac,
        Err(_) => return false,
    };
    mac.update(body);
    mac.verify_slice(&expected).is_ok()
}

fn decode_hex(hex: &str) -> Option<Vec<u8>> {
    if hex.len() % 2 != 0 {
        return None;
    }
    let digits = hex.as_bytes();
    let mut out = Vec::with_capacity(digits.len() / 2);
    let mut i = 0;
    while i < digits.len() {
        out.push(hex_val(digits[i])? << 4 | hex_val(digits[i + 1])?);
        i += 2;
    }
    Some(out)
}

fn hex_val(digit: u8) -> Option<u8> {
    match digit {
        b'0'..=b'9' => Some(digit - b'0'),
        b'a'..=b'f' => Some(digit - b'a' + 10),
        b'A'..=b'F' => Some(digit - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sign(secret: &str, body: &[u8]) -> String {
        let mut mac =
            HmacSha256::new_from_slice(secret.as_bytes()).expect("HMAC accepts any key length");
        mac.update(body);
        let bytes = mac.finalize().into_bytes();
        let mut header = String::from("sha256=");
        for b in bytes {
            header.push_str(&format!("{b:02x}"));
        }
        header
    }

    #[test]
    fn test_verify_rfc4231_vector() {
        // RFC 4231 Test Case 1 for HMAC-SHA-256 (key = 0x0b x 20, data = "Hi There").
        let secret = "\x0b".repeat(20);
        let header = "sha256=b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7";
        assert!(verify_github_signature(&secret, b"Hi There", header));
    }

    #[test]
    fn test_verify_roundtrip_and_rejections() {
        let secret = "correct-secret";
        let body = br#"{"zen":"Keep it logically awesome."}"#;
        let header = sign(secret, body);
        assert!(verify_github_signature(secret, body, &header));
        assert!(!verify_github_signature("wrong-secret", body, &header));
        assert!(!verify_github_signature(secret, b"tampered", &header));
        assert!(!verify_github_signature(
            secret,
            body,
            "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7"
        ));
        assert!(!verify_github_signature(secret, body, "sha256=zzzz"));
        assert!(!verify_github_signature(secret, body, ""));
    }
}
