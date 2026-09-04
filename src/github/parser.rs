//! Parsing logic for GitHub entity mentions, commit hashes, code links, and URLs.

use regex::Regex;
use std::sync::LazyLock;

static ISSUE_PR_URL_REGEX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"https://github\.com/([a-zA-Z0-9_.-]+)/([a-zA-Z0-9_.-]+)/(?:issues|pull)/(\d+)")
        .expect("Valid regex")
});

static CODE_BLOB_URL_REGEX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"https://github\.com/([a-zA-Z0-9_.-]+)/([a-zA-Z0-9_.-]+)/blob/([a-zA-Z0-9_.-]+)/([^#\s]+)#L(\d+)(?:-L(\d+))?")
        .expect("Valid regex")
});

static COMMIT_URL_REGEX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"https://github\.com/([a-zA-Z0-9_.-]+)/([a-zA-Z0-9_.-]+)/commit/([0-9a-fA-F]{7,40})",
    )
    .expect("Valid regex")
});

static EXPLICIT_MENTION_REGEX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:\b|^)([a-zA-Z0-9_.-]+)/([a-zA-Z0-9_.-]+)#(\d+)\b").expect("Valid regex")
});

static SHORT_REPO_MENTION_REGEX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:\b|^)([a-zA-Z0-9_.-]+)#(\d+)\b").expect("Valid regex"));

static BARE_NUMBER_REGEX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:^|\s)#(\d+)\b").expect("Valid regex"));

static EXPLICIT_COMMIT_MENTION_REGEX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:\b|^)([a-zA-Z0-9_.-]+)/([a-zA-Z0-9_.-]+)@([0-9a-fA-F]{7,40})\b")
        .expect("Valid regex")
});

static BARE_COMMIT_MENTION_REGEX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:^|\s)@([0-9a-fA-F]{7,40})\b").expect("Valid regex"));

/// A parsed GitHub reference target.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum GitHubTarget {
    /// Issue or Pull Request (`owner/repo#number`).
    IssueOrPr {
        owner: String,
        repo: String,
        number: u64,
    },
    /// Commit hash (`owner/repo@sha`).
    Commit {
        owner: String,
        repo: String,
        sha: String,
    },
    /// Code snippet slice (`owner/repo/blob/revision/path#Lstart-Lend`).
    CodeSnippet {
        owner: String,
        repo: String,
        revision: String,
        path: String,
        start_line: usize,
        end_line: usize,
    },
}

/// Parse all unique GitHub references from message content.
pub fn parse_message_entities(content: &str, default_repo: Option<&str>) -> Vec<GitHubTarget> {
    let mut targets = Vec::new();

    // 1. Issue / PR URLs
    for cap in ISSUE_PR_URL_REGEX.captures_iter(content) {
        if let (Some(owner), Some(repo), Some(num_str)) = (cap.get(1), cap.get(2), cap.get(3)) {
            if let Ok(number) = num_str.as_str().parse::<u64>() {
                targets.push(GitHubTarget::IssueOrPr {
                    owner: owner.as_str().to_string(),
                    repo: repo.as_str().to_string(),
                    number,
                });
            }
        }
    }

    // 2. Code Blob URLs with line ranges
    for cap in CODE_BLOB_URL_REGEX.captures_iter(content) {
        if let (Some(owner), Some(repo), Some(rev), Some(path), Some(start_str)) =
            (cap.get(1), cap.get(2), cap.get(3), cap.get(4), cap.get(5))
        {
            if let Ok(start_line) = start_str.as_str().parse::<usize>() {
                let end_line = cap
                    .get(6)
                    .and_then(|m| m.as_str().parse::<usize>().ok())
                    .unwrap_or(start_line);

                targets.push(GitHubTarget::CodeSnippet {
                    owner: owner.as_str().to_string(),
                    repo: repo.as_str().to_string(),
                    revision: rev.as_str().to_string(),
                    path: path.as_str().to_string(),
                    start_line,
                    end_line,
                });
            }
        }
    }

    // 3. Commit URLs
    for cap in COMMIT_URL_REGEX.captures_iter(content) {
        if let (Some(owner), Some(repo), Some(sha)) = (cap.get(1), cap.get(2), cap.get(3)) {
            targets.push(GitHubTarget::Commit {
                owner: owner.as_str().to_string(),
                repo: repo.as_str().to_string(),
                sha: sha.as_str().to_string(),
            });
        }
    }

    // 4. Explicit owner/repo#number mentions
    for cap in EXPLICIT_MENTION_REGEX.captures_iter(content) {
        if let (Some(owner), Some(repo), Some(num_str)) = (cap.get(1), cap.get(2), cap.get(3)) {
            if let Ok(number) = num_str.as_str().parse::<u64>() {
                targets.push(GitHubTarget::IssueOrPr {
                    owner: owner.as_str().to_string(),
                    repo: repo.as_str().to_string(),
                    number,
                });
            }
        }
    }

    // 5. Short repo#number (if default owner is known from default_repo)
    let default_owner = default_repo.and_then(|r| r.split_once('/').map(|(o, _)| o));
    let default_repo_name = default_repo.and_then(|r| r.split_once('/').map(|(_, r)| r));

    for cap in SHORT_REPO_MENTION_REGEX.captures_iter(content) {
        if let (Some(repo), Some(num_str)) = (cap.get(1), cap.get(2)) {
            // Avoid matching owner/repo#123 as repo#123 if matched earlier
            if let Some(def_owner) = default_owner {
                if let Ok(number) = num_str.as_str().parse::<u64>() {
                    targets.push(GitHubTarget::IssueOrPr {
                        owner: def_owner.to_string(),
                        repo: repo.as_str().to_string(),
                        number,
                    });
                }
            }
        }
    }

    // 6. Bare #number mentions (uses default_repo: "owner/repo")
    if let (Some(def_owner), Some(def_repo)) = (default_owner, default_repo_name) {
        for cap in BARE_NUMBER_REGEX.captures_iter(content) {
            if let Some(num_str) = cap.get(1) {
                if let Ok(number) = num_str.as_str().parse::<u64>() {
                    targets.push(GitHubTarget::IssueOrPr {
                        owner: def_owner.to_string(),
                        repo: def_repo.to_string(),
                        number,
                    });
                }
            }
        }
    }

    // 7. Explicit owner/repo@sha mentions
    for cap in EXPLICIT_COMMIT_MENTION_REGEX.captures_iter(content) {
        if let (Some(owner), Some(repo), Some(sha)) = (cap.get(1), cap.get(2), cap.get(3)) {
            targets.push(GitHubTarget::Commit {
                owner: owner.as_str().to_string(),
                repo: repo.as_str().to_string(),
                sha: sha.as_str().to_string(),
            });
        }
    }

    // 8. Bare @sha mentions
    if let (Some(def_owner), Some(def_repo)) = (default_owner, default_repo_name) {
        for cap in BARE_COMMIT_MENTION_REGEX.captures_iter(content) {
            if let Some(sha) = cap.get(1) {
                targets.push(GitHubTarget::Commit {
                    owner: def_owner.to_string(),
                    repo: def_repo.to_string(),
                    sha: sha.as_str().to_string(),
                });
            }
        }
    }

    // Deduplicate preserving insertion order
    let mut deduped = Vec::new();
    for target in targets {
        if !deduped.contains(&target) {
            deduped.push(target);
        }
    }

    // Limit to max 4 targets per message to avoid spam
    deduped.truncate(4);
    deduped
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_bare_number() {
        let targets = parse_message_entities("Check out #42 please", Some("my-org/my-repo"));
        assert_eq!(
            targets,
            vec![GitHubTarget::IssueOrPr {
                owner: "my-org".into(),
                repo: "my-repo".into(),
                number: 42,
            }]
        );
    }

    #[test]
    fn test_parse_explicit_mention() {
        let targets = parse_message_entities("Fixed in rust-lang/rust#105586!", None);
        assert_eq!(
            targets,
            vec![GitHubTarget::IssueOrPr {
                owner: "rust-lang".into(),
                repo: "rust".into(),
                number: 105586,
            }]
        );
    }

    #[test]
    fn test_parse_code_snippet_url() {
        let url = "https://github.com/owner/repo/blob/main/src/lib.rs#L10-L20";
        let targets = parse_message_entities(url, None);
        assert_eq!(
            targets,
            vec![GitHubTarget::CodeSnippet {
                owner: "owner".into(),
                repo: "repo".into(),
                revision: "main".into(),
                path: "src/lib.rs".into(),
                start_line: 10,
                end_line: 20,
            }]
        );
    }
}
