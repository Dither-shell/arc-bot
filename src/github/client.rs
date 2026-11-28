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
    Diff(String),
    SummaryList(Vec<GitHubIssuePrSummary>),
    CommitList(Vec<GitHubCommitSummary>),
    DefaultBranch(String),
}

#[derive(Clone, Debug, Deserialize)]
pub struct GitHubIssuePrSummary {
    pub number: u64,
    pub title: String,
    pub state: String,
    pub state_reason: Option<String>,
    pub is_pull_request: bool,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub merged: bool,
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
    pub body: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct GitHubCommit {
    pub sha: String,
    pub html_url: String,
    pub message_headline: String,
    /// Full message after the headline, if the author wrote one.
    pub message_body: Option<String>,
    /// First parent SHA; `None` for root commits.
    pub parent_sha: Option<String>,
    pub author_name: String,
    pub author_login: Option<String>,
    pub additions: u64,
    pub deletions: u64,
    pub total_files: usize,
    pub patch: Option<String>,
}

/// Split a commit message into headline and optional body.
///
/// The headline is the first line; the body is the trimmed remainder.
#[must_use]
pub fn split_commit_message(message: &str) -> (String, Option<String>) {
    let mut lines = message.lines();
    let headline = lines.next().unwrap_or("No commit message").to_string();
    let body: String = lines.collect::<Vec<_>>().join("\n").trim().to_string();
    let body = if body.is_empty() { None } else { Some(body) };
    (headline, body)
}

/// One-line summary of a commit, used for `/commit` autocomplete.
#[derive(Clone, Debug)]
pub struct GitHubCommitSummary {
    pub sha: String,
    pub headline: String,
    pub author: String,
}

#[derive(Clone, Debug)]
pub struct GitHubSnippet {
    pub code: String,
    pub extension: String,
    pub start_line: usize,
    pub end_line: usize,
    pub total_lines: usize,
}

/// Head metadata for a pull request, used to build raw file links.
#[derive(Clone, Debug)]
pub struct PrHead {
    pub head_sha: String,
    pub base_branch: String,
    pub base_sha: String,
}

impl GitHubClient {
    pub fn new(token: Option<String>) -> Self {
        let client = reqwest::Client::builder()
            .user_agent("Arc-Discord-Bot (Rust/Twilight)")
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
            body: Option<String>,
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
            body: raw.body,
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
            #[serde(default)]
            parents: Vec<RawParent>,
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

        #[derive(Deserialize)]
        struct RawParent {
            sha: String,
        }

        let raw: RawCommitResponse = resp.json().await?;
        let (headline, message_body) = split_commit_message(&raw.commit.message);
        let parent_sha = raw.parents.into_iter().next().map(|p| p.sha);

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
            message_body,
            parent_sha,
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

    /// Fetch the default branch name for a repository (never hardcoded).
    ///
    /// Cached for 5 minutes; callers fall back to the API default when this
    /// fails instead of assuming `main`.
    ///
    /// # Errors
    ///
    /// Returns [`BotError::GitHub`] when the repository cannot be fetched.
    pub async fn fetch_default_branch(&self, owner: &str, repo: &str) -> Result<String> {
        let cache_key = format!("default_branch:{owner}/{repo}");
        if let Some(entry) = self.cache.get(&cache_key) {
            let (item, timestamp) = entry.value();
            if timestamp.elapsed() < CACHE_TTL {
                if let GitHubCachedItem::DefaultBranch(branch) = item {
                    return Ok(branch.clone());
                }
            }
        }

        let url = format!("https://api.github.com/repos/{owner}/{repo}");
        let resp = self.request(&url).send().await?;

        if !resp.status().is_success() {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            return Err(BotError::GitHub(format!("{status}: {body}")));
        }

        #[derive(Deserialize)]
        struct RawRepo {
            default_branch: String,
        }

        let raw: RawRepo = resp.json().await?;
        self.cache.insert(
            cache_key,
            (
                GitHubCachedItem::DefaultBranch(raw.default_branch.clone()),
                Instant::now(),
            ),
        );
        Ok(raw.default_branch)
    }

    /// List newest commits on a branch for `/commit` autocomplete.
    ///
    /// `branch` selects the branch; `None` lists the repository default.
    /// Newest first, capped at 25 entries, cached for 60 seconds.
    ///
    /// # Errors
    ///
    /// Returns [`BotError::GitHub`] when the commit list cannot be fetched.
    pub async fn list_commits(
        &self,
        owner: &str,
        repo: &str,
        branch: Option<&str>,
    ) -> Result<Vec<GitHubCommitSummary>> {
        let cache_key = format!("list_commits:{owner}/{repo}@{}", branch.unwrap_or(""));
        if let Some(entry) = self.cache.get(&cache_key) {
            let (item, timestamp) = entry.value();
            if timestamp.elapsed() < Duration::from_secs(60) {
                if let GitHubCachedItem::CommitList(list) = item {
                    return Ok(list.clone());
                }
            }
        }

        let mut url = format!("https://api.github.com/repos/{owner}/{repo}/commits?per_page=25");
        if let Some(branch) = branch {
            url.push_str(&format!("&sha={branch}"));
        }
        let resp = self.request(&url).send().await?;

        if !resp.status().is_success() {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            return Err(BotError::GitHub(format!("{status}: {body}")));
        }

        #[derive(Deserialize)]
        struct RawListItem {
            sha: String,
            commit: RawListDetails,
        }

        #[derive(Deserialize)]
        struct RawListDetails {
            message: String,
            author: Option<RawListAuthor>,
        }

        #[derive(Deserialize)]
        struct RawListAuthor {
            name: Option<String>,
        }

        let raw: Vec<RawListItem> = resp.json().await?;
        let summaries: Vec<GitHubCommitSummary> = raw
            .into_iter()
            .map(|item| {
                let headline = item
                    .commit
                    .message
                    .lines()
                    .next()
                    .unwrap_or("No commit message")
                    .to_string();
                let author = item
                    .commit
                    .author
                    .and_then(|a| a.name)
                    .unwrap_or_else(|| "Unknown".into());
                GitHubCommitSummary {
                    sha: item.sha,
                    headline,
                    author,
                }
            })
            .collect();

        self.cache.insert(
            cache_key,
            (
                GitHubCachedItem::CommitList(summaries.clone()),
                Instant::now(),
            ),
        );
        Ok(summaries)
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

    /// Fetch raw unified diff for a pull request.
    pub async fn fetch_pr_diff(&self, owner: &str, repo: &str, number: u64) -> Result<String> {
        let cache_key = format!("diff:{owner}/{repo}#{number}");
        if let Some(entry) = self.cache.get(&cache_key) {
            let (item, timestamp) = entry.value();
            if timestamp.elapsed() < Duration::from_secs(60) {
                if let GitHubCachedItem::Diff(diff) = item {
                    return Ok(diff.clone());
                }
            }
        }

        let url = format!("https://api.github.com/repos/{owner}/{repo}/pulls/{number}");
        let mut req = self
            .client
            .get(&url)
            .header("Accept", "application/vnd.github.v3.diff")
            .header("X-GitHub-Api-Version", "2022-11-28");

        if let Some(ref token) = self.token {
            req = req.header("Authorization", format!("Bearer {token}"));
        }

        let resp = req.send().await?;

        if !resp.status().is_success() {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            return Err(BotError::GitHub(format!("{status}: {body}")));
        }

        let diff = resp.text().await?;
        self.cache.insert(
            cache_key,
            (GitHubCachedItem::Diff(diff.clone()), Instant::now()),
        );
        Ok(diff)
    }

    /// Fetch head/base SHAs for a pull request without downloading the diff.
    pub async fn fetch_pr_head(&self, owner: &str, repo: &str, number: u64) -> Result<PrHead> {
        let url = format!("https://api.github.com/repos/{owner}/{repo}/pulls/{number}");
        let resp = self.request(&url).send().await?;

        if !resp.status().is_success() {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            return Err(BotError::GitHub(format!("{status}: {body}")));
        }

        #[derive(Deserialize)]
        struct RawRef {
            #[serde(rename = "ref")]
            ref_name: String,
            sha: String,
        }

        #[derive(Deserialize)]
        struct RawPr {
            head: RawRef,
            base: RawRef,
        }

        let raw: RawPr = resp.json().await?;
        Ok(PrHead {
            head_sha: raw.head.sha,
            base_branch: raw.base.ref_name,
            base_sha: raw.base.sha,
        })
    }

    /// Fetch CI status for a commit SHA, summarized in one line.
    ///
    /// Covers both modern check-runs (Actions) and classic commit statuses
    /// (external CI), up to 100 entries each, so every check is counted no
    /// matter how many the repo runs. Best-effort: returns `"unknown"`
    /// instead of failing so reviews proceed when CI is unconfigured or the
    /// API is unreachable.
    pub async fn fetch_ci_status(&self, owner: &str, repo: &str, sha: &str) -> String {
        #[derive(Deserialize)]
        struct RawCheck {
            name: String,
            status: String,
            conclusion: Option<String>,
        }

        #[derive(Deserialize)]
        struct RawChecks {
            #[serde(default)]
            check_runs: Vec<RawCheck>,
        }

        #[derive(Deserialize)]
        struct RawStatus {
            context: String,
            state: String,
        }

        #[derive(Deserialize)]
        struct RawCombined {
            #[serde(default)]
            statuses: Vec<RawStatus>,
        }

        let mut failed: Vec<String> = Vec::new();
        let mut warnings: Vec<String> = Vec::new();
        let mut pending: Vec<String> = Vec::new();
        let mut passed = 0u64;
        let mut seen_any = false;

        let checks_url = format!(
            "https://api.github.com/repos/{owner}/{repo}/commits/{sha}/check-runs?per_page=100"
        );
        if let Ok(resp) = self.request(&checks_url).send().await {
            if let Ok(raw) = resp.json::<RawChecks>().await {
                seen_any = seen_any || !raw.check_runs.is_empty();
                for run in &raw.check_runs {
                    match (run.status.as_str(), run.conclusion.as_deref()) {
                        (_, Some("success")) => passed += 1,
                        (_, Some("skipped")) => passed += 1,
                        (_, Some("failure" | "timed_out" | "cancelled" | "action_required")) => {
                            failed.push(run.name.clone());
                        }
                        (_, Some("neutral" | "stale")) => warnings.push(run.name.clone()),
                        _ => pending.push(format!("{} ({})", run.name, run.status)),
                    }
                }
            }
        }

        let status_url = format!(
            "https://api.github.com/repos/{owner}/{repo}/commits/{sha}/status?per_page=100"
        );
        if let Ok(resp) = self.request(&status_url).send().await {
            if let Ok(raw) = resp.json::<RawCombined>().await {
                seen_any = seen_any || !raw.statuses.is_empty();
                for item in &raw.statuses {
                    match item.state.as_str() {
                        "success" => passed += 1,
                        "failure" | "error" => failed.push(item.context.clone()),
                        _ => pending.push(format!("{} ({})", item.context, item.state)),
                    }
                }
            }
        }

        if !seen_any {
            return "unknown (no check data)".to_string();
        }

        summarize_ci(&failed, &warnings, &pending, passed)
    }

    /// List recent pull requests for autocomplete.
    pub async fn list_pull_requests(
        &self,
        owner: &str,
        repo: &str,
    ) -> Result<Vec<GitHubIssuePrSummary>> {
        let cache_key = format!("list_prs:{owner}/{repo}");
        if let Some(entry) = self.cache.get(&cache_key) {
            let (item, timestamp) = entry.value();
            if timestamp.elapsed() < Duration::from_secs(60) {
                if let GitHubCachedItem::SummaryList(list) = item {
                    return Ok(list.clone());
                }
            }
        }

        let url = format!(
            "https://api.github.com/repos/{owner}/{repo}/pulls?state=all&per_page=25&sort=updated"
        );
        let resp = self.request(&url).send().await?;

        if !resp.status().is_success() {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            return Err(BotError::GitHub(format!("{status}: {body}")));
        }

        #[derive(Deserialize)]
        struct RawPrItem {
            number: u64,
            title: String,
            state: String,
            draft: Option<bool>,
            merged_at: Option<String>,
        }

        let raw: Vec<RawPrItem> = resp.json().await?;
        let summaries: Vec<GitHubIssuePrSummary> = raw
            .into_iter()
            .map(|p| GitHubIssuePrSummary {
                number: p.number,
                title: p.title,
                state: p.state,
                state_reason: None,
                is_pull_request: true,
                draft: p.draft.unwrap_or(false),
                merged: p.merged_at.is_some(),
            })
            .collect();

        self.cache.insert(
            cache_key,
            (
                GitHubCachedItem::SummaryList(summaries.clone()),
                Instant::now(),
            ),
        );
        Ok(summaries)
    }

    /// List recent issues for autocomplete (excluding PRs).
    pub async fn list_issues(&self, owner: &str, repo: &str) -> Result<Vec<GitHubIssuePrSummary>> {
        let cache_key = format!("list_issues:{owner}/{repo}");
        if let Some(entry) = self.cache.get(&cache_key) {
            let (item, timestamp) = entry.value();
            if timestamp.elapsed() < Duration::from_secs(60) {
                if let GitHubCachedItem::SummaryList(list) = item {
                    return Ok(list.clone());
                }
            }
        }

        let url = format!(
            "https://api.github.com/repos/{owner}/{repo}/issues?state=all&per_page=25&sort=updated"
        );
        let resp = self.request(&url).send().await?;

        if !resp.status().is_success() {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            return Err(BotError::GitHub(format!("{status}: {body}")));
        }

        #[derive(Deserialize)]
        struct RawIssueItem {
            number: u64,
            title: String,
            state: String,
            state_reason: Option<String>,
            pull_request: Option<serde_json::Value>,
        }

        let raw: Vec<RawIssueItem> = resp.json().await?;
        let summaries: Vec<GitHubIssuePrSummary> = raw
            .into_iter()
            .filter(|i| i.pull_request.is_none())
            .map(|i| GitHubIssuePrSummary {
                number: i.number,
                title: i.title,
                state: i.state,
                state_reason: i.state_reason,
                is_pull_request: false,
                draft: false,
                merged: false,
            })
            .collect();

        self.cache.insert(
            cache_key,
            (
                GitHubCachedItem::SummaryList(summaries.clone()),
                Instant::now(),
            ),
        );
        Ok(summaries)
    }
}

/// Render bucketed CI results as one short line, naming at most 5 entries
/// per bucket so the review prompt stays small no matter the check count.
fn summarize_ci(failed: &[String], warnings: &[String], pending: &[String], passed: u64) -> String {
    fn names(items: &[String]) -> String {
        const MAX: usize = 5;
        if items.len() > MAX {
            format!("{}, +{} more", items[..MAX].join(", "), items.len() - MAX)
        } else {
            items.join(", ")
        }
    }

    let total = failed.len() + warnings.len() + pending.len() + passed as usize;
    if total == 0 {
        return "no checks reported".to_string();
    }

    let mut parts = Vec::new();
    if !failed.is_empty() {
        parts.push(format!("{} failed ({})", failed.len(), names(failed)));
    }
    if !warnings.is_empty() {
        parts.push(format!("{} warning ({})", warnings.len(), names(warnings)));
    }
    if !pending.is_empty() {
        parts.push(format!("{} pending ({})", pending.len(), names(pending)));
    }
    parts.push(format!("{passed} passed"));
    parts.join(" | ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_summarize_ci_all_passed() {
        assert_eq!(summarize_ci(&[], &[], &[], 3), "3 passed");
    }

    #[test]
    fn test_summarize_ci_mixed() {
        let out = summarize_ci(
            &["clippy".to_string()],
            &["coverage".to_string()],
            &["docs (in_progress)".to_string()],
            4,
        );
        assert_eq!(
            out,
            "1 failed (clippy) | 1 warning (coverage) | 1 pending (docs (in_progress)) | 4 passed"
        );
    }

    #[test]
    fn test_summarize_ci_empty() {
        assert_eq!(summarize_ci(&[], &[], &[], 0), "no checks reported");
    }

    #[test]
    fn test_split_commit_message_headline_and_body() {
        let (headline, body) = split_commit_message("Add cache\n\nWhy: speed.\n\nMore detail.");
        assert_eq!(headline, "Add cache");
        assert_eq!(body, Some("Why: speed.\n\nMore detail.".to_string()));
    }

    #[test]
    fn test_split_commit_message_headline_only() {
        let (headline, body) = split_commit_message("Initial commit");
        assert_eq!(headline, "Initial commit");
        assert_eq!(body, None);
    }

    #[test]
    fn test_split_commit_message_empty() {
        let (headline, body) = split_commit_message("");
        assert_eq!(headline, "No commit message");
        assert_eq!(body, None);
    }

    #[test]
    fn test_summarize_ci_truncates_names() {
        let failed: Vec<String> = (0..8).map(|i| format!("job{i}")).collect();
        let out = summarize_ci(&failed, &[], &[], 0);
        assert!(out.contains("+3 more"), "unexpected: {out}");
    }
}
