//! Lightweight async GitHub REST API client with caching and token support.

use dashmap::DashMap;
use serde::Deserialize;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use crate::error::{BotError, Result};

const CACHE_TTL: Duration = Duration::from_secs(300); // 5 minutes cache

#[derive(Clone)]
pub struct GitHubClient {
    client: reqwest::Client,
    token: Option<String>,
    cache: Arc<DashMap<String, (GitHubCachedItem, Instant)>>,
}

#[derive(Clone, Debug)]
pub enum GitHubCachedItem {
    IssuePr(GitHubIssuePr),
    Commit(GitHubCommit),
    Snippet(GitHubSnippet),
}

#[derive(Clone, Debug, Deserialize)]
pub struct GitHubIssuePr {
    pub number: u64,
    pub title: String,
    pub html_url: String,
    pub state: String,
    pub state_reason: Option<String>,
    pub author_login: String,
    pub author_url: String,
    pub created_at: String,
    pub is_pull_request: bool,
    pub draft: bool,
    pub merged: bool,
    pub labels: Vec<String>,
    pub additions: Option<u64>,
    pub deletions: Option<u64>,
    pub changed_files: Option<u64>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct GitHubCommit {
    pub sha: String,
    pub html_url: String,
    pub message_headline: String,
    pub author_name: String,
    pub author_login: Option<String>,
    pub additions: u64,
    pub deletions: u64,
    pub total_files: usize,
    pub patch: Option<String>,
}

#[derive(Clone, Debug)]
pub struct GitHubSnippet {
    pub code: String,
    pub extension: String,
    pub start_line: usize,
    pub end_line: usize,
    pub total_lines: usize,
}

impl GitHubClient {
    pub fn new(token: Option<String>) -> Self {
        let client = reqwest::Client::builder()
            .user_agent("Loftie-Discord-Bot (Rust/Twilight)")
            .build()
            .unwrap_or_default();

        Self {
            client,
            token,
            cache: Arc::new(DashMap::new()),
        }
    }

    /// Helper to attach authorization header if token is present.
    fn request(&self, url: &str) -> reqwest::RequestBuilder {
        let mut req = self
            .client
            .get(url)
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28");

        if let Some(ref token) = self.token {
            req = req.header("Authorization", format!("Bearer {token}"));
        }

        req
    }

    /// Fetch details for an issue or pull request.
    pub async fn fetch_issue_or_pr(
        &self,
        owner: &str,
        repo: &str,
        number: u64,
    ) -> Result<GitHubIssuePr> {
        let cache_key = format!("issue:{owner}/{repo}#{number}");
        if let Some(entry) = self.cache.get(&cache_key) {
            let (item, timestamp) = entry.value();
            if timestamp.elapsed() < CACHE_TTL {
                if let GitHubCachedItem::IssuePr(data) = item {
                    return Ok(data.clone());
                }
            }
        }

        let url = format!("https://api.github.com/repos/{owner}/{repo}/issues/{number}");
        let resp = self.request(&url).send().await?;

        if !resp.status().is_success() {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            return Err(BotError::GitHub(format!("{status}: {body}")));
        }

        #[derive(Deserialize)]
        struct RawIssue {
            number: u64,
            title: String,
            html_url: String,
            state: String,
            state_reason: Option<String>,
            user: Option<RawUser>,
            created_at: String,
            pull_request: Option<RawPrMarker>,
            labels: Option<Vec<RawLabel>>,
            draft: Option<bool>,
        }

        #[derive(Deserialize)]
        struct RawUser {
            login: String,
            html_url: String,
        }

        #[derive(Deserialize)]
        struct RawLabel {
            name: String,
        }

        #[derive(Deserialize)]
        struct RawPrMarker {
            merged_at: Option<String>,
        }

        let raw: RawIssue = resp.json().await?;
        let is_pull_request = raw.pull_request.is_some();
        let mut draft = raw.draft.unwrap_or(false);
        let mut merged = raw
            .pull_request
            .as_ref()
            .and_then(|pr| pr.merged_at.as_ref())
            .is_some();
        let mut additions = None;
        let mut deletions = None;
        let mut changed_files = None;

        // If it's a PR, query the pulls endpoint for detailed diff numbers and merged status
        if is_pull_request {
            let pr_url = format!("https://api.github.com/repos/{owner}/{repo}/pulls/{number}");
            if let Ok(pr_resp) = self.request(&pr_url).send().await {
                if pr_resp.status().is_success() {
                    #[derive(Deserialize)]
                    struct RawPrDetails {
                        draft: Option<bool>,
                        merged: Option<bool>,
                        additions: Option<u64>,
                        deletions: Option<u64>,
                        changed_files: Option<u64>,
                    }

                    if let Ok(pr_data) = pr_resp.json::<RawPrDetails>().await {
                        draft = pr_data.draft.unwrap_or(draft);
                        merged = pr_data.merged.unwrap_or(merged);
                        additions = pr_data.additions;
                        deletions = pr_data.deletions;
                        changed_files = pr_data.changed_files;
                    }
                }
            }
        }

        let result = GitHubIssuePr {
            number: raw.number,
            title: raw.title,
            html_url: raw.html_url,
            state: raw.state,
            state_reason: raw.state_reason,
            author_login: raw
                .user
                .as_ref()
                .map(|u| u.login.clone())
                .unwrap_or_else(|| "ghost".into()),
            author_url: raw
                .user
                .as_ref()
                .map(|u| u.html_url.clone())
                .unwrap_or_default(),
            created_at: raw.created_at,
            is_pull_request,
            draft,
            merged,
            labels: raw
                .labels
                .unwrap_or_default()
                .into_iter()
                .map(|l| l.name)
                .collect(),
            additions,
            deletions,
            changed_files,
        };

        self.cache.insert(
            cache_key,
            (GitHubCachedItem::IssuePr(result.clone()), Instant::now()),
        );

        Ok(result)
    }

    /// Fetch details for a commit SHA.
    pub async fn fetch_commit(&self, owner: &str, repo: &str, sha: &str) -> Result<GitHubCommit> {
        let cache_key = format!("commit:{owner}/{repo}@{sha}");
        if let Some(entry) = self.cache.get(&cache_key) {
            let (item, timestamp) = entry.value();
            if timestamp.elapsed() < CACHE_TTL {
                if let GitHubCachedItem::Commit(data) = item {
                    return Ok(data.clone());
                }
            }
        }

        let url = format!("https://api.github.com/repos/{owner}/{repo}/commits/{sha}");
        let resp = self.request(&url).send().await?;

        if !resp.status().is_success() {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            return Err(BotError::GitHub(format!("{status}: {body}")));
        }

        #[derive(Deserialize)]
        struct RawCommitResponse {
            sha: String,
            html_url: String,
            commit: RawCommitDetails,
            author: Option<RawCommitAuthor>,
            stats: Option<RawStats>,
            files: Option<Vec<RawCommitFile>>,
        }

        #[derive(Deserialize)]
        struct RawCommitFile {
            filename: Option<String>,
            patch: Option<String>,
        }

        #[derive(Deserialize)]
        struct RawCommitDetails {
            message: String,
            author: Option<RawCommitDetailsAuthor>,
        }

        #[derive(Deserialize)]
        struct RawCommitDetailsAuthor {
            name: Option<String>,
        }

        #[derive(Deserialize)]
        struct RawCommitAuthor {
            login: Option<String>,
        }

        #[derive(Deserialize)]
        struct RawStats {
            additions: Option<u64>,
            deletions: Option<u64>,
        }

        let raw: RawCommitResponse = resp.json().await?;
        let headline = raw
            .commit
            .message
            .lines()
            .next()
            .unwrap_or("No commit message")
            .to_string();

        let author_name = raw
            .commit
            .author
            .and_then(|a| a.name)
            .unwrap_or_else(|| "Unknown".into());

        let author_login = raw.author.and_then(|a| a.login);

        // Aggregate patches across changed files
        let patch = raw.files.as_ref().and_then(|files| {
            let patches: Vec<String> = files
                .iter()
                .filter_map(|f| {
                    let fn_name = f.filename.as_deref().unwrap_or("file");
                    f.patch
                        .as_ref()
                        .map(|p| format!("--- a/{fn_name}\n+++ b/{fn_name}\n{p}"))
                })
                .collect();
            if patches.is_empty() {
                None
            } else {
                Some(patches.join("\n\n"))
            }
        });

        let result = GitHubCommit {
            sha: raw.sha,
            html_url: raw.html_url,
            message_headline: headline,
            author_name,
            author_login,
            additions: raw.stats.as_ref().and_then(|s| s.additions).unwrap_or(0),
            deletions: raw.stats.as_ref().and_then(|s| s.deletions).unwrap_or(0),
            total_files: raw.files.as_ref().map(|f| f.len()).unwrap_or(0),
            patch,
        };

        self.cache.insert(
            cache_key,
            (GitHubCachedItem::Commit(result.clone()), Instant::now()),
        );

        Ok(result)
    }

    /// Fetch a raw source code snippet slice.
    pub async fn fetch_code_snippet(
        &self,
        owner: &str,
        repo: &str,
        revision: &str,
        path: &str,
        start_line: usize,
        end_line: usize,
    ) -> Result<GitHubSnippet> {
        let raw_url = format!("https://raw.githubusercontent.com/{owner}/{repo}/{revision}/{path}");
        let mut req = self.client.get(&raw_url);
        if let Some(ref token) = self.token {
            req = req.header("Authorization", format!("Bearer {token}"));
        }

        let resp = req.send().await?;
        if !resp.status().is_success() {
            let status = resp.status();
            return Err(BotError::GitHub(format!("Failed to fetch file: {status}")));
        }

        let full_text = resp.text().await?;
        let lines: Vec<&str> = full_text.lines().collect();
        let total_lines = lines.len();

        let start = start_line.max(1) - 1;
        let end = end_line.min(total_lines);

        let slice = if start < lines.len() {
            lines[start..end].join("\n")
        } else {
            String::new()
        };

        let extension = path.rsplit('.').next().unwrap_or("txt").to_string();

        Ok(GitHubSnippet {
            code: slice,
            extension,
            start_line,
            end_line: end,
            total_lines,
        })
    }
}
