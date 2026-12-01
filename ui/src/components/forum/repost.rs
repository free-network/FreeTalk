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

use river_core::room_state::message::MessageId;

// The repost record and its wire format live in `freetalk-client`, shared
// with riverctl's archivist.
pub use freetalk_client::records::{decode, RepostContentV1, CONTENT_TYPE_REPOST};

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
