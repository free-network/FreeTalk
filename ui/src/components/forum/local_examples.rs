//! Example data for FreeTalk's browser-local records (rule 7 of the
//! patchset conventions): saved drafts, a mix of read and unread threads,
//! a followed category, and actions in every feedback state. The example
//! data's forum board (`example_data.rs`) and the debug builds' sample board
//! (`sample_board.rs`) call [`seed`] with their own message ids.
//!
//! Seeding never overwrites what the reader has: drafts and follows only
//! where none were ever stored, read marks only for a board without any.

use super::drafts::{self, Draft};
use super::feedback::{self, ForumAction, Outcome};
use super::unread::{self, BoardMarks};
use ed25519_dalek::VerifyingKey;
use river_core::room_state::message::MessageId;

/// The messages of an example board the local records point at.
pub struct ExampleIds {
    pub board: VerifyingKey,
    /// A category (gets a draft post, and is followed)
    pub category: MessageId,
    /// A post of yours with a reply thread (a draft reply; an edit failed)
    pub thread: MessageId,
    /// The thread's newest time (ms) read up to: later replies stay unread
    pub thread_read_until_ms: i64,
    /// A post already read in full
    pub read_post: MessageId,
    pub read_post_ms: i64,
    /// A post confirmed by the node
    pub confirmed: MessageId,
    /// A reply still waiting for the node
    pub pending: MessageId,
    /// Text a search finds ("Search-hit" content)
    pub search_word: &'static str,
}

/// The words the example drafts carry, for specs.
pub const DRAFT_REPLY_TEXT: &str = "Draft reply: I still need to check the migration entry.";
pub const DRAFT_POST_TITLE: &str = "Draft: release checklist";

/// Write the example records for one board. Storage writes only; from a
/// deferred context, also call [`reload_now`].
pub fn seed(ids: ExampleIds) {
    let board = bs58::encode(ids.board.as_bytes()).into_string();
    let now = super::store::now_ms();
    drafts::seed(vec![
        Draft {
            board: board.clone(),
            target: Some(super::id_string(&ids.thread)),
            title: String::new(),
            text: DRAFT_REPLY_TEXT.to_string(),
            updated_ms: now - 60 * 60 * 1000,
            context: "Reply".into(),
        },
        Draft {
            board: board.clone(),
            target: Some(super::id_string(&ids.category)),
            title: DRAFT_POST_TITLE.to_string(),
            text: format!(
                "- update the {} notes\n- run the Playwright suite",
                ids.search_word
            ),
            updated_ms: now - 2 * 60 * 60 * 1000,
            context: "New post".into(),
        },
    ]);

    // Read: one post in full, your thread up to a point (its newer replies
    // are unread), everything else unread.
    let mut marks = BoardMarks::new(0);
    marks.mark_thread(&ids.read_post, ids.read_post_ms);
    marks.mark_thread(&ids.thread, ids.thread_read_until_ms);
    unread::seed(board.clone(), marks);

    super::notify::seed(board, vec![ids.category.clone()]);

    feedback::seed(vec![
        (
            ids.board,
            ForumAction::Post {
                title: String::new(),
                text: String::new(),
                reply_to: Some(ids.category.clone()),
                is_reply: false,
            },
            vec![ids.confirmed],
            Outcome::Confirmed,
        ),
        (
            ids.board,
            ForumAction::Post {
                title: String::new(),
                text: String::new(),
                reply_to: Some(ids.thread.clone()),
                is_reply: true,
            },
            vec![ids.pending],
            Outcome::Sent,
        ),
        (
            ids.board,
            ForumAction::Edit {
                target: ids.thread.clone(),
                title: "Why does a comment change my contract key? (edited)".into(),
                text: "An example edit that failed to send; Retry sends it.".into(),
            },
            Vec::new(),
            Outcome::Failed("example: the delegate did not answer".into()),
        ),
        (
            ids.board,
            ForumAction::Post {
                title: "An example post that failed".into(),
                text: format!(
                    "It never reached the board. Retry sends it ({}).",
                    ids.search_word
                ),
                reply_to: Some(ids.category),
                is_reply: false,
            },
            Vec::new(),
            Outcome::Failed("example: signing failed".into()),
        ),
    ]);
}

/// Bring the signals up to date with seeded storage. From `defer`.
pub fn reload_now() {
    drafts::reload_now();
    unread::reload_now();
    super::notify::reload_now();
    feedback::flush_seeded_now();
}
