//! Signed forum content builders (FreeTalk), shared by the example data
//! (`feature = "example-data"`) and the debug builds' sample board
//! (`crate::sample_board`).
//!
//! Everything here signs with the author's real key, so the records pass
//! `ChatRoomStateV1` verification exactly as network records do.

use ed25519_dalek::SigningKey;
use river_core::room_state::content::{
    ActionContentV1, CategoryContentV1, ReplyContentV1, ACTION_CONTENT_VERSION,
    CONTENT_TYPE_ACTION, CONTENT_TYPE_REPLY, REPLY_CONTENT_VERSION,
};
use river_core::room_state::member::MemberId;
use river_core::room_state::message::{
    AuthorizedMessageV1, MessageId, MessageV1, MessagesV1, RoomMessageBody,
};
use std::time::{Duration, UNIX_EPOCH};

/// The signed time `ms` milliseconds after the Unix epoch.
pub fn signed_time(ms: u64) -> river_core::SignedTime {
    river_core::SignedTime::from(UNIX_EPOCH + Duration::from_millis(ms))
}

/// Now, in milliseconds since the Unix epoch (wasm-compatible).
pub fn now_ms() -> u64 {
    crate::util::get_current_system_time()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// Appends signed messages to one room's message list, each `step_ms` after
/// the previous one.
pub struct ForumWriter<'a> {
    owner_id: MemberId,
    messages: &'a mut MessagesV1,
    time_ms: u64,
    step_ms: u64,
}

impl<'a> ForumWriter<'a> {
    pub fn new(
        owner_id: MemberId,
        messages: &'a mut MessagesV1,
        start_ms: u64,
        step_ms: u64,
    ) -> Self {
        Self {
            owner_id,
            messages,
            time_ms: start_ms,
            step_ms,
        }
    }

    /// The time the next message will carry.
    pub fn next_time_ms(&self) -> u64 {
        self.time_ms + self.step_ms
    }

    /// Signs `content` as `author_key`'s member and appends it.
    pub fn add(&mut self, author_key: &SigningKey, content: RoomMessageBody) -> MessageId {
        self.time_ms += self.step_ms;
        let msg = AuthorizedMessageV1::new(
            MessageV1 {
                room_owner: self.owner_id,
                author: MemberId::from(&author_key.verifying_key()),
                time: signed_time(self.time_ms),
                content,
            },
            author_key,
        );
        let id = msg.id();
        self.messages.messages.push(msg);
        id
    }

    /// Sorts into the room's canonical order and rebuilds the actions cache.
    pub fn finish(self) {
        self.messages.messages.sort_by_key(|m| m.order_key());
        self.messages.rebuild_actions_state();
    }
}

/// A reply to `target` (a post, a reply or a category); with a title, it is a
/// post in that category.
pub fn titled_reply(target: &MessageId, title: &str, text: &str) -> RoomMessageBody {
    RoomMessageBody::public_raw(
        CONTENT_TYPE_REPLY,
        REPLY_CONTENT_VERSION,
        ReplyContentV1::new(
            text.to_string(),
            target.clone(),
            String::new(),
            String::new(),
        )
        .with_title(title.to_string())
        .encode(),
    )
}

/// A category, optionally nested under `parent`.
pub fn category(
    name: &str,
    description: Option<&str>,
    color: &str,
    icon: Option<&str>,
    parent: Option<&MessageId>,
) -> RoomMessageBody {
    RoomMessageBody::category(
        CategoryContentV1::new(
            name.to_string(),
            description.map(str::to_string),
            color.to_string(),
        )
        .with_icon(icon.map(str::to_string))
        .with_parent(parent.cloned()),
    )
}

/// An edit replacing a post's title and text.
pub fn edit_post(target: &MessageId, title: &str, text: &str) -> RoomMessageBody {
    RoomMessageBody::public_raw(
        CONTENT_TYPE_ACTION,
        ACTION_CONTENT_VERSION,
        ActionContentV1::edit_with_title(target.clone(), title.to_string(), text.to_string())
            .encode(),
    )
}

/// Threads [`add_long_lists`] files in its category: more than a page
/// (`forum::layout::THREADS_PER_PAGE`), so the list pages.
pub const LONG_LIST_THREADS: usize = 25;
/// Replies to the long thread: more than a page of replies.
pub const LONG_THREAD_REPLIES: usize = 25;
/// The long thread's title.
pub const LONG_THREAD_TITLE: &str = "A thread with many replies";

/// What [`add_long_lists`] made.
pub struct LongLists {
    /// The post with [`LONG_THREAD_REPLIES`] replies
    pub long_thread: MessageId,
    /// Its replies, oldest first ("Reply 01" … )
    pub replies: Vec<MessageId>,
}

/// Lists long enough to page (FreeTalk's layout, phase 1c), in `category`:
/// [`LONG_LIST_THREADS`] posts "Thread 01" … by turns of `authors`, then
/// [`LONG_THREAD_TITLE`] with [`LONG_THREAD_REPLIES`] replies "Reply 01" …,
/// one of them answered (a nested reply stays on its parent's page).
pub fn add_long_lists(
    w: &mut ForumWriter<'_>,
    authors: &[&SigningKey],
    category: &MessageId,
) -> LongLists {
    let by = |i: usize| authors[i % authors.len()];
    for i in 1..=LONG_LIST_THREADS {
        w.add(
            by(i),
            titled_reply(
                category,
                &format!("Thread {i:02}"),
                &format!("Filler thread number {i}, so this category's list pages."),
            ),
        );
    }
    let long_thread = w.add(
        by(0),
        titled_reply(
            category,
            LONG_THREAD_TITLE,
            "Its replies fill more than one page; a permalink to a late reply opens that page.",
        ),
    );
    let mut replies = Vec::new();
    for i in 1..=LONG_THREAD_REPLIES {
        replies.push(w.add(
            by(i + 1),
            titled_reply(
                &long_thread,
                "",
                &format!("Reply {i:02} in the long thread."),
            ),
        ));
    }
    // A reply to the 22nd: on page 2 with it.
    w.add(
        by(1),
        titled_reply(&replies[21], "", "A nested answer to reply 22."),
    );
    LongLists {
        long_thread,
        replies,
    }
}
