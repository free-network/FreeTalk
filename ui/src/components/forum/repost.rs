//! Phase 5: moving a post into or out of a restricted category.
//!
//! River signs a message to its room (`MessageV1` names the room's owner),
//! so a post cannot move between the board's room and a category's room.
//! A moderator instead **reposts a copy** in the destination room as a
//! FreeTalk record of its own content type ([`CONTENT_TYPE_REPOST`]): the
//! original's title and text, its author's id and name and its time, so
//! the copy credits the author, but it is signed by the moderator and shows
//! as a repost, never as the author's own signature. Then the moderator
//! hides the original with a phase 2 hide record in the board index.
//!
//! A repost is a post (a thread under `parent`, a category) like a poll:
//! `board_view` files it, River's text edits never apply to it, River's
//! delete does.

use std::collections::HashMap;

use river_core::room_state::member::MemberId;
use river_core::room_state::message::{MessageId, RoomMessageBody};
use serde::{Deserialize, Serialize};

/// A moderator's copy of a moved post.
pub const CONTENT_TYPE_REPOST: u32 = 1006;

/// What the copy carries. Fields are wire format: append only.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct RepostContentV1 {
    /// Where the copy is filed (the destination category).
    pub parent: Option<MessageId>,
    /// The original post, in the room it came from.
    pub original: MessageId,
    /// Its author, credited, not signing.
    pub author: MemberId,
    pub author_name: String,
    /// The original's time (ms), as its author claimed it.
    pub time_ms: i64,
    pub title: String,
    pub text: String,
}

impl RepostContentV1 {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        ciborium::ser::into_writer(self, &mut out).expect("CBOR encoding into a Vec cannot fail");
        out
    }

    /// The line the copy shows above its text.
    pub fn credit(&self, reposter: &str) -> String {
        let when = chrono::DateTime::from_timestamp_millis(self.time_ms)
            .map(|t| t.format("%Y-%m-%d %H:%M UTC").to_string())
            .unwrap_or_default();
        format!(
            "Moved here by {reposter}: originally posted by {} on {when}. This copy is signed by {reposter}, not by {}.",
            self.author_name, self.author_name
        )
    }
}

/// A repost in a room message, opened with the room's secrets when private.
pub fn decode(body: &RoomMessageBody, secrets: &HashMap<u32, [u8; 32]>) -> Option<RepostContentV1> {
    if body.content_type() != CONTENT_TYPE_REPOST {
        return None;
    }
    let (_, bytes) = super::room_records::raw(body, secrets)?;
    ciborium::de::from_reader(bytes.as_slice()).ok()
}

/// Reposts `post` of the open board into `to` (a category, which may be a
/// restricted one: the copy goes to its room), then hides the original
/// through the board index. A moderator only (`MovePosts`), on public
/// boards like every moderation record.
pub fn move_by_repost(
    board: &super::BoardView,
    post: &super::ForumMessage,
    to: Option<MessageId>,
) -> Result<(), String> {
    use freetalk_index_core::{ModAction, ModReason, ReasonCode};
    let content = RepostContentV1 {
        parent: to.clone(),
        original: post.id.clone(),
        author: post.author_id,
        author_name: post.author_name.clone(),
        time_ms: post.time.timestamp_millis(),
        title: post.title.clone(),
        text: post.text.clone(),
    };
    let room = board.room_for(to.as_ref());
    super::perform(
        room,
        super::feedback::ForumAction::Record {
            label: "repost",
            content_type: CONTENT_TYPE_REPOST,
            data: content.encode(),
            about: to,
        },
        None,
    )?;
    super::category_admin::write(
        board,
        freetalk_index_core::IndexBody::Moderate {
            action: ModAction::Hide {
                post: post.id.clone(),
            },
            reason: ModReason::new(ReasonCode::Housekeeping, "Moved by repost"),
        },
    )
}

/// Whether moving `post` to `to` crosses rooms (into or out of a
/// restricted category), so it must be a repost; `Err` when `to` is a
/// restricted category this client cannot post in.
pub fn crosses_rooms(
    board: &super::BoardView,
    post: &MessageId,
    to: Option<&MessageId>,
) -> Result<bool, String> {
    if board.restricted_block(to).is_some() {
        return Err(
            "You are not in that restricted category's room, so you cannot move posts into it."
                .into(),
        );
    }
    Ok(board.room_for(Some(post)) != board.room_for(to))
}

#[cfg(test)]
mod tests {
    use super::*;
    use freenet_scaffold::util::FastHash;

    fn hex(b: &[u8]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }

    #[test]
    fn a_repost_encoding_is_pinned_and_round_trips() {
        let r = RepostContentV1 {
            parent: Some(MessageId(FastHash(7))),
            original: MessageId(FastHash(9)),
            author: MemberId(FastHash(3)),
            author_name: "Bob".into(),
            time_ms: 1_000,
            title: "T".into(),
            text: "x".into(),
        };
        let bytes = r.encode();
        assert_eq!(hex(&bytes), "a766706172656e7407686f726967696e616c0966617574686f72036b617574686f725f6e616d6563426f626774696d655f6d731903e8657469746c65615464746578746178");
        let body = RoomMessageBody::public_raw(CONTENT_TYPE_REPOST, 1, bytes);
        assert_eq!(decode(&body, &HashMap::new()), Some(r.clone()));
        assert!(super::super::room_records::is_freetalk_record(&body));
        assert!(r.credit("Alice").contains("originally posted by Bob"));
        assert!(r.credit("Alice").contains("not by Bob"));
    }
}
