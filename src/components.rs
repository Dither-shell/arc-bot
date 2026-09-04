//! Helpers for Discord Message Components (including Components V2 layout items) and Interaction Responses.

use twilight_model::{
    channel::message::{
        MessageFlags,
        component::{
            ActionRow, Button, ButtonStyle, Component, Container, Section, Separator,
            SeparatorSpacingSize, TextDisplay, Thumbnail, UnfurledMediaItem,
        },
    },
    http::interaction::{InteractionResponse, InteractionResponseType},
};
use twilight_util::builder::InteractionResponseDataBuilder;

pub const IS_COMPONENTS_V2: MessageFlags = MessageFlags::from_bits_truncate(1 << 15);

#[derive(Debug, Clone, Default)]
pub struct ContainerBuilder {
    id: Option<i32>,
    accent_color: Option<u32>,
    spoiler: bool,
    components: Vec<Component>,
}

impl ContainerBuilder {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            id: None,
            accent_color: None,
            spoiler: false,
            components: Vec::new(),
        }
    }

    #[must_use]
    pub const fn id(mut self, id: i32) -> Self {
        self.id = Some(id);
        self
    }

    #[must_use]
    pub const fn accent_color(mut self, color: u32) -> Self {
        self.accent_color = Some(color);
        self
    }

    #[must_use]
    pub const fn spoiler(mut self, spoiler: bool) -> Self {
        self.spoiler = spoiler;
        self
    }

    #[must_use]
    pub fn component(mut self, component: impl Into<Component>) -> Self {
        self.components.push(component.into());
        self
    }

    #[must_use]
    pub fn text(self, content: impl Into<String>) -> Self {
        self.component(text_display(content))
    }

    #[must_use]
    pub fn separator(self, divider: bool, large: bool) -> Self {
        self.component(separator(divider, large))
    }

    #[must_use]
    pub fn action_row(self, components: Vec<Component>) -> Self {
        self.component(Component::ActionRow(ActionRow {
            id: None,
            components,
        }))
    }

    #[must_use]
    pub fn section(self, text: impl Into<String>, accessory: Component) -> Self {
        self.component(section(text, accessory))
    }

    #[must_use]
    pub fn build(self) -> Component {
        Component::Container(Container {
            id: self.id,
            accent_color: self.accent_color.map(Some),
            spoiler: Some(self.spoiler),
            components: self.components,
        })
    }
}

/// Create a text display component.
pub fn text_display(content: impl Into<String>) -> Component {
    Component::TextDisplay(TextDisplay {
        id: None,
        content: content.into(),
    })
}

/// Create a visual separator component.
pub fn separator(divider: bool, large: bool) -> Component {
    Component::Separator(Separator {
        id: None,
        divider: Some(divider),
        spacing: Some(if large {
            SeparatorSpacingSize::Large
        } else {
            SeparatorSpacingSize::Small
        }),
    })
}

/// Create a section component with a text display and an accessory.
pub fn section(text: impl Into<String>, accessory: Component) -> Component {
    Component::Section(Section {
        id: None,
        components: vec![text_display(text)],
        accessory: Box::new(accessory),
    })
}

/// Create an interactive button component.
pub fn button(
    style: ButtonStyle,
    label: impl Into<String>,
    custom_id: impl Into<String>,
) -> Component {
    Component::Button(Button {
        id: None,
        style,
        label: Some(label.into()),
        emoji: None,
        custom_id: Some(custom_id.into()),
        url: None,
        disabled: false,
        sku_id: None,
    })
}

/// Create a link-style button component.
pub fn link_button(label: impl Into<String>, url: impl Into<String>) -> Component {
    Component::Button(Button {
        id: None,
        style: ButtonStyle::Link,
        label: Some(label.into()),
        emoji: None,
        custom_id: None,
        url: Some(url.into()),
        disabled: false,
        sku_id: None,
    })
}

/// Create a thumbnail image accessory.
pub fn thumbnail(url: impl Into<String>, description: Option<String>, spoiler: bool) -> Component {
    Component::Thumbnail(Thumbnail {
        id: None,
        media: UnfurledMediaItem {
            url: url.into(),
            proxy_url: None,
            height: None,
            width: None,
            content_type: None,
        },
        description: Some(description),
        spoiler: Some(spoiler),
    })
}

/// Create a standard ephemeral message response.
pub fn ephemeral_response(content: impl Into<String>) -> InteractionResponse {
    InteractionResponse {
        kind: InteractionResponseType::ChannelMessageWithSource,
        data: Some(
            InteractionResponseDataBuilder::new()
                .content(content.into())
                .flags(MessageFlags::EPHEMERAL)
                .build(),
        ),
    }
}

/// Create an ephemeral message response with interactive components.
pub fn ephemeral_components_response(
    content: impl Into<String>,
    components: Vec<Component>,
) -> InteractionResponse {
    InteractionResponse {
        kind: InteractionResponseType::ChannelMessageWithSource,
        data: Some(
            InteractionResponseDataBuilder::new()
                .content(content.into())
                .components(components)
                .flags(MessageFlags::EPHEMERAL)
                .build(),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_container_builder() {
        let container = ContainerBuilder::new()
            .accent_color(0x5865F2)
            .text("# Header")
            .separator(true, false)
            .action_row(vec![button(ButtonStyle::Primary, "Click", "btn_click")])
            .build();

        if let Component::Container(c) = container {
            assert_eq!(c.accent_color, Some(Some(0x5865F2)));
            assert_eq!(c.components.len(), 3);
        } else {
            panic!("Expected Component::Container");
        }
    }

    #[test]
    fn test_ephemeral_response() {
        let resp = ephemeral_response("Test ephemeral message");
        assert_eq!(resp.kind, InteractionResponseType::ChannelMessageWithSource);
        let data = resp.data.expect("data should be present");
        assert_eq!(data.content.as_deref(), Some("Test ephemeral message"));
        assert_eq!(data.flags, Some(MessageFlags::EPHEMERAL));
    }
}
