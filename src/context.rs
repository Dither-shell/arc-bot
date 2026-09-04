use std::sync::Arc;
use tokio::sync::RwLock;
use twilight_cache_inmemory::InMemoryCache;
use twilight_http::Client;
use twilight_model::id::{
    Id,
    marker::{ApplicationMarker, ChannelMarker, TagMarker},
};

use crate::{
    config::Config,
    github::{GitHubClient, MessageLinker},
    moderation::move_message::MoveMessageState,
    voice::TempVoiceState,
};

#[derive(Clone, Debug, Default)]
pub struct DynamicChannels {
    pub help_channel_id: Option<Id<ChannelMarker>>,
    pub help_solved_tag_id: Option<Id<TagMarker>>,
    pub voice_channel_id: Option<Id<ChannelMarker>>,
    pub logs_channel_id: Option<Id<ChannelMarker>>,
    pub ci_channel_id: Option<Id<ChannelMarker>>,
    pub commits_channel_id: Option<Id<ChannelMarker>>,
    pub prs_channel_id: Option<Id<ChannelMarker>>,
    pub issues_channel_id: Option<Id<ChannelMarker>>,
    pub github_channels: Vec<Id<ChannelMarker>>,
}

#[derive(Clone)]
pub struct AppContext {
    pub http: Arc<Client>,
    pub application_id: Id<ApplicationMarker>,
    pub config: Arc<Config>,
    pub channels: Arc<RwLock<DynamicChannels>>,
    pub move_state: Arc<MoveMessageState>,
    pub temp_voice_state: Arc<TempVoiceState>,
    pub cache: Arc<InMemoryCache>,
    pub github_client: Arc<GitHubClient>,
    pub github_linker: Arc<MessageLinker>,
}

impl AppContext {
    pub fn update_channel(&self, feature: &str, channel_id: Id<ChannelMarker>) {
        let channels = Arc::clone(&self.channels);
        let feature = feature.to_string();
        tokio::spawn(async move {
            let mut state = channels.write().await;
            match feature.as_str() {
                "mentions" => {
                    if !state.github_channels.contains(&channel_id) {
                        state.github_channels.push(channel_id);
                    }
                }
                "help" => state.help_channel_id = Some(channel_id),
                "voice" => state.voice_channel_id = Some(channel_id),
                "ci" => state.ci_channel_id = Some(channel_id),
                "commits" => state.commits_channel_id = Some(channel_id),
                "prs" => state.prs_channel_id = Some(channel_id),
                "issues" => state.issues_channel_id = Some(channel_id),
                "logs" => state.logs_channel_id = Some(channel_id),
                _ => {}
            }
        });
    }

    pub fn update_tag(&self, feature: &str, tag_id: Id<TagMarker>) {
        let channels = Arc::clone(&self.channels);
        let feature = feature.to_string();
        tokio::spawn(async move {
            let mut state = channels.write().await;
            if feature == "help_solved" {
                state.help_solved_tag_id = Some(tag_id);
            }
        });
    }
}
