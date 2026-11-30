//! FreeTalk: the forum view of a room ("board").
//!
//! A board is an ordinary River room. Posts are titled text messages, replies
//! are reply messages whose target is the post (or reply) they answer, and
//! categories are `CONTENT_TYPE_CATEGORY` messages that posts and
//! subcategories name as their reply target / parent. Admins are the room
//! owner's deputies (`member_info.deputies_of(owner)`). Everything is sent
//! through River's outbox (`conversation::outbox_commit`), so signing, private
//! sealing and pending rows behave as in the chat view.

pub mod admin_view;
pub mod board_list;
pub mod category;
pub mod compose;
pub mod front_page;
#[cfg(target_arch = "wasm32")]
pub mod history;
pub mod members_view;
pub mod message_card;
pub mod posts_view;
pub mod public_board;
pub mod routes;
pub mod top_bar;

use crate::components::app::{CURRENT_ROOM, ROOMS};
use crate::components::conversation::outbox::{PendingEffect, PendingKind};
use crate::components::conversation::seal::SealInput;
use crate::components::conversation::{
    action_body, action_secret, current_room_data_snapshot, outbox_commit, own_display_name,
    unsigned_message, ActionIdentity,
};
use crate::room_data::RoomData;
use chrono::{DateTime, Utc};
use dioxus::logger::tracing::warn;
use dioxus::prelude::*;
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
}

impl BoardView {
    pub fn board_id(&self) -> String {
        bs58::encode(self.owner_vk.as_bytes()).into_string()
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

    /// Categories (sorted oldest first) directly under `parent`.
    pub fn categories_in(&self, parent: Option<&MessageId>) -> Vec<ForumMessage> {
        let mut v: Vec<_> = self
            .messages
            .iter()
            .filter(|m| m.is_category() && self.is_under(m.parent.as_ref(), parent))
            .cloned()
            .collect();
        v.sort_by_key(|m| m.time);
        v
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
        v.sort_by_key(|m| std::cmp::Reverse(m.time));
        v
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
    rooms.map.get(&key).map(board_view)
}

pub fn board_view(room: &RoomData) -> BoardView {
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
    let messages: Vec<ForumMessage> = messages_state
        .display_messages()
        .filter_map(|msg| {
            let content = open_content(&msg.message.content, &room.secrets)?;
            let id = msg.id();
            let author = msg.message.author;
            let (title, text, parent, category) = match content {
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
            let text = messages_state
                .actions_state
                .edited_content
                .get(&id)
                .cloned()
                .unwrap_or(text);
            // The contract checks titles on posts, not on edits (actions are
            // applied by readers), so an edited title is held to the same rule here.
            let max_title = config.effective_max_title_size();
            let title = messages_state
                .edited_title(&id)
                .filter(|t| title_is_valid(t, max_title))
                .map(str::to_string)
                .unwrap_or(title);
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
            Some(ForumMessage {
                // Only an edit `edited_category` applies counts: anyone can
                // send a category edit, but readers ignore unauthorized ones.
                edited: messages_state.is_edited(&id)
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
    let reactor_names = messages
        .iter()
        .flat_map(|m| m.reactions.values().flatten())
        .map(|id| (*id, name_of(*id)))
        .collect();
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
    }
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
pub fn title_is_valid(title: &str, max: usize) -> bool {
    title.len() <= max && !title.contains(['\n', '\r'])
}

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

/// Queue a body on the open board's outbox. `seal` builds the private body,
/// `public` the public one. `Err` says why it could not be queued, in words
/// a dialog can show.
fn submit(kind: PendingKind, public: RoomMessageBody, seal: SealInput) -> Result<(), String> {
    let Some(room) = current_room_data_snapshot() else {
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
    let owner = room.owner_vk;
    let Some(message) = unsigned_message(owner, &identity, body) else {
        return Err("The message could not be encoded.".into());
    };
    crate::util::defer(move || {
        outbox_commit::submit_now(
            owner,
            kind,
            identity.author_vk,
            vec![message],
            identity.fallback_key,
        );
    });
    Ok(())
}

/// Post (reply_to `None`), reply, or post into a category.
pub fn send_post(title: String, text: String, reply_to: Option<MessageId>) -> Result<(), String> {
    let author_name = current_room_data_snapshot()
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
                kind,
                RoomMessageBody::public_raw(
                    CONTENT_TYPE_TEXT,
                    TEXT_CONTENT_VERSION,
                    content.encode(),
                ),
                SealInput::Raw(CONTENT_TYPE_TEXT, TEXT_CONTENT_VERSION, content.encode()),
            )
        }
        Some(target) => {
            // The quote snapshot is never rendered (freenet/river#482): send it empty.
            let content =
                ReplyContentV1::new(text, target, String::new(), String::new()).with_title(title);
            submit(
                kind,
                RoomMessageBody::public_raw(
                    CONTENT_TYPE_REPLY,
                    REPLY_CONTENT_VERSION,
                    content.encode(),
                ),
                SealInput::Raw(CONTENT_TYPE_REPLY, REPLY_CONTENT_VERSION, content.encode()),
            )
        }
    }
}

pub fn send_category(
    name: String,
    description: Option<String>,
    icon: Option<String>,
    color: String,
    parent: Option<MessageId>,
) -> Result<(), String> {
    let color = if color.is_empty() {
        DEFAULT_CATEGORY_COLOR.to_string()
    } else {
        color
    };
    let content = CategoryContentV1::new(name.clone(), description, color)
        .with_icon(icon)
        .with_parent(parent);
    submit(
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
    )
}

fn send_action(
    label: &'static str,
    effects: Vec<PendingEffect>,
    action: ActionContentV1,
) -> Result<(), String> {
    let public = action_body(action.clone(), None).map(|(b, _)| b);
    match public {
        Some(public) => submit(
            PendingKind::Action { label, effects },
            public,
            SealInput::Action(action),
        ),
        None => Err("The action could not be encoded.".into()),
    }
}

pub fn edit_post(target: MessageId, title: String, text: String) -> Result<(), String> {
    send_action(
        "edit",
        vec![PendingEffect::Edit {
            target: target.clone(),
            text: text.clone(),
        }],
        ActionContentV1::edit_with_title(target, title, text),
    )
}

pub fn edit_category(target: MessageId, edit: CategoryEditPayload) -> Result<(), String> {
    send_action(
        "edit",
        Vec::new(),
        ActionContentV1::edit_category(target, edit),
    )
}

pub fn delete_message(target: MessageId) -> Result<(), String> {
    send_action(
        "delete",
        vec![PendingEffect::Delete {
            target: target.clone(),
        }],
        ActionContentV1::delete(target),
    )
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
        send_action(
            "reaction",
            vec![PendingEffect::Unreact {
                target: target.clone(),
                emoji: old.clone(),
            }],
            ActionContentV1::remove_reaction(target.clone(), old),
        )?;
    }
    if existing.as_ref() != Some(&emoji) {
        send_action(
            "reaction",
            vec![PendingEffect::React {
                target: target.clone(),
                emoji: emoji.clone(),
            }],
            ActionContentV1::reaction(target, emoji),
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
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

    fn msg(id: i64, parent: Option<i64>, category: bool) -> ForumMessage {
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

    fn board(messages: Vec<ForumMessage>) -> BoardView {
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
        }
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

    #[test]
    fn ids_roundtrip_through_routes() {
        let id = MessageId(freenet_scaffold::util::FastHash(-42));
        assert_eq!(parse_id(&id_string(&id)), Some(id));
    }
}
