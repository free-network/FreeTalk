//! How the archivist reads a board's room: River's content types and
//! FreeTalk's records, opened with the room's secrets on a private board.

use std::collections::HashMap;

use freetalk_archive_core::archivist::Reader;
use river_core::room_state::content::{
    ActionContentV1, ReplyContentV1, TextContentV1, CONTENT_TYPE_ACTION, CONTENT_TYPE_CATEGORY,
    CONTENT_TYPE_EVENT, CONTENT_TYPE_REPLY, CONTENT_TYPE_TEXT,
};
use river_core::room_state::message::{AuthorizedMessageV1, MessageId};
use river_core::room_state::privacy::SealedBytes;

use crate::components::forum::{polls, repost, room_records};

/// Reads one room's messages with its secrets.
pub struct RoomReader<'a> {
    pub secrets: &'a HashMap<u32, [u8; 32]>,
    pub private: bool,
    /// The current secret, to seal titles with on a private board.
    pub current: Option<(&'a [u8; 32], u32)>,
}

impl RoomReader<'_> {
    fn raw(&self, m: &AuthorizedMessageV1) -> Option<(u32, Vec<u8>)> {
        room_records::raw(&m.message.content, self.secrets)
    }

    fn title_text(&self, m: &AuthorizedMessageV1) -> Option<String> {
        let (ty, bytes) = self.raw(m)?;
        match ty {
            CONTENT_TYPE_TEXT => TextContentV1::decode(&bytes).ok().map(|t| t.title),
            CONTENT_TYPE_REPLY => ReplyContentV1::decode(&bytes).ok().map(|r| r.title),
            polls::CONTENT_TYPE_POLL => {
                polls::decode_poll(&m.message.content, self.secrets).map(|p| p.poll.title)
            }
            repost::CONTENT_TYPE_REPOST => {
                repost::decode(&m.message.content, self.secrets).map(|r| r.title)
            }
            _ => None,
        }
    }
}

fn cbor<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Option<T> {
    ciborium::de::from_reader(bytes).ok()
}

impl Reader for RoomReader<'_> {
    fn parent(&self, m: &AuthorizedMessageV1) -> Option<MessageId> {
        let (ty, bytes) = self.raw(m)?;
        match ty {
            CONTENT_TYPE_REPLY => ReplyContentV1::decode(&bytes)
                .ok()
                .map(|r| r.target_message_id),
            CONTENT_TYPE_ACTION => ActionContentV1::decode(&bytes).ok().map(|a| a.target),
            room_records::CONTENT_TYPE_TOPIC_MOD => {
                cbor::<room_records::TopicModContentV1>(&bytes).map(|t| t.topic)
            }
            polls::CONTENT_TYPE_POLL => cbor::<polls::PollContentV1>(&bytes)?.parent,
            polls::CONTENT_TYPE_VOTE => cbor::<polls::VoteContentV1>(&bytes).map(|v| v.poll),
            polls::CONTENT_TYPE_POLL_CHANGE => {
                cbor::<polls::PollChangeContentV1>(&bytes).map(|c| c.poll)
            }
            repost::CONTENT_TYPE_REPOST => cbor::<repost::RepostContentV1>(&bytes)?.parent,
            _ => None,
        }
    }

    fn is_category(&self, m: &AuthorizedMessageV1) -> bool {
        m.message.content.content_type() == CONTENT_TYPE_CATEGORY
    }

    fn archivable(&self, m: &AuthorizedMessageV1) -> bool {
        let ty = m.message.content.content_type();
        // Join events carry nothing to keep; reports are sealed to the
        // moderators and leave with the room's window (phase 3); a message
        // this client cannot open cannot be placed in a thread.
        ty != CONTENT_TYPE_EVENT && ty != room_records::CONTENT_TYPE_REPORT && self.raw(m).is_some()
    }

    fn title(&self, root: &AuthorizedMessageV1, previous: Option<&SealedBytes>) -> SealedBytes {
        let text = self.title_text(root).unwrap_or_default();
        if let Some(prev) = previous {
            if crate::util::ecies::unseal_bytes_with_secrets(prev, self.secrets).ok()
                == Some(text.clone().into_bytes())
            {
                return prev.clone();
            }
        }
        crate::util::ecies::seal_for_room(self.private, self.current, text.into_bytes())
            .unwrap_or_else(|| SealedBytes::public(Vec::new()))
    }

    fn is_reply(&self, m: &AuthorizedMessageV1) -> bool {
        matches!(
            m.message.content.content_type(),
            CONTENT_TYPE_REPLY | polls::CONTENT_TYPE_POLL | repost::CONTENT_TYPE_REPOST
        )
    }
}
