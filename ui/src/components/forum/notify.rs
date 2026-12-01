//! FreeTalk's notifications: a list of what is new for you across every
//! board, its count on the top bar's bell, and category subscriptions.
//!
//! The per-board mode is River's (`room_data::NotificationMode`: All,
//! Mentions & replies, Muted), set in River's notification dialog, stored
//! and synced as River stores it, and applied by River's browser
//! notifications (`app/notifications.rs`). FreeTalk adds:
//!
//! - **Category subscriptions**: new posts in a subscribed category (or one
//!   of its subcategories) notify even in Mentions & replies mode
//!   ([`subscribed_post_notifies`], which River's notification gate asks).
//!   Muted is off for everything.
//! - **The list** ([`items_for_board`]): the unread messages (`unread.rs`)
//!   the board's mode lets through, with why each is there. Reading a
//!   thread clears its items, so the list and the unread badges agree.
//!
//! Subscriptions are stored under `freetalk:notify:v1` (FREETALK.md), at most
//! [`MAX_SUBSCRIPTIONS`] in all. Nothing here logs message text.

use super::routes::Route;
use super::store;
use super::unread::{self, BoardMarks};
use super::{BoardView, ForumMessage};
use crate::room_data::NotificationMode;
use dioxus::prelude::*;
use ed25519_dalek::VerifyingKey;
use river_core::room_state::message::MessageId;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const MAX_SUBSCRIPTIONS: usize = 256;
/// The most items listed.
pub const MAX_ITEMS: usize = 200;

/// Board id (base58 owner key) -> subscribed category ids.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, Default)]
pub struct Subscriptions {
    pub boards: BTreeMap<String, BTreeSet<String>>,
}

impl Subscriptions {
    pub fn is_subscribed(&self, board: &str, category: &MessageId) -> bool {
        self.boards
            .get(board)
            .is_some_and(|s| s.contains(&super::id_string(category)))
    }

    fn total(&self) -> usize {
        self.boards.values().map(BTreeSet::len).sum()
    }

    /// Subscribe or unsubscribe; `false` when subscribing is refused
    /// because [`MAX_SUBSCRIPTIONS`] are held.
    pub fn toggle(&mut self, board: &str, category: &MessageId) -> bool {
        let id = super::id_string(category);
        if self.is_subscribed(board, category) {
            if let Some(set) = self.boards.get_mut(board) {
                set.remove(&id);
                if set.is_empty() {
                    self.boards.remove(board);
                }
            }
            return true;
        }
        if self.total() >= MAX_SUBSCRIPTIONS {
            return false;
        }
        self.boards.entry(board.to_string()).or_default().insert(id);
        true
    }
}

fn storage_key() -> String {
    store::key("notify", 1)
}

/// The category subscriptions. Written only from `defer`.
pub static SUBSCRIPTIONS: GlobalSignal<Subscriptions> =
    Global::new(|| store::load(&storage_key()).unwrap_or_default());

/// Subscribe to a category or stop (from a handler: deferred).
pub fn toggle_subscription(board: String, category: MessageId) {
    crate::util::defer(move || {
        let ok = SUBSCRIPTIONS.with_mut(|s| {
            let ok = s.toggle(&board, &category);
            store::save(&storage_key(), s);
            ok
        });
        if !ok {
            crate::components::toast::show_toast(
                format!("You can follow at most {MAX_SUBSCRIPTIONS} categories."),
                None,
            );
        }
    });
}

/// Seed example subscriptions when none were ever stored here (so an
/// unfollowed example stays unfollowed).
pub fn seed(board: String, categories: Vec<MessageId>) {
    if store::get_raw(&storage_key()).is_some() {
        return;
    }
    let mut s = Subscriptions::default();
    for c in &categories {
        s.toggle(&board, c);
    }
    store::save(&storage_key(), &s);
}

pub fn reload_now() {
    *SUBSCRIPTIONS.write() = store::load(&storage_key()).unwrap_or_default();
}

/// Merges two stored sets of follows (`store::merge_value`): their union,
/// up to [`MAX_SUBSCRIPTIONS`]. `None` when neither decodes.
pub fn merge_json(stored: &str, session: &str) -> Option<String> {
    let a: Option<Subscriptions> = serde_json::from_str(stored).ok();
    let b: Option<Subscriptions> = serde_json::from_str(session).ok();
    let mut out = match (a, b) {
        (None, None) => return None,
        (Some(s), None) | (None, Some(s)) => s,
        (Some(mut a), Some(b)) => {
            for (board, cats) in b.boards {
                for c in cats {
                    if a.total() >= MAX_SUBSCRIPTIONS {
                        break;
                    }
                    a.boards.entry(board.clone()).or_default().insert(c);
                }
            }
            a
        }
    };
    out.boards.retain(|_, s| !s.is_empty());
    serde_json::to_string(&out).ok()
}

/// The subscriptions for a render.
pub fn subscriptions_snapshot() -> Subscriptions {
    crate::util::signal_guard::anchor();
    match SUBSCRIPTIONS.try_read() {
        Ok(s) => s.clone(),
        Err(_) => {
            crate::util::signal_guard::schedule_nudge();
            Subscriptions::default()
        }
    }
}

/// Why a message is in the list.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Reason {
    /// It @mentions you
    Mention,
    /// It replies to your post or reply
    Reply,
    /// A new post in a category you follow
    Subscribed,
    /// Anything new (the board's mode is All messages)
    New,
}

impl Reason {
    pub fn label(self) -> &'static str {
        match self {
            Reason::Mention => "Mentioned you",
            Reason::Reply => "Replied to you",
            Reason::Subscribed => "In a category you follow",
            Reason::New => "New",
        }
    }

    pub fn value(self) -> &'static str {
        match self {
            Reason::Mention => "mention",
            Reason::Reply => "reply",
            Reason::Subscribed => "subscribed",
            Reason::New => "new",
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Item {
    pub board: VerifyingKey,
    pub board_name: String,
    pub id: MessageId,
    /// The post whose thread it is in
    pub thread: MessageId,
    pub reason: Reason,
    pub title: String,
    pub author: String,
    pub time: chrono::DateTime<chrono::Utc>,
    pub route: Route,
}

/// Whether `m` is a post filed in a subscribed category (or below one).
fn in_subscribed(board: &BoardView, m: &ForumMessage, subs: &BTreeSet<String>) -> bool {
    let Some(parent) = m.parent.as_ref() else {
        return false;
    };
    if !board.find(parent).is_some_and(|c| c.is_category()) {
        return false; // a reply, not a post in a category
    }
    board
        .category_path(parent)
        .iter()
        .any(|c| subs.contains(&c.id_string()))
}

/// Why `m` would notify you, regardless of the board's mode.
fn reason_of(board: &BoardView, m: &ForumMessage, subs: &BTreeSet<String>) -> Reason {
    if board
        .self_id
        .is_some_and(|me| river_core::mention::contains_mention_of(&m.text, me))
    {
        return Reason::Mention;
    }
    if m.parent
        .as_ref()
        .and_then(|p| board.find(p))
        .is_some_and(|p| !p.is_category() && p.is_self)
    {
        return Reason::Reply;
    }
    if in_subscribed(board, m, subs) {
        return Reason::Subscribed;
    }
    Reason::New
}

/// The unread messages on `board` that `mode` and the subscriptions `subs`
/// let through, newest first.
pub fn items_for_board(
    board: &BoardView,
    board_name: &str,
    marks: &BoardMarks,
    mode: NotificationMode,
    subs: &BTreeSet<String>,
) -> Vec<Item> {
    if mode == NotificationMode::Muted {
        return Vec::new();
    }
    let counts = unread::counts(board, marks);
    let roots = unread::thread_roots(board);
    let mut items: Vec<Item> = board
        .messages
        .iter()
        .filter(|m| counts.is_unread(&m.id))
        .filter_map(|m| {
            let reason = reason_of(board, m, subs);
            if reason == Reason::New && mode != NotificationMode::All {
                return None;
            }
            let thread = roots.get(&m.id)?.clone();
            let title = if !m.title.is_empty() {
                m.title.clone()
            } else {
                board
                    .find(&thread)
                    .map(|p| p.title.clone())
                    .filter(|t| !t.is_empty())
                    .map(|t| format!("Re: {t}"))
                    .unwrap_or_else(|| super::search::snippet(&m.text, 60))
            };
            Some(Item {
                board: board.owner_vk,
                board_name: board_name.to_string(),
                id: m.id.clone(),
                thread,
                reason,
                title,
                author: m.author_name.clone(),
                time: m.time,
                route: super::permalink::permalink_for(board, &m.id)
                    .route()
                    .parse()
                    .unwrap_or(Route::Board {
                        board_id: board.board_id(),
                    }),
            })
        })
        .collect();
    items.sort_by_key(|i| std::cmp::Reverse((i.time, i.id.0 .0)));
    items
}

/// Every board's items for a render, newest first, capped at [`MAX_ITEMS`].
pub fn all_items() -> Vec<Item> {
    crate::util::signal_guard::anchor();
    let subs = subscriptions_snapshot();
    let Ok(rooms) = crate::components::app::ROOMS.try_read() else {
        crate::util::signal_guard::schedule_nudge();
        return Vec::new();
    };
    let mut items = Vec::new();
    for key in rooms.ordered_room_keys() {
        let Some(room) = rooms.map.get(&key) else {
            continue;
        };
        if crate::category_rooms::is_category_room(room) {
            continue;
        }
        let mode = rooms.notification_mode(&key);
        if mode == NotificationMode::Muted {
            continue;
        }
        let index = crate::board_index::index_for(&key);
        // Leftovers: with the category rooms this client reads, so their
        // posts notify as the board's.
        let extra = super::held_category_rooms(&rooms, index.as_deref());
        let board = super::board_view_merged(room, index.as_deref(), &extra);
        let Some(marks) = unread::marks_for(&board) else {
            continue;
        };
        let empty = BTreeSet::new();
        let board_subs = subs.boards.get(&board.board_id()).unwrap_or(&empty);
        items.extend(items_for_board(
            &board,
            &room.display_name(),
            &marks,
            mode,
            board_subs,
        ));
    }
    items.sort_by_key(|i| std::cmp::Reverse((i.time, i.id.0 .0)));
    items.truncate(MAX_ITEMS);
    items
}

/// The number of items across every board, for the bell and the front
/// page. Recounted off the render path ([`NotifyCountDriver`]): counting
/// builds every board's view, too much to do on each render.
pub static NOTIFY_COUNT: GlobalSignal<usize> = Global::new(|| 0);

thread_local! {
    static COUNT_PENDING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// How long a recount waits, so a burst of board updates counts once.
const COUNT_DELAY_MS: u64 = 1_000;

/// Recount [`NOTIFY_COUNT`] soon (once per burst).
fn schedule_count() {
    if COUNT_PENDING.with(|p| p.replace(true)) {
        return;
    }
    crate::util::safe_spawn_local(async {
        crate::util::sleep(crate::util::millis(COUNT_DELAY_MS)).await;
        crate::util::defer(|| {
            COUNT_PENDING.with(|p| p.set(false));
            let n = all_items().len();
            if *NOTIFY_COUNT.peek() != n {
                *NOTIFY_COUNT.write() = n;
            }
        });
    });
}

/// Mounted once (forum layout): recounts when a board, the read marks or
/// the follows change.
#[component]
pub fn NotifyCountDriver() -> Element {
    use_effect(move || {
        crate::util::signal_guard::anchor();
        // Subscriptions only: what can change the count.
        if crate::components::app::ROOMS.try_read().is_err() {
            crate::util::signal_guard::schedule_nudge();
        }
        if unread::READ_MARKS.try_read().is_err() {
            crate::util::signal_guard::schedule_nudge();
        }
        if SUBSCRIPTIONS.try_read().is_err() {
            crate::util::signal_guard::schedule_nudge();
        }
        schedule_count();
    });
    rsx! {}
}

/// [`NOTIFY_COUNT`] for a render.
pub fn count_snapshot() -> usize {
    crate::util::signal_guard::anchor();
    match NOTIFY_COUNT.try_read() {
        Ok(n) => *n,
        Err(_) => {
            crate::util::signal_guard::schedule_nudge();
            0
        }
    }
}

/// For River's browser-notification gate (`app/notifications.rs`, Mentions
/// & replies mode): whether `msg`, just arrived on `room`, is a post in a
/// category this client follows. Decrypts nothing it cannot; reads the
/// subscriptions fallibly (a busy signal notifies nothing extra).
pub fn subscribed_post_notifies(
    room: &VerifyingKey,
    msg: &river_core::room_state::message::AuthorizedMessageV1,
    room_secrets: &std::collections::HashMap<u32, [u8; 32]>,
) -> bool {
    let Ok(subs) = SUBSCRIPTIONS.try_read() else {
        return false;
    };
    // Leftovers: a post in a restricted category's room notifies as a post
    // of its board, under that category.
    if let Some((board, category)) = crate::category_rooms::placement(room) {
        // A thread there is a top-level message; a reply is not a post.
        if crate::components::conversation::extract_reply_target_id(
            &msg.message.content,
            room_secrets,
        )
        .is_some()
        {
            return false;
        }
        let Some(set) = subs
            .boards
            .get(&bs58::encode(board.as_bytes()).into_string())
        else {
            return false;
        };
        if set.contains(&super::id_string(&category)) {
            return true;
        }
        let Ok(rooms) = crate::components::app::ROOMS.try_read() else {
            return false;
        };
        let Some(board_room) = rooms.map.get(&board) else {
            return false;
        };
        let index = crate::board_index::index_for(&board);
        let view = super::board_view(board_room, index.as_deref());
        return view
            .category_path(&category)
            .iter()
            .any(|c| set.contains(&c.id_string()));
    }
    let board = bs58::encode(room.as_bytes()).into_string();
    let Some(set) = subs.boards.get(&board) else {
        return false;
    };
    let Some(target) = crate::components::conversation::extract_reply_target_id(
        &msg.message.content,
        room_secrets,
    ) else {
        return false;
    };
    // The post's category or, through the board index and the room, one of
    // its parents. The direct category is the common case and needs no
    // board read.
    if set.contains(&super::id_string(&target)) {
        return true;
    }
    let Ok(rooms) = crate::components::app::ROOMS.try_read() else {
        return false;
    };
    let Some(room_data) = rooms.map.get(room) else {
        return false;
    };
    let index = crate::board_index::index_for(room);
    let board = super::board_view(room_data, index.as_deref());
    board.find(&target).is_some_and(|c| c.is_category())
        && board
            .category_path(&target)
            .iter()
            .any(|c| set.contains(&c.id_string()))
}

/// `#/notifications`: what is new for you, and the settings behind it.
#[component]
pub fn NotificationsView() -> Element {
    let items = all_items();
    let subs = subscriptions_snapshot();
    // Every board, its mode, and the categories you follow on it.
    let boards: Vec<(
        VerifyingKey,
        String,
        NotificationMode,
        Vec<(MessageId, String)>,
    )> = {
        crate::util::signal_guard::anchor();
        match crate::components::app::ROOMS.try_read() {
            Ok(rooms) => rooms
                .ordered_room_keys()
                .into_iter()
                .filter_map(|k| {
                    let room = rooms.map.get(&k)?;
                    if crate::category_rooms::is_category_room(room) {
                        return None;
                    }
                    let id = bs58::encode(k.as_bytes()).into_string();
                    let followed = match subs.boards.get(&id) {
                        Some(set) => {
                            let index = crate::board_index::index_for(&k);
                            let board = super::board_view(room, index.as_deref());
                            set.iter()
                                .filter_map(|c| super::parse_id(c))
                                .map(|c| {
                                    let name = board
                                        .find(&c)
                                        .map(|m| m.title.clone())
                                        .unwrap_or_else(|| "A category not on this device".into());
                                    (c, name)
                                })
                                .collect()
                        }
                        None => Vec::new(),
                    };
                    Some((
                        k,
                        room.display_name(),
                        rooms.notification_mode(&k),
                        followed,
                    ))
                })
                .collect(),
            Err(_) => {
                crate::util::signal_guard::schedule_nudge();
                Vec::new()
            }
        }
    };
    let threads: Vec<(VerifyingKey, MessageId, i64)> = items
        .iter()
        .map(|i| (i.board, i.thread.clone(), i.time.timestamp_millis()))
        .collect();

    rsx! {
        div { class: "flex-1 overflow-y-auto", "data-testid": "forum-notifications-view",
            div { class: "max-w-3xl mx-auto px-4 py-6 space-y-6",
                div { class: "flex flex-wrap items-center justify-between gap-3",
                    h1 { class: "text-2xl font-bold text-text", "Notifications" }
                    if !items.is_empty() {
                        button {
                            "data-testid": "notifications-mark-all-read",
                            class: "px-3 py-1.5 rounded-lg bg-surface hover:bg-surface-hover text-text text-sm",
                            onclick: move |_| {
                                for (board, thread, t) in threads.clone() {
                                    let id = bs58::encode(board.as_bytes()).into_string();
                                    unread::update_marks(id, 0, move |m| m.mark_thread(&thread, t));
                                }
                            },
                            "Mark all read"
                        }
                    }
                }
                if items.is_empty() {
                    p { "data-testid": "notifications-empty", class: "text-text-muted py-6 text-center",
                        "Nothing new for you."
                    }
                }
                ul { class: "space-y-2", "data-testid": "notifications-list",
                    for item in items {
                        {
                            let id = super::id_string(&item.id);
                            let when = crate::util::format_utc_as_local_time(item.time.timestamp_millis());
                            rsx! {
                                li { key: "{id}",
                                    Link {
                                        to: item.route.clone(),
                                        "data-testid": "notification-item-{id}",
                                        "data-reason": "{item.reason.value()}",
                                        class: "block bg-panel border border-border rounded-xl px-4 py-3 hover:border-accent/50",
                                        div { class: "flex flex-wrap items-baseline gap-2 text-xs text-text-muted",
                                            span { "data-testid": "notification-reason", class: "px-2 py-0.5 rounded bg-surface text-accent", "{item.reason.label()}" }
                                            span { "{item.board_name}" }
                                            span { "· {item.author}" }
                                            span { "· {when}" }
                                        }
                                        p { class: "font-medium text-text mt-1", "{item.title}" }
                                    }
                                }
                            }
                        }
                    }
                }
                section { class: "space-y-3", "data-testid": "notification-settings",
                    h2 { class: "text-lg font-semibold text-text", "Per board" }
                    p { class: "text-sm text-text-muted",
                        "All messages lists everything new; Mentions & replies lists mentions, replies to you and posts in categories you follow; Muted lists nothing. The same setting decides browser notifications."
                    }
                    ul { class: "space-y-2",
                        for (vk, name, mode, followed) in boards {
                            {
                                let id = bs58::encode(vk.as_bytes()).into_string();
                                let mode_label = match mode {
                                    NotificationMode::All => "All messages",
                                    NotificationMode::MentionsAndReplies => "Mentions & replies",
                                    NotificationMode::Muted => "Muted",
                                };
                                rsx! {
                                    li { key: "{id}", class: "bg-panel border border-border rounded-xl px-4 py-3 space-y-2",
                                        div { class: "flex flex-wrap items-center justify-between gap-2",
                                            span { class: "font-medium text-text", "{name}" }
                                            button {
                                                "data-testid": "notification-board-mode-{id}",
                                                "data-mode": "{mode_label}",
                                                class: "px-3 py-1 rounded-lg bg-surface hover:bg-surface-hover text-text text-sm",
                                                title: "Change when this board notifies you",
                                                onclick: move |_| crate::util::defer(move || {
                                                    crate::components::app::NOTIFICATION_MODAL.write().room = Some(vk);
                                                }),
                                                "🔔 {mode_label}"
                                            }
                                        }
                                        if !followed.is_empty() {
                                            div { class: "flex flex-wrap gap-2 text-sm",
                                                span { class: "text-text-muted", "Following:" }
                                                for (cat, cat_name) in followed {
                                                    {
                                                        let (board_id, cat_id) = (id.clone(), super::id_string(&cat));
                                                        rsx! {
                                                            button {
                                                                key: "{cat_id}",
                                                                "data-testid": "notification-unfollow-{cat_id}",
                                                                class: "px-2 py-0.5 rounded-full bg-surface hover:bg-surface-hover text-text",
                                                                title: "Stop following",
                                                                onclick: move |_| toggle_subscription(board_id.clone(), cat.clone()),
                                                                "{cat_name} ✕"
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Follow / unfollow for the category being viewed.
#[component]
pub fn FollowButton(board_id: String, category: MessageId) -> Element {
    let subs = subscriptions_snapshot();
    let following = subs.is_subscribed(&board_id, &category);
    rsx! {
        button {
            "data-testid": "forum-category-subscribe",
            "aria-pressed": if following { "true" } else { "false" },
            class: if following {
                "px-3 py-1.5 rounded-lg bg-accent text-text-inverse text-sm"
            } else {
                "px-3 py-1.5 rounded-lg bg-surface hover:bg-surface-hover text-text text-sm"
            },
            title: if following { "Stop notifying me of new posts here" } else { "Notify me of new posts here, even in Mentions & replies mode" },
            onclick: move |_| toggle_subscription(board_id.clone(), category.clone()),
            if following { "🔔 Following" } else { "🔕 Follow" }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{board, msg};
    use super::*;
    use river_core::room_state::member::MemberId;

    fn id(h: i64) -> MessageId {
        MessageId(freenet_scaffold::util::FastHash(h))
    }

    /// 10 a category, 11 a subcategory; 20 your post in 11; 21 a reply to
    /// it; 30 a post in 11; 40 a root post mentioning you; 50 a root post.
    fn sample() -> BoardView {
        let me = MemberId(freenet_scaffold::util::FastHash(77));
        let mut mine = msg(20, Some(11), false);
        mine.is_self = true;
        mine.author_id = me;
        let mut mention = msg(40, None, false);
        mention.text = format!("hello {}", river_core::mention::encode_mention(me, "Me"));
        let mut b = board(vec![
            msg(10, None, true),
            msg(11, Some(10), true),
            mine,
            msg(21, Some(20), false),
            msg(30, Some(11), false),
            mention,
            msg(50, None, false),
        ]);
        b.self_id = Some(me);
        b
    }

    fn reasons(items: &[Item]) -> Vec<(i64, Reason)> {
        let mut v: Vec<_> = items.iter().map(|i| (i.id.0 .0, i.reason)).collect();
        v.sort_by_key(|x| x.0);
        v
    }

    #[test]
    fn the_mode_decides_what_is_listed() {
        let b = sample();
        let marks = BoardMarks::new(0);
        let none = BTreeSet::new();
        let all = items_for_board(&b, "B", &marks, NotificationMode::All, &none);
        assert_eq!(
            reasons(&all),
            vec![
                (21, Reason::Reply),
                (30, Reason::New),
                (40, Reason::Mention),
                (50, Reason::New)
            ]
        );
        let mentions =
            items_for_board(&b, "B", &marks, NotificationMode::MentionsAndReplies, &none);
        assert_eq!(
            reasons(&mentions),
            vec![(21, Reason::Reply), (40, Reason::Mention)]
        );
        assert!(items_for_board(&b, "B", &marks, NotificationMode::Muted, &none).is_empty());
    }

    #[test]
    fn a_followed_category_lists_its_posts_and_reading_clears_items() {
        let b = sample();
        let mut subs = Subscriptions::default();
        assert!(subs.toggle(&b.board_id(), &id(10)));
        let set = subs.boards.get(&b.board_id()).unwrap().clone();
        let mut marks = BoardMarks::new(0);
        let items = items_for_board(&b, "B", &marks, NotificationMode::MentionsAndReplies, &set);
        assert_eq!(
            reasons(&items),
            vec![
                (21, Reason::Reply),
                (30, Reason::Subscribed),
                (40, Reason::Mention)
            ],
            "a post in a subcategory of a followed category"
        );
        marks.mark_thread(&id(30), 30_000);
        let items = items_for_board(&b, "B", &marks, NotificationMode::MentionsAndReplies, &set);
        assert!(!items.iter().any(|i| i.id == id(30)));
        assert!(
            items.windows(2).all(|w| w[0].time >= w[1].time),
            "newest first"
        );
    }

    #[test]
    fn subscriptions_toggle_and_are_bounded() {
        let mut s = Subscriptions::default();
        assert!(s.toggle("b", &id(1)));
        assert!(s.is_subscribed("b", &id(1)));
        assert!(s.toggle("b", &id(1)));
        assert!(!s.is_subscribed("b", &id(1)));
        assert!(s.boards.is_empty());
        for i in 0..MAX_SUBSCRIPTIONS as i64 {
            assert!(s.toggle("b", &id(i)));
        }
        assert!(!s.toggle("c", &id(1)), "over the cap");
        assert!(s.toggle("b", &id(0)), "unsubscribing still works");
    }
}
