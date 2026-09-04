//! MessageLinker tracks user trigger messages and bot replies for 24h edit/delete synchronization.

use dashmap::DashMap;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use twilight_model::id::{
    Id,
    marker::{ChannelMarker, MessageMarker, UserMarker},
};

const LINKER_TTL: Duration = Duration::from_secs(86400); // 24 hours

#[derive(Clone, Debug)]
pub struct LinkedMessage {
    pub bot_message_id: Id<MessageMarker>,
    pub channel_id: Id<ChannelMarker>,
    pub author_id: Id<UserMarker>,
    pub last_content: String,
    pub created_at: Instant,
}

#[derive(Clone, Default)]
pub struct MessageLinker {
    links: Arc<DashMap<Id<MessageMarker>, LinkedMessage>>,
}

impl MessageLinker {
    pub fn new() -> Self {
        Self {
            links: Arc::new(DashMap::new()),
        }
    }

    pub fn link(
        &self,
        user_message_id: Id<MessageMarker>,
        bot_message_id: Id<MessageMarker>,
        channel_id: Id<ChannelMarker>,
        author_id: Id<UserMarker>,
        last_content: String,
    ) {
        self.links.insert(
            user_message_id,
            LinkedMessage {
                bot_message_id,
                channel_id,
                author_id,
                last_content,
                created_at: Instant::now(),
            },
        );
    }

    pub fn update_content(&self, user_message_id: Id<MessageMarker>, new_content: String) {
        if let Some(mut entry) = self.links.get_mut(&user_message_id) {
            entry.last_content = new_content;
        }
    }

    pub fn get(&self, user_message_id: Id<MessageMarker>) -> Option<LinkedMessage> {
        let entry = self.links.get(&user_message_id)?;
        if entry.created_at.elapsed() < LINKER_TTL {
            Some(entry.clone())
        } else {
            drop(entry);
            self.links.remove(&user_message_id);
            None
        }
    }

    pub fn remove(&self, user_message_id: Id<MessageMarker>) -> Option<LinkedMessage> {
        self.links.remove(&user_message_id).map(|(_, v)| v)
    }

    pub fn prune(&self) {
        self.links
            .retain(|_, v| v.created_at.elapsed() < LINKER_TTL);
    }
}
