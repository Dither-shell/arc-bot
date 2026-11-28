//! Bot-owned application emojis.
//!
//! Discord applications can own up to 2,000 emojis. Unlike guild emojis they
//! do not consume any server's emoji slots, and the bot can use them in every
//! guild it is installed in. We upload the bundled accented duotone icon set
//! once and cache the resulting IDs for `<:name:id>` mentions.

use std::{
    collections::HashMap,
    sync::{OnceLock, RwLock},
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use twilight_http::Client;
use twilight_model::id::{
    Id,
    marker::{ApplicationMarker, EmojiMarker},
};

/// Icons the bot actually references, bundled into the binary so the runtime
/// image does not need the asset directory.
const ICONS: &[(&str, &[u8])] = &[
    (
        "pull_open",
        include_bytes!("../../assets/github-icons/accent/pull_open.png"),
    ),
    (
        "pull_draft",
        include_bytes!("../../assets/github-icons/accent/pull_draft.png"),
    ),
    (
        "pull_merged",
        include_bytes!("../../assets/github-icons/accent/pull_merged.png"),
    ),
    (
        "pull_closed",
        include_bytes!("../../assets/github-icons/accent/pull_closed.png"),
    ),
    (
        "issue_open",
        include_bytes!("../../assets/github-icons/accent/issue_open.png"),
    ),
    (
        "issue_closed_completed",
        include_bytes!("../../assets/github-icons/accent/issue_closed_completed.png"),
    ),
    (
        "issue_closed_unplanned",
        include_bytes!("../../assets/github-icons/accent/issue_closed_unplanned.png"),
    ),
    (
        "commit",
        include_bytes!("../../assets/github-icons/accent/commit.png"),
    ),
    (
        "ci_passed",
        include_bytes!("../../assets/github-icons/accent/ci_passed.png"),
    ),
    (
        "ci_failed",
        include_bytes!("../../assets/github-icons/accent/ci_failed.png"),
    ),
    (
        "ci_cancelled",
        include_bytes!("../../assets/github-icons/accent/ci_cancelled.png"),
    ),
    (
        "ci_running",
        include_bytes!("../../assets/github-icons/accent/ci_running.png"),
    ),
    (
        "ci_queued",
        include_bytes!("../../assets/github-icons/accent/ci_queued.png"),
    ),
    (
        "ci_warning",
        include_bytes!("../../assets/github-icons/accent/ci_warning.png"),
    ),
    (
        "heart",
        include_bytes!("../../assets/github-icons/accent/heart.png"),
    ),
];

static APPLICATION_EMOJIS: OnceLock<RwLock<HashMap<String, Id<EmojiMarker>>>> = OnceLock::new();

fn emojis() -> &'static RwLock<HashMap<String, Id<EmojiMarker>>> {
    APPLICATION_EMOJIS.get_or_init(|| RwLock::new(HashMap::new()))
}

/// Returns a `<:name:id>` mention for a cached application emoji.
pub fn resolve(name: &str) -> Option<String> {
    let emojis = emojis().read().ok()?;
    let id = emojis.get(name)?;
    Some(format!("<:{name}:{id}>"))
}

/// Loads existing application emojis and uploads any bundled icon that is
/// missing. Safe to run on every startup: existing names are left untouched.
pub async fn sync(http: &Client, application_id: Id<ApplicationMarker>) {
    match http.get_application_emojis(application_id).await {
        Ok(response) => match response.model().await {
            Ok(list) => {
                let mut emojis = emojis().write().expect("application emoji cache poisoned");
                for emoji in list.items {
                    emojis.insert(emoji.name, emoji.id);
                }
                tracing::info!(
                    count = emojis.len(),
                    "Loaded application emojis from Discord"
                );
            }
            Err(error) => {
                tracing::warn!(?error, "Failed to decode application emoji list");
            }
        },
        Err(error) => {
            tracing::warn!(?error, "Failed to list application emojis");
        }
    }

    for (name, bytes) in ICONS {
        let already_cached = emojis()
            .read()
            .expect("application emoji cache poisoned")
            .contains_key(*name);
        if already_cached {
            continue;
        }

        let image = format!("data:image/png;base64,{}", STANDARD.encode(bytes));
        match http
            .add_application_emoji(application_id, name, &image)
            .await
        {
            Ok(response) => match response.model().await {
                Ok(emoji) => {
                    emojis()
                        .write()
                        .expect("application emoji cache poisoned")
                        .insert((*name).to_owned(), emoji.id);
                    tracing::info!(emoji = name, id = %emoji.id, "Created application emoji");
                }
                Err(error) => {
                    tracing::warn!(emoji = name, ?error, "Failed to decode created emoji");
                }
            },
            Err(error) => {
                tracing::warn!(emoji = name, ?error, "Failed to create application emoji");
            }
        }
    }
}
