//! How the archivist reads a board's room: River's content types and
//! FreeTalk's records ([`crate::records`]), opened with the room's secrets
//! on a private board. The UI's archivist and riverctl's use the same one.

use std::collections::HashMap;

use freetalk_archive_core::archivist::Reader;
use river_core::room_state::content::{
    ActionContentV1, ReplyContentV1, TextContentV1, CONTENT_TYPE_ACTION, CONTENT_TYPE_CATEGORY,
    CONTENT_TYPE_EVENT, CONTENT_TYPE_REPLY, CONTENT_TYPE_TEXT,
};
use river_core::room_state::message::{AuthorizedMessageV1, MessageId};
use river_core::room_state::privacy::SealedBytes;

use crate::records;

/// Reads one room's messages with its secrets.
pub struct RoomReader<'a> {
    pub secrets: &'a HashMap<u32, [u8; 32]>,
    pub private: bool,
    /// The current secret, to seal titles with on a private board.
    pub current: Option<(&'a [u8; 32], u32)>,
}

/// `plaintext` as a room seals its display fields: public on a public
/// room, under the current secret on a private one, and `None` when a
/// private room has no secret (never a public seal there: freenet/river#299).
pub fn seal_for_room(
    private: bool,
    current: Option<(&[u8; 32], u32)>,
    plaintext: Vec<u8>,
) -> Option<SealedBytes> {
    match (private, current) {
        (false, _) => Some(SealedBytes::public(plaintext)),
        (true, Some((secret, version))) => {
            Some(river_core::ecies::seal_bytes(&plaintext, secret, version))
        }
        (true, None) => None,
    }
}

impl RoomReader<'_> {
    fn raw(&self, m: &AuthorizedMessageV1) -> Option<(u32, Vec<u8>)> {
        records::raw(&m.message.content, self.secrets)
    }

    fn title_text(&self, m: &AuthorizedMessageV1) -> Option<String> {
        let (ty, bytes) = self.raw(m)?;
        match ty {
            CONTENT_TYPE_TEXT => TextContentV1::decode(&bytes).ok().map(|t| t.title),
            CONTENT_TYPE_REPLY => ReplyContentV1::decode(&bytes).ok().map(|r| r.title),
            records::CONTENT_TYPE_POLL => {
                records::decode_poll(&m.message.content, self.secrets).map(|p| p.poll.title)
            }
            records::CONTENT_TYPE_REPOST => {
                records::decode(&m.message.content, self.secrets).map(|r| r.title)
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
            records::CONTENT_TYPE_TOPIC_MOD => {
                cbor::<records::TopicModContentV1>(&bytes).map(|t| t.topic)
            }
            records::CONTENT_TYPE_POLL => cbor::<records::PollContentV1>(&bytes)?.parent,
            records::CONTENT_TYPE_VOTE => cbor::<records::VoteContentV1>(&bytes).map(|v| v.poll),
            records::CONTENT_TYPE_POLL_CHANGE => {
                cbor::<records::PollChangeContentV1>(&bytes).map(|c| c.poll)
            }
            records::CONTENT_TYPE_REPOST => cbor::<records::RepostContentV1>(&bytes)?.parent,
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
        ty != CONTENT_TYPE_EVENT && ty != records::CONTENT_TYPE_REPORT && self.raw(m).is_some()
    }

    fn title(&self, root: &AuthorizedMessageV1, previous: Option<&SealedBytes>) -> SealedBytes {
        let text = self.title_text(root).unwrap_or_default();
        if let Some(prev) = previous {
            if river_core::ecies::unseal_bytes_with_secrets(prev, self.secrets).ok()
                == Some(text.clone().into_bytes())
            {
                return prev.clone();
            }
        }
        seal_for_room(self.private, self.current, text.into_bytes())
            .unwrap_or_else(|| SealedBytes::public(Vec::new()))
    }

    fn is_reply(&self, m: &AuthorizedMessageV1) -> bool {
        matches!(
            m.message.content.content_type(),
            CONTENT_TYPE_REPLY | records::CONTENT_TYPE_POLL | records::CONTENT_TYPE_REPOST
        )
    }
}
