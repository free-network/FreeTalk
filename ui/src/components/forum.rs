//! FreeTalk: the forum view of a room ("board").
//!
//! A board is an ordinary River room. Posts are titled text messages, replies
//! are reply messages whose target is the post (or reply) they answer, and
//! categories are `CONTENT_TYPE_CATEGORY` messages that posts and
//! subcategories name as their reply target / parent. The board index
//! (`crate::board_index`) also holds every category, so one the room pruned
//! still shows (`board_view`). Admins are the room
//! owner's deputies (`member_info.deputies_of(owner)`). Everything is sent
//! through River's outbox (`conversation::outbox_commit`), so signing, private
//! sealing and pending rows behave as in the chat view.

pub mod about;
pub mod admin_view;
pub mod archive_view;
pub mod audit;
pub mod board_list;
pub mod category;
pub mod category_admin;
pub mod compose;
pub mod drafts;
pub mod edit_history;
pub mod feedback;
pub mod front_page;
#[cfg(target_arch = "wasm32")]
pub mod history;
pub mod index_panel;
pub mod layout;
pub mod local_examples;
pub mod markdown_toolbar;
pub mod members_view;
pub mod message_card;
pub mod moderate;
pub mod moderation;
pub mod notify;
pub mod permalink;
pub mod poll_view;
pub mod polls;
pub mod posts_view;
// Example data only (it builds on `crate::forum_fixture`).
#[cfg(any(feature = "example-data", debug_assertions))]
pub mod private_example;
pub mod public_board;
pub mod queue;
pub mod quote;
pub mod render;
pub mod reports;
pub mod repost;
pub mod restricted_admin;
pub mod roles;
pub mod room_records;
pub mod routes;
pub mod sealed;
pub mod search;
pub mod store;
pub mod top_bar;
pub mod unread;

use crate::components::app::{CURRENT_ROOM, ROOMS};
use crate::components::conversation::outbox::{PendingEffect, PendingKind};
use crate::components::conversation::seal::SealInput;
use crate::components::conversation::{
    action_body, action_secret, outbox_commit, own_display_name, unsigned_message, ActionIdentity,
};
use crate::room_data::RoomData;
use chrono::{DateTime, Utc};
use dioxus::logger::tracing::warn;
use dioxus::prelude::*;
use freetalk_index_core::CategoryLayout;
use river_core::room_state::content::{
    ActionContentV1, CategoryContentV1, CategoryEditPayload, DecodedContent, ReplyContentV1,
    TextContentV1, CATEGORY_CONTENT_VERSION, CONTENT_TYPE_ACTION, CONTENT_TYPE_CATEGORY,
    CONTENT_TYPE_EVENT, CONTENT_TYPE_REPLY, CONTENT_TYPE_TEXT, DEFAULT_CATEGORY_COLOR,
    REPLY_CONTENT_VERSION, TEXT_CONTENT_VERSION,
};
use river_core::room_state::member::MemberId;
use river_core::room_state::message::{MessageId, RoomMessageBody};
use std::collections::HashMap;

/// Provided by the "Latest events" route: River's conversation renders its
/// history read-only, without the message composer.
#[derive(Clone, Copy)]
pub struct ReadOnlyHistory;

/// Colors offered for categories.
pub const COLOR_PRESETS: &[(&str, &str)] = &[
    ("#6366f1", "Indigo"),
    ("#8b5cf6", "Violet"),
    ("#ec4899", "Pink"),
    ("#ef4444", "Red"),
    ("#f97316", "Orange"),
    ("#eab308", "Yellow"),
    ("#22c55e", "Green"),
    ("#14b8a6", "Teal"),
    ("#0ea5e9", "Sky"),
    ("#6b7280", "Gray"),
];

/// One post, reply or category as the forum shows it.
#[derive(Clone, PartialEq, Debug)]
pub struct ForumMessage {
    pub id: MessageId,
    pub author_id: MemberId,
    pub author_name: String,
    pub author_hue: Option<u16>,
    pub is_self: bool,
    pub title: String,
    pub text: String,
    pub time: DateTime<Utc>,
    /// The sender's timestamp was in the future and `time` is clamped to now
    pub time_clamped: bool,
    pub edited: bool,
    pub reactions: HashMap<String, Vec<MemberId>>,
    /// The post/reply/category this one answers (for a category: its parent)
    pub parent: Option<MessageId>,
    pub category: Option<CategoryContentV1>,
}

impl ForumMessage {
    pub fn is_category(&self) -> bool {
        self.category.is_some()
    }

    /// Route-safe id
    pub fn id_string(&self) -> String {
        id_string(&self.id)
    }
}

pub fn id_string(id: &MessageId) -> String {
    id.0 .0.to_string()
}

pub fn parse_id(s: &str) -> Option<MessageId> {
    s.parse::<i64>()
        .ok()
        .map(|h| MessageId(freenet_scaffold::util::FastHash(h)))
}

/// Why you can't post, reply or react on a board (`BoardView::post_block_reason`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PostBlock {
    /// Not a member: a member has to invite you (River's `UserNotMember`)
    NotMember,
    /// Banned by the owner's tree
    Banned,
    /// A private board whose current secret hasn't reached this device
    MissingSecret,
    /// This device doesn't hold your private key for the board
    NoKey,
}

/// Everything about the open board the forum views need, read once per render.
#[derive(Clone, PartialEq)]
pub struct BoardView {
    pub owner_vk: ed25519_dalek::VerifyingKey,
    pub self_id: Option<MemberId>,
    /// Your verifying key here, for the not-member notice's "copy your key"
    pub self_vk: Option<ed25519_dalek::VerifyingKey>,
    /// Why you can't post here, if you can't (`post_block_reason`)
    pub post_block: Option<PostBlock>,
    pub is_owner: bool,
    /// Owner or one of the owner's deputies
    pub is_admin: bool,
    pub admins: Vec<MemberId>,
    pub max_title_size: usize,
    pub max_message_size: usize,
    pub messages: Vec<ForumMessage>,
    /// Display names of everyone who reacted to something, for the tooltips
    pub reactor_names: HashMap<MemberId, String>,
    /// The board's state has not arrived from the network yet
    /// (`RoomData::is_awaiting_initial_sync`): show a syncing notice instead
    /// of "No content yet", and offer no compose, category or reply actions.
    pub awaiting_sync: bool,
    /// A public board: anyone can read it through its `?room=` link
    pub is_public: bool,
    /// Edited posts' and replies' versions (`edit_history::revisions`)
    pub revisions: HashMap<MessageId, Vec<edit_history::Revision>>,
    /// The time (ms) of the message River's read marker names, 0 without
    /// one: where `unread` starts a board it has not seen before.
    pub river_read_ms: i64,
    /// The board's name (River's room name), for the breadcrumbs
    pub name: String,
    /// The home-page groups the board index names, in display order, empty
    /// ones included (`layout.rs`)
    pub groups: Vec<BoardGroup>,
    /// Categories' layout from the board index: group and order
    pub layouts: HashMap<MessageId, CategoryLayout>,
    /// What the board index's moderation records do (phase 2): pinned,
    /// announced and closed threads, hidden and trashed posts, purge
    /// notices (`moderation.rs`)
    pub moderation: moderation::BoardModeration,
    /// Phase 3: the approval queue, thread authors' hidden replies, reports
    /// (moderators only), warnings and suspensions (`queue.rs`)
    pub queue: queue::BoardQueue,
    /// Phase 4: the board's polls by message id, counted (`polls.rs`). A
    /// poll is also in `messages`, as the thread or reply it is.
    pub polls: std::collections::BTreeMap<MessageId, polls::PollState>,
    /// Phase 5: restricted categories (their own private rooms) and how each
    /// stands for this client (`category_rooms::Restricted`).
    pub restricted: HashMap<MessageId, crate::category_rooms::Restricted>,
    /// Phase 5: the room each restricted category's posts go to, for the
    /// categories this client reads.
    pub category_room_of: HashMap<MessageId, ed25519_dalek::VerifyingKey>,
    /// Phase 5: posts and replies from a category room, by the room they
    /// live in (replies, edits, reactions and deletes go there).
    pub origin: HashMap<MessageId, ed25519_dalek::VerifyingKey>,
    /// Phase 5: reposts (a moderator's copy of a moved post), by message id.
    pub reposts: HashMap<MessageId, repost::RepostContentV1>,
    /// Phase 6: posts and replies read from the board's archives (the room
    /// pruned them); `current_board` fills it (`crate::archive::augment`).
    pub archived: std::collections::HashSet<MessageId>,
    /// Phase 7: what the board index says about the posts' images: the
    /// public-uploads switch, denied files, and which posts may show theirs
    /// (`crate::files::board_images`).
    pub images: crate::files::BoardImages,
}

/// A home-page group: a heading over the top-level categories that name it
/// (`CategoryLayout::group`). Index-only; it holds no posts.
#[derive(Clone, PartialEq, Debug)]
pub struct BoardGroup {
    pub id: MessageId,
    pub name: String,
    pub description: Option<String>,
    pub order: Option<i32>,
}

/// Sorts by explicit order first (ascending), then the rest in their
/// natural order: what `CategoryLayout::order` promises.
fn order_key(order: Option<i32>) -> (bool, i32) {
    (order.is_none(), order.unwrap_or(0))
}

impl BoardView {
    pub fn board_id(&self) -> String {
        bs58::encode(self.owner_vk.as_bytes()).into_string()
    }

    /// Phase 5: the room a post, reply, edit or reaction about `target`
    /// goes to: a restricted category's room for the category itself and
    /// for everything in it, else the board's room.
    pub fn room_for(&self, target: Option<&MessageId>) -> ed25519_dalek::VerifyingKey {
        target
            .and_then(|t| self.category_room_of.get(t).or_else(|| self.origin.get(t)))
            .copied()
            .unwrap_or(self.owner_vk)
    }

    /// Phase 5: `category` is restricted and this client cannot post in it
    /// (not a member of its room, or not yet).
    pub fn restricted_block(
        &self,
        category: Option<&MessageId>,
    ) -> Option<&crate::category_rooms::Restricted> {
        let r = self.restricted.get(category?)?;
        (!r.readable()).then_some(r)
    }

    /// A reactor's display name (`reactor_names`).
    pub fn member_name(&self, id: &MemberId) -> String {
        self.reactor_names
            .get(id)
            .cloned()
            .unwrap_or_else(|| crate::util::display_name::UNKNOWN_MEMBER.to_string())
    }

    pub fn find(&self, id: &MessageId) -> Option<&ForumMessage> {
        self.messages.iter().find(|m| &m.id == id)
    }

    /// Whether you can post, reply or react here: allowed to
    /// (`post_block_reason`), and synced.
    pub fn can_act(&self) -> bool {
        self.self_id.is_some() && !self.awaiting_sync && self.post_block.is_none()
    }

    /// `Ok` when you may post here, else why not. Says nothing about sync:
    /// see `awaiting_sync`.
    pub fn post_block_reason(&self) -> Result<(), PostBlock> {
        match self.post_block {
            None => Ok(()),
            Some(reason) => Err(reason),
        }
    }

    /// Whether a message with this parent sits at the board root: no parent,
    /// or one that is not on the board (a deleted category, or one `board_view`
    /// ignored, such as a category by an admin who was later removed), so
    /// that its posts don't disappear with it.
    fn at_root(&self, parent: Option<&MessageId>) -> bool {
        parent.is_none_or(|p| self.find(p).is_none())
    }

    /// Whether a message with `parent` is directly under `under` (`None`:
    /// the board root, which also takes orphans, see `at_root`).
    fn is_under(&self, parent: Option<&MessageId>, under: Option<&MessageId>) -> bool {
        match under {
            None => self.at_root(parent),
            Some(_) => parent == under,
        }
    }

    /// Categories directly under `parent`: those the board index orders
    /// first, by their order, then the rest oldest first.
    pub fn categories_in(&self, parent: Option<&MessageId>) -> Vec<ForumMessage> {
        let mut v: Vec<_> = self
            .messages
            .iter()
            .filter(|m| m.is_category() && self.is_under(m.parent.as_ref(), parent))
            .cloned()
            .collect();
        v.sort_by_key(|m| (order_key(self.layout_of(&m.id).order), m.time, m.id.0 .0));
        v
    }

    /// A category's layout (empty when the index gives it none).
    pub fn layout_of(&self, id: &MessageId) -> CategoryLayout {
        self.layouts.get(id).cloned().unwrap_or_default()
    }

    /// The top-level categories by home-page group: every group in order
    /// (an empty one too), then the categories in no group, or in a group
    /// that does not exist, under `None`. Without groups, one `None` entry.
    pub fn grouped_top_level(&self) -> Vec<(Option<BoardGroup>, Vec<ForumMessage>)> {
        let top = self.categories_in(None);
        let mut out: Vec<(Option<BoardGroup>, Vec<ForumMessage>)> = self
            .groups
            .iter()
            .map(|g| {
                let members = top
                    .iter()
                    .filter(|c| self.layout_of(&c.id).group.as_ref() == Some(&g.id))
                    .cloned()
                    .collect();
                (Some(g.clone()), members)
            })
            .collect();
        let rest: Vec<ForumMessage> = top
            .into_iter()
            .filter(|c| {
                self.layout_of(&c.id)
                    .group
                    .is_none_or(|g| !self.groups.iter().any(|x| x.id == g))
            })
            .collect();
        if !rest.is_empty() || out.is_empty() {
            out.push((None, rest));
        }
        out
    }

    /// Posts (newest first) directly under `category` (`None`: top level).
    pub fn posts_in(&self, category: Option<&MessageId>) -> Vec<ForumMessage> {
        let mut v: Vec<_> = self
            .messages
            .iter()
            // A reply to a post is not a post; a reply to a category is, and
            // so is one whose parent is gone (`at_root`).
            .filter(|m| !m.is_category() && self.is_under(m.parent.as_ref(), category))
            .cloned()
            .collect();
        // Pinned threads first (phase 2), then newest first.
        v.sort_by_key(|m| (!self.is_pinned(&m.id), std::cmp::Reverse(m.time)));
        v
    }

    /// A thread pinned by the board index's moderation.
    pub fn is_pinned(&self, id: &MessageId) -> bool {
        self.moderation.pinned.contains(id)
    }

    /// A thread closed by the board index's moderation: no new replies.
    pub fn is_closed(&self, id: &MessageId) -> bool {
        self.moderation.closed.contains(id)
    }

    /// Announced threads (shown above every list), newest first.
    pub fn announcements(&self) -> Vec<ForumMessage> {
        let mut v: Vec<ForumMessage> = self
            .moderation
            .announced
            .iter()
            .filter_map(|id| self.find(id).cloned())
            .collect();
        v.sort_by_key(|m| std::cmp::Reverse(m.time));
        v
    }

    /// Purge notices shown under `category` (`None`: the root).
    pub fn notices_in(&self, category: Option<&MessageId>) -> Vec<moderation::PurgeNotice> {
        self.moderation
            .notices
            .iter()
            .filter(|n| self.is_under(n.category.as_ref(), category))
            .cloned()
            .collect()
    }

    /// Replies (oldest first) to `id`.
    pub fn replies_to(&self, id: &MessageId) -> Vec<ForumMessage> {
        let mut v: Vec<_> = self
            .messages
            .iter()
            .filter(|m| !m.is_category() && m.parent.as_ref() == Some(id))
            .cloned()
            .collect();
        v.sort_by_key(|m| m.time);
        v
    }

    /// The category chain from the root down to `id` (inclusive).
    pub fn category_path(&self, id: &MessageId) -> Vec<ForumMessage> {
        let mut chain = Vec::new();
        let mut cur = self.find(id).filter(|m| m.is_category());
        while let Some(cat) = cur {
            if chain.iter().any(|c: &ForumMessage| c.id == cat.id) {
                break; // a parent cycle
            }
            chain.push(cat.clone());
            cur = cat
                .parent
                .as_ref()
                .and_then(|p| self.find(p))
                .filter(|m| m.is_category());
        }
        chain.reverse();
        chain
    }
}

/// Read the open board. `None` when no board is open or the signals are busy
/// (then a nudge re-renders, per dioxus-signal-safety.md).
pub fn current_board() -> Option<BoardView> {
    crate::util::signal_guard::anchor();
    let key = match CURRENT_ROOM.try_read() {
        Ok(c) => c.owner_key?,
        Err(_) => {
            crate::util::signal_guard::schedule_nudge();
            return None;
        }
    };
    let rooms = match ROOMS.try_read() {
        Ok(r) => r,
        Err(_) => {
            crate::util::signal_guard::schedule_nudge();
            return None;
        }
    };
    let index = crate::board_index::index_for(&key);
    // Phase 6: the board's archives, read into copies of the rooms.
    let archives = crate::archive::archives_for(&key);
    let restricted: std::collections::BTreeSet<MessageId> = index
        .as_ref()
        .map(|ix| ix.view.category_rooms.keys().cloned().collect())
        .unwrap_or_default();
    let augment = |room: &RoomData, category: Option<&MessageId>| {
        archives.as_ref().and_then(|a| {
            crate::archive::augment(
                room,
                &crate::archive::slots_for_room(a, &restricted, category),
            )
        })
    };
    // Phase 5: the category rooms this client holds for the board.
    let extra: Vec<(
        &RoomData,
        Option<std::sync::Arc<(RoomData, std::collections::HashSet<MessageId>)>>,
    )> = index
        .as_ref()
        .map(|ix| {
            ix.view
                .category_rooms
                .iter()
                .filter_map(|(cat, c)| {
                    rooms
                        .map
                        .get(&c.room_owner.0)
                        .map(|r| (r, augment(r, Some(cat))))
                })
                .collect()
        })
        .unwrap_or_default();
    let extra_refs: Vec<&RoomData> = extra
        .iter()
        .map(|(r, a)| a.as_ref().map_or(*r, |a| &a.0))
        .collect();
    let room = rooms.map.get(&key)?;
    let board_aug = augment(room, None);
    let mut b = board_view_merged(
        board_aug.as_ref().map_or(room, |a| &a.0),
        index.as_deref(),
        &extra_refs,
    );
    for a in board_aug
        .iter()
        .chain(extra.iter().filter_map(|(_, a)| a.as_ref()))
    {
        b.archived.extend(a.1.iter().cloned());
    }
    Some(b)
}

/// The category rooms of `index`'s board that `rooms` holds (phase 5), for
/// [`board_view_merged`].
pub fn held_category_rooms<'a>(
    rooms: &'a crate::room_data::Rooms,
    index: Option<&crate::board_index::BoardIndex>,
) -> Vec<&'a RoomData> {
    index
        .map(|ix| {
            ix.view
                .category_rooms
                .values()
                .filter_map(|c| rooms.map.get(&c.room_owner.0))
                .collect()
        })
        .unwrap_or_default()
}

/// The board as the forum shows it: a pure function of the room and its
/// board index (`None`: no index, the room alone). Categories are the room's
/// ∪ the index's, by category id: where the index names a category, its
/// winning record decides the content (name, description, icon, color,
/// parent) and a retired one is hidden; a category only the index holds
/// (pruned from the room) is added. The result does not depend on the order
/// of the room's messages or of the index's records
/// (`board_view_is_order_independent`).
pub fn board_view(room: &RoomData, index: Option<&crate::board_index::BoardIndex>) -> BoardView {
    board_view_merged(room, index, &[])
}

/// [`board_view`] with the board's category rooms this client holds
/// (phase 5): the posts of each restricted category this client reads are
/// filed under it (a thread there is a top-level message of its room), the
/// room owner's posts are the board owner's, and authors are named from the
/// board's room when the category room does not name them. A category this
/// client does not read shows its name only (`BoardView::restricted`).
pub fn board_view_merged(
    room: &RoomData,
    index: Option<&crate::board_index::BoardIndex>,
    category_rooms: &[&RoomData],
) -> BoardView {
    let state = &room.room_state;
    let config = &state.configuration.configuration;
    let owner_id = MemberId::from(&room.owner_vk);
    let admins = state.member_info.deputies_of(owner_id).to_vec();
    let self_id = room.self_member_id();
    let salt = crate::avatar_salt::salt_for_render(&room.owner_vk.to_bytes());
    let name_of = |id: MemberId| {
        state
            .member_info
            .canonical(id)
            .map(|info| {
                crate::util::display_name::display_nickname(
                    &info.member_info.preferred_nickname,
                    &room.secrets,
                )
            })
            .unwrap_or_else(|| crate::util::display_name::UNKNOWN_MEMBER.to_string())
    };
    let messages_state = &state.recent_messages;
    // Edited posts' versions, replayed in the room's (time, id) order, so the
    // shown version does not depend on the order of the message list.
    let mut revisions = edit_history::revisions(room);
    // FreeTalk's room records (phase 3 and 4), and the polls they count.
    let mut records = room_records::collect(room);
    let mut polls = polls::board_polls(room, &records, self_id, config.effective_max_title_size());
    let mut reposts: HashMap<MessageId, repost::RepostContentV1> = HashMap::new();
    let mut messages: Vec<ForumMessage> = messages_state
        .display_messages()
        .filter_map(|msg| {
            let id = msg.id();
            let author = msg.message.author;
            // A poll is a post or reply in its own content type (phase 4):
            // its current version gives the title and text, never River's
            // edits.
            let poll = polls.get(&id);
            // Phase 5: a repost (a moderator's copy of a moved post) is a
            // post or reply of its own type, never edited by River's edits.
            let moved = repost::decode(&msg.message.content, &room.secrets);
            let content = match (poll, &moved) {
                (Some(p), _) => DecodedContent::Text(TextContentV1::with_title(
                    p.spec.title.clone(),
                    p.spec.question.clone(),
                )),
                (None, Some(r)) => {
                    DecodedContent::Text(TextContentV1::with_title(r.title.clone(), r.text.clone()))
                }
                (None, None) => open_content(&msg.message.content, &room.secrets)?,
            };
            let (title, text, parent, category) = match content {
                DecodedContent::Text(t) if poll.is_some() => {
                    (t.title, t.text, poll.and_then(|p| p.parent.clone()), None)
                }
                DecodedContent::Text(t) if moved.is_some() => (
                    t.title,
                    t.text,
                    moved.as_ref().and_then(|r| r.parent.clone()),
                    None,
                ),
                DecodedContent::Text(t) => (t.title, t.text, None, None),
                DecodedContent::Reply(r) => (r.title, r.text, Some(r.target_message_id), None),
                DecodedContent::Category(c) => {
                    // Only the owner and admins may create categories.
                    if author != owner_id && !admins.contains(&author) {
                        return None;
                    }
                    let c = match messages_state.edited_category(&id, &admins) {
                        Some(e) => CategoryContentV1 {
                            name: e.new_name.clone(),
                            description: e.new_description.clone(),
                            icon: e.new_icon.clone(),
                            color: e.new_color.clone(),
                            parent_category_id: c.parent_category_id,
                        },
                        None => c,
                    };
                    (
                        c.name.clone(),
                        c.description.clone().unwrap_or_default(),
                        c.parent_category_id.clone(),
                        Some(c),
                    )
                }
                _ => return None,
            };
            let (title, text) = match revisions.get(&id).and_then(|v| v.last()) {
                _ if poll.is_some() || moved.is_some() => (title, text),
                // The newest version (titles already held to the contract's rule).
                Some(latest) => (latest.title.clone(), latest.text.clone()),
                None => {
                    let text = messages_state
                        .actions_state
                        .edited_content
                        .get(&id)
                        .cloned()
                        .unwrap_or(text);
                    // The contract checks titles on posts, not on edits
                    // (actions are applied by readers), so an edited title is
                    // held to the same rule here.
                    let max_title = config.effective_max_title_size();
                    let title = messages_state
                        .edited_title(&id)
                        .filter(|t| title_is_valid(t, max_title))
                        .map(str::to_string)
                        .unwrap_or(title);
                    (title, text)
                }
            };
            let author_hue = salt.and_then(|salt| {
                crate::components::conversation::avatar::member_vk_bytes(
                    state,
                    &room.owner_vk,
                    author,
                )
                .map(|vk| crate::components::conversation::avatar::display_hue(&salt, &vk))
            });
            let now = Utc::now();
            let raw_time = crate::util::utc_datetime(msg.message.time);
            let time_clamped = raw_time > now;
            let time = raw_time.min(now);
            if let Some(r) = moved {
                reposts.insert(id.clone(), r);
            }
            Some(ForumMessage {
                // Only an edit `edited_category` applies counts: anyone can
                // send a category edit, but readers ignore unauthorized ones.
                edited: poll.map_or(messages_state.is_edited(&id), |p| p.edited)
                    || (category.is_some()
                        && messages_state.edited_category(&id, &admins).is_some()),
                reactions: messages_state.reactions(&id).cloned().unwrap_or_default(),
                id,
                author_id: author,
                author_name: name_of(author),
                author_hue,
                is_self: Some(author) == self_id,
                title,
                text,
                time,
                time_clamped,
                parent,
                category,
            })
        })
        .collect();
    // Phase 5: restricted categories, and the posts of those this client
    // reads, from their own rooms.
    let mut restricted = HashMap::new();
    let mut sub_author_hidden = std::collections::BTreeMap::new();
    let mut sub_author_moderated = std::collections::BTreeSet::new();
    let mut category_room_of = HashMap::new();
    let mut origin = HashMap::new();
    if let Some(ix) = index {
        let me = room.self_verifying_key();
        for (category, c) in &ix.view.category_rooms {
            let held = category_rooms
                .iter()
                .find(|r| r.owner_vk == c.room_owner.0)
                .copied();
            let st = crate::category_rooms::restricted_state(
                &ix.view,
                category,
                me.as_ref(),
                &room.owner_vk,
                held,
            );
            if let (true, Some(croom)) = (st.readable(), held) {
                category_room_of.insert(category.clone(), croom.owner_vk);
                let sub = board_view(croom, None);
                let local: std::collections::HashSet<MessageId> =
                    sub.messages.iter().map(|m| m.id.clone()).collect();
                for mut m in sub.messages.into_iter().filter(|m| !m.is_category()) {
                    if m.parent.as_ref().is_none_or(|p| !local.contains(p)) {
                        m.parent = Some(category.clone());
                    }
                    let author = crate::category_rooms::board_author(
                        m.author_id,
                        &croom.owner_vk,
                        &room.owner_vk,
                    );
                    if author != m.author_id
                        || m.author_name == crate::util::display_name::UNKNOWN_MEMBER
                    {
                        m.author_id = author;
                        m.author_name = name_of(author);
                    }
                    m.is_self = Some(m.author_id) == self_id;
                    for who in m.reactions.values_mut() {
                        for r in who.iter_mut() {
                            *r = crate::category_rooms::board_author(
                                *r,
                                &croom.owner_vk,
                                &room.owner_vk,
                            );
                        }
                    }
                    origin.insert(m.id.clone(), croom.owner_vk);
                    messages.push(m);
                }
                revisions.extend(sub.revisions);
                polls.extend(sub.polls);
                reposts.extend(sub.reposts);
                // Leftovers: the category room's FreeTalk records. Its
                // thread authors' moderation applied in its own view (the
                // threads are all its own) and is carried over; its reports
                // are read with the board's (they need the board index),
                // their authors as the board knows them.
                let theirs = room_records::collect(croom);
                records
                    .reports
                    .extend(theirs.reports.into_iter().map(|mut r| {
                        r.author = crate::category_rooms::board_author(
                            r.author,
                            &croom.owner_vk,
                            &room.owner_vk,
                        );
                        r
                    }));
                sub_author_hidden.extend(sub.queue.author_hidden);
                sub_author_moderated.extend(sub.queue.author_moderated);
            }
            restricted.insert(category.clone(), st);
        }
    }
    // In the (time, id) order `room_records::collect` gives, across rooms.
    records.sort();
    // Leftovers: the room's own category tree, before the index applies,
    // so a moderation record's power is judged on the tree at its position.
    let room_categories = moderation::board_posts(&messages).categories;
    let (groups, layouts) = match index {
        Some(index) => apply_index(
            &mut messages,
            index,
            self_id,
            &name_of,
            salt.as_ref(),
            &room.secrets,
        ),
        None => (Vec::new(), HashMap::new()),
    };
    break_category_cycles(&mut messages);
    let is_public = config.privacy_mode == river_core::room_state::privacy::PrivacyMode::Public;
    let moderation = match index {
        Some(index) => {
            let mut posts = moderation::board_posts(&messages);
            posts.room_categories = room_categories;
            let view = crate::board_index::moderation_for(index, &posts);
            // Leftovers: a private board's titles and notices are sealed to
            // the room; open them with its secrets.
            let view = if is_public {
                view
            } else {
                std::sync::Arc::new(sealed::open_view(&view, index, &room.secrets))
            };
            moderation::apply(&mut messages, view)
        }
        None => moderation::BoardModeration::default(),
    };
    let queue = {
        let member_key = |id: MemberId| {
            crate::components::conversation::avatar::member_vk_bytes(state, &room.owner_vk, id)
                .and_then(|b| ed25519_dalek::VerifyingKey::from_bytes(&b).ok())
                .map(freetalk_index_core::Key)
        };
        queue::apply(
            &mut messages,
            queue::QueueInputs {
                index,
                moderation: moderation.view.as_deref(),
                moderated: layouts
                    .iter()
                    .filter(|(_, l)| l.moderated)
                    .map(|(id, _)| id.clone())
                    .collect(),
                records,
                self_id,
                self_sk: room.signing_key(),
                public: is_public,
                secrets: &room.secrets,
                member_key: &member_key,
                name_of: &name_of,
                banned: state.bans.0.iter().map(|b| b.ban.banned_user).collect(),
            },
        )
    };
    let mut queue = queue;
    queue.author_hidden.extend(sub_author_hidden);
    queue.author_moderated.extend(sub_author_moderated);
    for m in &mut messages {
        for who in m.reactions.values_mut() {
            who.sort();
        }
    }
    messages.sort_by_key(|m| (m.time, m.id.0 .0));
    let reactor_names = messages
        .iter()
        .flat_map(|m| m.reactions.values().flatten())
        .map(|id| (*id, name_of(*id)))
        .collect();
    // Phase 7: images, judged by the index (crate::files).
    let images = {
        let member_key = |id: MemberId| {
            crate::components::conversation::avatar::member_vk_bytes(state, &room.owner_vk, id)
                .and_then(|b| ed25519_dalek::VerifyingKey::from_bytes(&b).ok())
                .map(freetalk_index_core::Key)
        };
        crate::files::board_images(
            &messages,
            crate::files::ImageInputs {
                owner: room.owner_vk,
                admins: &admins,
                index: index.map(|ix| &ix.view),
                member_key: &member_key,
            },
        )
    };
    BoardView {
        owner_vk: room.owner_vk,
        self_id,
        self_vk: room.self_verifying_key(),
        post_block: post_block(room),
        is_owner: self_id == Some(owner_id),
        is_admin: self_id.is_some_and(|id| id == owner_id || admins.contains(&id)),
        admins,
        max_title_size: config.effective_max_title_size(),
        max_message_size: config.max_message_size,
        messages,
        reactor_names,
        awaiting_sync: room.is_awaiting_initial_sync(),
        is_public,
        revisions,
        river_read_ms: river_read_ms(room),
        name: room.display_name(),
        groups,
        layouts,
        moderation,
        queue,
        polls,
        restricted,
        category_room_of,
        origin,
        reposts,
        archived: Default::default(),
        images,
    }
}

/// A category whose parent chain loops (the index can name any parent)
/// would be under nothing and vanish: the loop's category with the lowest id
/// moves to the top level. Deterministic, so every reader shows the same.
fn break_category_cycles(messages: &mut [ForumMessage]) {
    let parent_of: HashMap<MessageId, Option<MessageId>> = messages
        .iter()
        .filter(|m| m.is_category())
        .map(|m| (m.id.clone(), m.parent.clone()))
        .collect();
    let mut cut: std::collections::HashSet<MessageId> = std::collections::HashSet::new();
    for start in parent_of.keys() {
        let mut seen = vec![start.clone()];
        let mut cur = parent_of.get(start).cloned().flatten();
        while let Some(p) = cur {
            if !parent_of.contains_key(&p) || cut.contains(&p) {
                break;
            }
            if let Some(pos) = seen.iter().position(|s| *s == p) {
                let lowest = seen[pos..]
                    .iter()
                    .min_by_key(|id| id.0 .0)
                    .cloned()
                    .expect("a loop has members");
                cut.insert(lowest);
                break;
            }
            seen.push(p.clone());
            cur = parent_of.get(&p).cloned().flatten();
        }
    }
    for m in messages.iter_mut().filter(|m| cut.contains(&m.id)) {
        m.parent = None;
    }
}

/// The (clamped) time of the message River's read marker names; 0 without
/// a marker, or with one no longer held.
fn river_read_ms(room: &RoomData) -> i64 {
    let Some(marker) = room.last_read_message_id.as_ref() else {
        return 0;
    };
    room.room_state
        .recent_messages
        .messages
        .iter()
        .find(|m| &m.id() == marker)
        .map(|m| {
            crate::util::utc_datetime(m.message.time)
                .min(Utc::now())
                .timestamp_millis()
        })
        .unwrap_or(0)
}

/// Folds the board index's categories into the room's (`board_view`).
/// Returns the board's home-page groups, in display order, and the
/// categories' layouts.
fn apply_index(
    messages: &mut Vec<ForumMessage>,
    index: &crate::board_index::BoardIndex,
    self_id: Option<MemberId>,
    name_of: &dyn Fn(MemberId) -> String,
    salt: Option<&[u8; 32]>,
    secrets: &HashMap<u32, [u8; 32]>,
) -> (Vec<BoardGroup>, HashMap<MessageId, CategoryLayout>) {
    // Leftovers: a private board's index categories carry their content
    // sealed to the room (`forum::sealed`); open them first.
    let opened = sealed::open_categories(index, secrets);
    let categories = opened.as_ref().unwrap_or(&index.view.categories);
    let is_group = |v: &freetalk_index_core::CategoryView| {
        v.content.is_some() && v.layout.as_ref().is_some_and(|l| l.is_group)
    };
    let mut groups: Vec<BoardGroup> = categories
        .iter()
        .filter(|(_, v)| is_group(v))
        .filter_map(|(id, v)| {
            let c = v.content.as_ref()?;
            Some(BoardGroup {
                id: id.clone(),
                name: c.name.clone(),
                description: c.description.clone(),
                order: v.layout.as_ref().and_then(|l| l.order),
            })
        })
        .collect();
    groups.sort_by(|a, b| {
        (order_key(a.order), &a.name, a.id.0 .0).cmp(&(order_key(b.order), &b.name, b.id.0 .0))
    });
    let layouts: HashMap<MessageId, CategoryLayout> = categories
        .iter()
        .filter(|(_, v)| v.content.is_some() && !is_group(v))
        .filter_map(|(id, v)| Some((id.clone(), v.layout.clone()?)))
        .collect();
    // Overrides and retirements of categories the room holds.
    messages.retain_mut(|m| {
        if !m.is_category() {
            return true;
        }
        let Some(v) = categories.get(&m.id) else {
            return true;
        };
        if is_group(v) {
            return false;
        }
        match &v.content {
            None => false,
            Some(c) => {
                if m.category.as_ref() != Some(c) {
                    m.edited = true;
                }
                set_category(m, c);
                true
            }
        }
    });
    // Categories only the index holds. Their time (for ordering) is the
    // oldest message filed under them, else the epoch: the index has no time.
    let mut oldest_child: HashMap<MessageId, DateTime<Utc>> = HashMap::new();
    for m in messages.iter() {
        if let Some(p) = &m.parent {
            let t = oldest_child.entry(p.clone()).or_insert(m.time);
            *t = (*t).min(m.time);
        }
    }
    let held: std::collections::HashSet<MessageId> =
        messages.iter().map(|m| m.id.clone()).collect();
    for (id, v) in categories {
        let Some(c) = &v.content else { continue };
        if held.contains(id) || is_group(v) {
            continue;
        }
        let signer = index.signer_of(&v.record).unwrap_or(index.owner);
        let author = MemberId::from(&signer);
        let mut m = ForumMessage {
            id: id.clone(),
            author_id: author,
            author_name: name_of(author),
            author_hue: salt.map(|salt| {
                crate::components::conversation::avatar::display_hue(salt, signer.as_bytes())
            }),
            is_self: Some(author) == self_id,
            title: String::new(),
            text: String::new(),
            time: oldest_child
                .get(id)
                .copied()
                .unwrap_or(DateTime::<Utc>::UNIX_EPOCH),
            time_clamped: false,
            edited: false,
            reactions: HashMap::new(),
            parent: None,
            category: None,
        };
        set_category(&mut m, c);
        messages.push(m);
    }
    (groups, layouts)
}

fn set_category(m: &mut ForumMessage, c: &CategoryContentV1) {
    m.title = c.name.clone();
    m.text = c.description.clone().unwrap_or_default();
    m.parent = c.parent_category_id.clone();
    m.category = Some(c.clone());
}

/// The same checks as River's composer (`conversation.rs`, `can_participate`
/// and `missing_room_secret`).
fn post_block(room: &RoomData) -> Option<PostBlock> {
    use crate::room_data::SendMessageError;
    match room.can_participate() {
        Ok(()) if room.missing_room_secret() => Some(PostBlock::MissingSecret),
        Ok(()) => None,
        Err(SendMessageError::UserNotMember) => Some(PostBlock::NotMember),
        Err(SendMessageError::UserBanned) => Some(PostBlock::Banned),
        Err(SendMessageError::IdentityUnavailable) => Some(PostBlock::NoKey),
    }
}

/// Decode a message body, opening it with the room secrets if it is private.
fn open_content(
    body: &RoomMessageBody,
    secrets: &HashMap<u32, [u8; 32]>,
) -> Option<DecodedContent> {
    match body {
        RoomMessageBody::Public { .. } => body.decode_content(),
        RoomMessageBody::Private {
            content_type,
            ciphertext,
            nonce,
            secret_version,
            ..
        } => {
            let secret = secrets.get(secret_version)?;
            let plain =
                crate::util::ecies::decrypt_with_symmetric_key(secret, ciphertext, nonce).ok()?;
            match *content_type {
                CONTENT_TYPE_TEXT => TextContentV1::decode(&plain).ok().map(DecodedContent::Text),
                CONTENT_TYPE_REPLY => ReplyContentV1::decode(&plain)
                    .ok()
                    .map(DecodedContent::Reply),
                CONTENT_TYPE_CATEGORY => CategoryContentV1::decode(&plain)
                    .ok()
                    .map(DecodedContent::Category),
                CONTENT_TYPE_ACTION | CONTENT_TYPE_EVENT => None,
                _ => None,
            }
        }
    }
}

/// The contract's post-title rule: at most `max` bytes, no line breaks.
pub use freetalk_client::records::title_is_valid;

/// Normalize a category icon to its first grapheme cluster; empty -> None.
pub fn normalize_icon(icon: &str) -> Option<String> {
    use unicode_segmentation::UnicodeSegmentation;
    icon.trim().graphemes(true).next().map(str::to_string)
}

/// Whether an icon is empty or exactly one grapheme cluster (one emoji).
pub fn icon_is_valid(icon: &str) -> bool {
    use unicode_segmentation::UnicodeSegmentation;
    icon.trim().graphemes(true).count() <= 1
}

/// A board's room data, read without holding the borrow.
fn room_snapshot(owner: &ed25519_dalek::VerifyingKey) -> Option<RoomData> {
    match ROOMS.try_read() {
        Ok(rooms) => rooms.map.get(owner).cloned(),
        Err(_) => {
            warn!("Forum: ROOMS busy; action dropped");
            None
        }
    }
}

/// The open board's owner key.
fn current_owner() -> Option<ed25519_dalek::VerifyingKey> {
    CURRENT_ROOM.try_read().ok()?.owner_key
}

/// Phase 5: the room an action about `target` goes to on the open board:
/// a restricted category's room for it and everything in it, else the
/// board's room.
fn route(target: Option<&MessageId>) -> Option<ed25519_dalek::VerifyingKey> {
    match current_board() {
        Some(b) => Some(b.room_for(target)),
        None => current_owner(),
    }
}

/// Queue a body on `owner`'s outbox, and track it in the feedback layer
/// (`feedback.rs`, as record `replaces` on a Retry). `seal` builds the
/// private body, `public` the public one. `Err` says why it could not be
/// queued, in words a dialog can show.
fn submit(
    owner: ed25519_dalek::VerifyingKey,
    kind: PendingKind,
    public: RoomMessageBody,
    seal: SealInput,
    action: feedback::ForumAction,
    replaces: Option<u64>,
) -> Result<(), String> {
    let Some(room) = room_snapshot(&owner) else {
        return Err("No board is open.".into());
    };
    let Some(identity) = ActionIdentity::of(&room) else {
        warn!("Forum: no identity for this board");
        return Err("This device doesn't hold your key for this board.".into());
    };
    let body = match action_secret(&room) {
        None => (public, None),
        Some(Some((secret, version))) => (seal.seal(&secret, version), Some(seal)),
        Some(None) => {
            warn!("Forum: private board secret not on this device");
            return Err("This private board's key hasn't reached this device yet.".into());
        }
    };
    let (len, max) = (
        body.0.content_len(),
        room.room_state.configuration.configuration.max_message_size,
    );
    if len > max {
        warn!("Forum: message over max_message_size dropped");
        return Err(format!(
            "It is too long: {len} bytes, and this board allows {max}."
        ));
    }
    let Some(message) = unsigned_message(owner, &identity, body) else {
        return Err("The message could not be encoded.".into());
    };
    let (author, time) = (message.0.author, message.0.time);
    crate::util::defer(move || {
        let entry = outbox_commit::submit_now(
            owner,
            kind,
            identity.author_vk,
            vec![message],
            identity.fallback_key,
        );
        feedback::track_now(owner, action, entry, author, vec![time], replaces);
    });
    Ok(())
}

/// Perform `action` on `owner`'s board (a Retry from the feedback layer, or
/// the first attempt). `replaces`: the feedback record a Retry continues.
pub fn perform(
    owner: ed25519_dalek::VerifyingKey,
    action: feedback::ForumAction,
    replaces: Option<u64>,
) -> Result<(), String> {
    use feedback::ForumAction as A;
    match action.clone() {
        A::Post {
            title,
            text,
            reply_to,
            ..
        } => {
            let author_name = room_snapshot(&owner)
                .and_then(|r| Some(own_display_name(&r, &r.self_verifying_key()?)))
                .unwrap_or_default();
            let kind = PendingKind::Send {
                text: text.clone(),
                author_name,
            };
            match reply_to {
                None => {
                    let content = TextContentV1::with_title(title, text);
                    submit(
                        owner,
                        kind,
                        RoomMessageBody::public_raw(
                            CONTENT_TYPE_TEXT,
                            TEXT_CONTENT_VERSION,
                            content.encode(),
                        ),
                        SealInput::Raw(CONTENT_TYPE_TEXT, TEXT_CONTENT_VERSION, content.encode()),
                        action,
                        replaces,
                    )
                }
                Some(target) => {
                    // The quote snapshot is never rendered (freenet/river#482): send it empty.
                    let content = ReplyContentV1::new(text, target, String::new(), String::new())
                        .with_title(title);
                    submit(
                        owner,
                        kind,
                        RoomMessageBody::public_raw(
                            CONTENT_TYPE_REPLY,
                            REPLY_CONTENT_VERSION,
                            content.encode(),
                        ),
                        SealInput::Raw(CONTENT_TYPE_REPLY, REPLY_CONTENT_VERSION, content.encode()),
                        action,
                        replaces,
                    )
                }
            }
        }
        A::Category {
            name,
            description,
            icon,
            color,
            parent,
        } => {
            let color = if color.is_empty() {
                DEFAULT_CATEGORY_COLOR.to_string()
            } else {
                color
            };
            let content = CategoryContentV1::new(name.clone(), description, color)
                .with_icon(icon)
                .with_parent(parent);
            submit(
                owner,
                PendingKind::Send {
                    text: name,
                    author_name: String::new(),
                },
                RoomMessageBody::category(content.clone()),
                SealInput::Raw(
                    CONTENT_TYPE_CATEGORY,
                    CATEGORY_CONTENT_VERSION,
                    content.encode(),
                ),
                action,
                replaces,
            )
        }
        A::Edit {
            target,
            title,
            text,
        } => send_action(
            owner,
            "edit",
            vec![PendingEffect::Edit {
                target: target.clone(),
                text: text.clone(),
            }],
            ActionContentV1::edit_with_title(target, title, text),
            action,
            replaces,
        ),
        A::CategoryEdit { target, edit } => send_action(
            owner,
            "edit",
            Vec::new(),
            ActionContentV1::edit_category(target, edit),
            action,
            replaces,
        ),
        A::Delete { target } => send_action(
            owner,
            "delete",
            vec![PendingEffect::Delete {
                target: target.clone(),
            }],
            ActionContentV1::delete(target),
            action,
            replaces,
        ),
        A::Reaction {
            target,
            emoji,
            remove,
        } => {
            let (effect, content) = if remove {
                (
                    PendingEffect::Unreact {
                        target: target.clone(),
                        emoji: emoji.clone(),
                    },
                    ActionContentV1::remove_reaction(target, emoji),
                )
            } else {
                (
                    PendingEffect::React {
                        target: target.clone(),
                        emoji: emoji.clone(),
                    },
                    ActionContentV1::reaction(target, emoji),
                )
            };
            send_action(owner, "reaction", vec![effect], content, action, replaces)
        }
        A::Record {
            label,
            content_type,
            data,
            ..
        } => {
            let (public, seal) = room_records::bodies(content_type, data);
            submit(
                owner,
                PendingKind::Action {
                    label,
                    effects: Vec::new(),
                },
                public,
                seal,
                action,
                replaces,
            )
        }
        A::IndexWrite { .. } => {
            crate::board_index::sync::push_now(&owner);
            Ok(())
        }
    }
}

/// Sends a FreeTalk record (phase 3: `room_records`) to the open board.
pub fn send_record(
    label: &'static str,
    content_type: u32,
    data: Vec<u8>,
    about: MessageId,
) -> Result<(), String> {
    let owner = route(Some(&about)).ok_or("No board is open.")?;
    perform(
        owner,
        feedback::ForumAction::Record {
            label,
            content_type,
            data,
            about: Some(about),
        },
        None,
    )
}

/// Files a poll under `parent` (a category, post or reply; `None`: the
/// board root) on the open board (phase 4).
pub fn send_poll(parent: Option<MessageId>, poll: polls::PollSpec) -> Result<(), String> {
    let owner = route(parent.as_ref()).ok_or("No board is open.")?;
    let content = polls::PollContentV1 {
        parent: parent.clone(),
        poll,
    };
    perform(
        owner,
        feedback::ForumAction::Record {
            label: "poll",
            content_type: polls::CONTENT_TYPE_POLL,
            data: content.encode(),
            about: parent,
        },
        None,
    )
}

/// Votes on `poll`'s version `version` (no `choices`: withdraws the vote).
pub fn send_vote(poll: MessageId, version: MessageId, choices: Vec<u32>) -> Result<(), String> {
    let label = if choices.is_empty() {
        "vote withdrawal"
    } else {
        "vote"
    };
    let content = polls::VoteContentV1 {
        poll: poll.clone(),
        version,
        choices,
    };
    send_record(label, polls::CONTENT_TYPE_VOTE, content.encode(), poll)
}

/// Edits or closes your `poll`.
pub fn send_poll_change(poll: MessageId, change: polls::PollChange) -> Result<(), String> {
    let label = match change {
        polls::PollChange::Edit { .. } => "poll edit",
        polls::PollChange::Close { .. } => "poll close",
        polls::PollChange::ClosePage { .. } => "poll close page",
    };
    let content = polls::PollChangeContentV1 {
        poll: poll.clone(),
        change,
    };
    send_record(
        label,
        polls::CONTENT_TYPE_POLL_CHANGE,
        content.encode(),
        poll,
    )
}

/// Post (reply_to `None`), reply, or post into a category, on the open board.
pub fn send_post(title: String, text: String, reply_to: Option<MessageId>) -> Result<(), String> {
    if let Some(r) = current_board().and_then(|b| b.restricted_block(reply_to.as_ref()).cloned()) {
        return Err(r.notice().to_string());
    }
    let owner = route(reply_to.as_ref()).ok_or("No board is open.")?;
    // A reply answers a post or reply; a "reply" to a category is a post in it.
    let is_reply = match &reply_to {
        Some(t) => current_board()
            .and_then(|b| b.find(t).map(|m| !m.is_category()))
            .unwrap_or(true),
        None => false,
    };
    perform(
        owner,
        feedback::ForumAction::Post {
            title,
            text,
            reply_to,
            is_reply,
        },
        None,
    )
}

pub fn send_category(
    name: String,
    description: Option<String>,
    icon: Option<String>,
    color: String,
    parent: Option<MessageId>,
) -> Result<(), String> {
    let owner = current_owner().ok_or("No board is open.")?;
    perform(
        owner,
        feedback::ForumAction::Category {
            name,
            description,
            icon,
            color,
            parent,
        },
        None,
    )
}

fn send_action(
    owner: ed25519_dalek::VerifyingKey,
    label: &'static str,
    effects: Vec<PendingEffect>,
    content: ActionContentV1,
    action: feedback::ForumAction,
    replaces: Option<u64>,
) -> Result<(), String> {
    let public = action_body(content.clone(), None).map(|(b, _)| b);
    match public {
        Some(public) => submit(
            owner,
            PendingKind::Action { label, effects },
            public,
            SealInput::Action(content),
            action,
            replaces,
        ),
        None => Err("The action could not be encoded.".into()),
    }
}

pub fn edit_post(target: MessageId, title: String, text: String) -> Result<(), String> {
    let owner = route(Some(&target)).ok_or("No board is open.")?;
    perform(
        owner,
        feedback::ForumAction::Edit {
            target,
            title,
            text,
        },
        None,
    )
}

pub fn edit_category(target: MessageId, edit: CategoryEditPayload) -> Result<(), String> {
    let owner = current_owner().ok_or("No board is open.")?;
    // The board index holds the category too, and wins where it does
    // (`board_view`), so the edit goes there as well (written once this
    // client may: owner, admin or a ManageCategories grant).
    if let Some(board) = current_board() {
        if let Some(c) = board.find(&target).and_then(|m| m.category.clone()) {
            let content = CategoryContentV1 {
                name: edit.new_name.clone(),
                description: edit.new_description.clone(),
                icon: edit.new_icon.clone(),
                color: edit.new_color.clone(),
                parent_category_id: c.parent_category_id,
            };
            if board.is_public {
                crate::board_index::sync::queue_category_edit(
                    board.owner_vk,
                    target.clone(),
                    content,
                );
                feedback::track_index_write(board.owner_vk);
            } else if let Some(v) = crate::board_index::index_for(&board.owner_vk)
                .and_then(|ix| ix.view.categories.get(&target).cloned())
                .filter(|v| v.content.is_some())
            {
                // Leftovers: a private board's index holds a category only
                // where the layout editor put it, sealed; keep it current,
                // sealed too (the room's edit alone would lose to it).
                let _ = category_admin::write(
                    &board,
                    freetalk_index_core::IndexBody::category_with_layout(
                        target.clone(),
                        Some(content),
                        v.layout,
                    ),
                );
            }
        }
    }
    perform(
        owner,
        feedback::ForumAction::CategoryEdit { target, edit },
        None,
    )
}

pub fn delete_message(target: MessageId) -> Result<(), String> {
    let owner = route(Some(&target)).ok_or("No board is open.")?;
    perform(owner, feedback::ForumAction::Delete { target }, None)
}

/// One reaction per member per message: clicking your own emoji removes it,
/// another emoji replaces it.
pub fn toggle_reaction(board: &BoardView, target: MessageId, emoji: String) -> Result<(), String> {
    let Some(self_id) = board.self_id else {
        return Err("This device doesn't hold your key for this board.".into());
    };
    let existing = board.find(&target).and_then(|m| {
        m.reactions
            .iter()
            .find(|(_, who)| who.contains(&self_id))
            .map(|(e, _)| e.clone())
    });
    if let Some(old) = existing.clone() {
        perform(
            board.room_for(Some(&target)),
            feedback::ForumAction::Reaction {
                target: target.clone(),
                emoji: old,
                remove: true,
            },
            None,
        )?;
    }
    if existing.as_ref() != Some(&emoji) {
        perform(
            board.room_for(Some(&target)),
            feedback::ForumAction::Reaction {
                target,
                emoji,
                remove: false,
            },
            None,
        )?;
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn icons_are_one_grapheme() {
        assert!(icon_is_valid(""));
        assert!(icon_is_valid("👨‍👩‍👧"));
        assert!(!icon_is_valid("ab"));
        assert_eq!(normalize_icon(" 🎯x "), Some("🎯".into()));
        assert_eq!(normalize_icon("  "), None);
    }

    #[test]
    fn edited_titles_follow_the_contract_rule() {
        assert!(title_is_valid("ok", 2));
        assert!(!title_is_valid("too long", 3));
        assert!(!title_is_valid("a\nb", 10));
        assert!(!title_is_valid("a\rb", 10));
    }

    pub(crate) fn msg(id: i64, parent: Option<i64>, category: bool) -> ForumMessage {
        let mid = |h| MessageId(freenet_scaffold::util::FastHash(h));
        ForumMessage {
            id: mid(id),
            author_id: MemberId(freenet_scaffold::util::FastHash(1)),
            author_name: String::new(),
            author_hue: None,
            is_self: false,
            title: String::new(),
            text: String::new(),
            time: chrono::DateTime::from_timestamp(id, 0).unwrap(),
            time_clamped: false,
            edited: false,
            reactions: HashMap::new(),
            parent: parent.map(mid),
            category: category.then(|| CategoryContentV1::new(String::new(), None, String::new())),
        }
    }

    pub(crate) fn board(messages: Vec<ForumMessage>) -> BoardView {
        BoardView {
            owner_vk: ed25519_dalek::SigningKey::from_bytes(&[1; 32]).verifying_key(),
            self_id: None,
            self_vk: None,
            post_block: None,
            is_owner: false,
            is_admin: false,
            admins: Vec::new(),
            max_title_size: 100,
            max_message_size: 1000,
            messages,
            reactor_names: HashMap::new(),
            awaiting_sync: false,
            is_public: true,
            revisions: HashMap::new(),
            river_read_ms: 0,
            name: "Board".into(),
            groups: Vec::new(),
            layouts: HashMap::new(),
            moderation: Default::default(),
            queue: Default::default(),
            polls: Default::default(),
            restricted: HashMap::new(),
            category_room_of: HashMap::new(),
            origin: HashMap::new(),
            reposts: HashMap::new(),
            archived: Default::default(),
            images: Default::default(),
        }
    }

    #[test]
    fn groups_order_and_cycles_lay_the_categories_out() {
        let mid = |h| MessageId(freenet_scaffold::util::FastHash(h));
        let ids = |v: &[ForumMessage]| v.iter().map(|m| m.id.0 .0).collect::<Vec<_>>();
        // Top-level categories 10..=13; 13 names a group that does not exist.
        let mut b = board(vec![
            msg(10, None, true),
            msg(11, None, true),
            msg(12, None, true),
            msg(13, None, true),
        ]);
        let group = |id, order| BoardGroup {
            id: mid(id),
            name: format!("g{id}"),
            description: None,
            order,
        };
        b.groups = vec![group(90, Some(1)), group(91, Some(2))];
        let layout = |group: Option<i64>, order| CategoryLayout {
            group: group.map(mid),
            order,
            is_group: false,
            moderated: false,
        };
        b.layouts = [
            (mid(10), layout(Some(90), Some(2))),
            (mid(11), layout(Some(90), Some(1))),
            (mid(13), layout(Some(99), None)),
        ]
        .into();
        assert_eq!(
            ids(&b.categories_in(None)),
            vec![11, 10, 12, 13],
            "ordered first"
        );
        let grouped = b.grouped_top_level();
        assert_eq!(grouped.len(), 3);
        assert_eq!(grouped[0].0.as_ref().map(|g| g.id.0 .0), Some(90));
        assert_eq!(ids(&grouped[0].1), vec![11, 10]);
        assert_eq!(grouped[1].0.as_ref().map(|g| g.id.0 .0), Some(91));
        assert!(grouped[1].1.is_empty(), "an empty group still shows");
        assert!(grouped[2].0.is_none());
        assert_eq!(
            ids(&grouped[2].1),
            vec![12, 13],
            "ungrouped and a missing group"
        );
        // No groups: one list.
        b.groups.clear();
        assert_eq!(b.grouped_top_level().len(), 1);

        // 20 -> 21 -> 22 -> 20 loops; 23 sits under 22. The loop's lowest id
        // moves to the top level, the rest hang under it.
        let mut m = vec![
            msg(20, Some(22), true),
            msg(21, Some(20), true),
            msg(22, Some(21), true),
            msg(23, Some(22), true),
        ];
        break_category_cycles(&mut m);
        let b = board(m);
        assert_eq!(ids(&b.categories_in(None)), vec![20]);
        assert_eq!(ids(&b.categories_in(Some(&mid(22)))), vec![23]);
        assert_eq!(b.category_path(&mid(23)).len(), 4, "20 > 21 > 22 > 23");
    }

    #[test]
    fn posts_and_categories_whose_parent_is_gone_sit_at_the_root() {
        let ids = |v: Vec<ForumMessage>| v.iter().map(|m| m.id.0 .0).collect::<Vec<_>>();
        // 10: a category; 11: a post in it; 12: a reply to 11; 13: a root
        // post; 14: a post in the missing category 99; 15: a subcategory of 99.
        let b = board(vec![
            msg(10, None, true),
            msg(11, Some(10), false),
            msg(12, Some(11), false),
            msg(13, None, false),
            msg(14, Some(99), false),
            msg(15, Some(99), true),
        ]);
        assert_eq!(ids(b.posts_in(None)), vec![14, 13]);
        assert_eq!(ids(b.categories_in(None)), vec![10, 15]);
        let cat = MessageId(freenet_scaffold::util::FastHash(10));
        assert_eq!(ids(b.posts_in(Some(&cat))), vec![11]);
        assert_eq!(
            ids(b.replies_to(&MessageId(freenet_scaffold::util::FastHash(11)))),
            vec![12]
        );
    }

    /// A deterministic shuffle (no RNG dependency in the assertion).
    fn shuffle<T>(v: &mut [T], seed: u64) {
        let mut x = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        for i in (1..v.len()).rev() {
            x = x
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            v.swap(i, (x >> 33) as usize % (i + 1));
        }
    }

    #[cfg(debug_assertions)]
    #[test]
    fn board_view_folds_in_the_board_index() {
        // board_view reads the avatar salt signal: it needs a runtime.
        let dom = VirtualDom::new(|| rsx! {});
        dom.in_scope(ScopeId::ROOT, || {
            use crate::board_index::{BoardIndex, Source};
            let (room, ex) = crate::sample_board::build_sample_board_and_index();
            let ix = BoardIndex::new(room.owner_vk, ex.state.clone(), Source::Local);
            let pruned = crate::board_index::example::pruned_category_id();
            let titles = |v: Vec<ForumMessage>| v.into_iter().map(|m| m.title).collect::<Vec<_>>();

            // Without the index: no Off-topic, and its post sits at the root.
            let room_only = board_view(&room, None);
            assert!(room_only.find(&pruned).is_none());
            assert!(titles(room_only.posts_in(None)).contains(&"An old thread in Off-topic".into()));
            assert_eq!(room_only.find(&ex.general).unwrap().title, "General discussion");

            let b = board_view(&room, Some(&ix));
            // The index-only category, under General, with its post.
            let off = b.find(&pruned).expect("the index-only category shows");
            assert!(off.is_category());
            assert_eq!(off.title, "Off-topic");
            assert_eq!(off.parent.as_ref(), Some(&ex.general));
            assert_eq!(titles(b.posts_in(Some(&pruned))), vec!["An old thread in Off-topic"]);
            assert!(!titles(b.posts_in(None)).contains(&"An old thread in Off-topic".into()));
            // Index records win over the room's version: the helper's rename
            // (through the nested group's grant) and the admin's edit.
            let general = b.find(&ex.general).unwrap();
            assert_eq!(general.title, "General chat");
            assert!(general.edited);
            assert_eq!(b.find(&ex.announcements).unwrap().title, "News");
            // The backdated record by the revoked admin is ignored, and the
            // pending record never applies.
            assert!(!b.messages.iter().any(|m| m.title == "Backdated spam"));
            assert!(b.find(&freetalk_index_core::fixtures::example_pending_category()).is_none());
            // Room categories the index does not name are untouched.
            assert!(b.messages.iter().any(|m| m.title == "Help" && m.is_category()));
            assert_eq!(b.category_path(&pruned).len(), 2);
        });
    }

    #[cfg(debug_assertions)]
    #[test]
    fn board_view_is_order_independent() {
        // board_view reads the avatar salt signal: it needs a runtime.
        let dom = VirtualDom::new(|| rsx! {});
        dom.in_scope(ScopeId::ROOT, || {
            use crate::board_index::{BoardIndex, Source};
            use freetalk_index_core::IndexState;
            let (room, ex) = crate::sample_board::build_sample_board_and_index();
            let owner = room.owner_vk;
            let expected = board_view(
                &room,
                Some(&BoardIndex::new(owner, ex.state.clone(), Source::Local)),
            );
            let records: Vec<_> = ex.state.records().values().cloned().collect();
            for seed in 0..24u64 {
                // The room's messages in another order (River's merge then sorts
                // them; board_view must not care either way).
                let mut r = room.clone();
                shuffle(&mut r.room_state.recent_messages.messages, seed);
                if seed % 2 == 0 {
                    r.room_state
                        .recent_messages
                        .messages
                        .sort_by_key(|m| m.order_key());
                }
                r.room_state.recent_messages.rebuild_actions_state();
                // The index's records delivered in another order, in two parts.
                let mut recs = records.clone();
                shuffle(&mut recs, seed + 1000);
                let cut = (seed as usize * 7) % (recs.len() + 1);
                let mut state = IndexState::from_records(&owner, recs[..cut].to_vec()).unwrap();
                let rest = IndexState::from_records(&owner, recs[cut..].to_vec()).unwrap();
                state.merge(&owner, &rest).unwrap();
                state
                    .merge(
                        &owner,
                        &IndexState::from_records(&owner, recs.clone()).unwrap(),
                    )
                    .unwrap();
                assert_eq!(state, ex.state, "seed {seed}: the same records");
                let got = board_view(&r, Some(&BoardIndex::new(owner, state, Source::Local)));
                assert!(got == expected, "seed {seed}: a different BoardView");
            }
        });
    }

    #[test]
    fn ids_roundtrip_through_routes() {
        let id = MessageId(freenet_scaffold::util::FastHash(-42));
        assert_eq!(parse_id(&id_string(&id)), Some(id));
    }
}
