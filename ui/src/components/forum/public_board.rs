//! A public board opened by its link (`?room=<owner key>`), shown as a
//! forum, read-only.
//!
//! The link opens River's viewer ([`crate::public_room::VIEWED_ROOM`]), which
//! fetches and subscribes to the board without membership and keeps it out of
//! `ROOMS`. The forum views read `ROOMS` through `current_board()` and route
//! by URL, so this view builds its own [`BoardView`] from the viewer's state
//! and keeps its place (root, a category, a post) in a local signal.
//! River's viewer pane stays mounted beside it (app.rs), because it drives the
//! fetch and the subscription; "Chat view & join" switches back to it, which is
//! also where a visitor joins.

use super::message_card::{CardStyle, MessageCard, PendingDelete};
use super::{board_view, BoardView, ForumMessage};
use crate::public_room::{ViewedRoomStatus, VIEWED_ROOM};
use crate::room_data::RoomData;
use dioxus::prelude::*;
use ed25519_dalek::VerifyingKey;
use river_core::room_state::message::MessageId;
use river_core::room_state::ChatRoomStateV1;

/// Show the viewed board as River's chat (with its join flow) rather than as
/// a forum. Session only.
pub static PUBLIC_AS_CHAT: GlobalSignal<bool> = Global::new(|| false);

/// Provided by [`PublicBoard`]: its cards' board is a visitor `RoomData` that
/// is not in `ROOMS`, so [`MessageCard`] must not open the member modal (it
/// reads `CURRENT_ROOM`/`ROOMS` and would show another board's member).
#[derive(Clone, Copy)]
pub struct PublicBoardView;

/// Where in the board the visitor is.
#[derive(Clone, PartialEq)]
enum Place {
    Root,
    Category(MessageId),
    Post(MessageId),
}

/// The viewed board's state, when it is a public board's.
pub fn viewed_public_state() -> Option<(VerifyingKey, ChatRoomStateV1)> {
    crate::util::signal_guard::anchor();
    let Ok(viewed) = VIEWED_ROOM.try_read() else {
        crate::util::signal_guard::schedule_nudge();
        return None;
    };
    let viewed = viewed.as_ref()?;
    match (&viewed.status, viewed.owner_vk) {
        (ViewedRoomStatus::Public(state), Some(vk)) => Some((vk, (**state).clone())),
        _ => None,
    }
}

/// The viewed board's owner when its public state has arrived, without
/// subscribing (leftovers: the board index sync reads its index).
pub fn viewed_public_owner() -> Option<VerifyingKey> {
    let viewed = VIEWED_ROOM.try_peek().ok()?;
    let viewed = viewed.as_ref()?;
    match viewed.status {
        ViewedRoomStatus::Public(_) => viewed.owner_vk,
        _ => None,
    }
}

/// The viewed board's owner, without subscribing (read once, in hooks).
fn viewed_owner() -> Option<VerifyingKey> {
    VIEWED_ROOM.try_peek().ok()?.as_ref()?.owner_vk
}

/// Whether the viewed board's public state has arrived (cheap: no clone).
pub fn viewed_is_public() -> bool {
    crate::util::signal_guard::anchor();
    match VIEWED_ROOM.try_read() {
        Ok(v) => v
            .as_ref()
            .is_some_and(|v| matches!(v.status, ViewedRoomStatus::Public(_))),
        Err(_) => {
            crate::util::signal_guard::schedule_nudge();
            false
        }
    }
}

/// FreeTalk's bar above a board link that is still being looked up: River's
/// pane under it says where the lookup stands and has its own Close.
#[component]
pub fn PublicBoardBar() -> Element {
    rsx! {
        div {
            "data-testid": "public-board-loading-bar",
            class: "flex items-center gap-2 px-4 py-3 border-b border-border bg-panel font-bold text-xl text-text",
            img { src: asset!("/assets/freetalk_logo.svg"), class: "w-8 h-8", alt: "" }
            span { "FreeTalk" }
        }
    }
}

/// Above River's chat view of a viewed board: back to the forum view.
#[component]
pub fn OpenAsForumBar() -> Element {
    rsx! {
        div { class: "flex items-center justify-between gap-3 px-4 py-2 border-b border-border bg-panel",
            span { class: "text-sm text-text-muted", "This is the board's chat view." }
            button {
                "data-testid": "public-board-open-as-forum",
                class: "px-4 py-2 bg-accent hover:bg-accent-hover text-text-inverse rounded-xl",
                onclick: move |_| crate::util::defer(|| *PUBLIC_AS_CHAT.write() = false),
                "📋 Open as forum"
            }
        }
    }
}

/// A `RoomData` for a board this device is not a member of: no identity, no
/// secrets. Only for building a read-only [`BoardView`]; never put in `ROOMS`.
fn visitor_room_data(owner_vk: VerifyingKey, room_state: ChatRoomStateV1) -> RoomData {
    RoomData {
        owner_vk,
        room_state,
        self_sk: None,
        self_vk: None,
        contract_key: crate::util::owner_vk_to_contract_key(&owner_vk),
        last_read_message_id: None,
        secrets: Default::default(),
        current_secret_version: None,
        last_secret_rotation: None,
        key_migrated_to_delegate: false,
        self_authorized_member: None,
        invite_chain: vec![],
        self_member_info: None,
        self_nickname: None,
        previous_contract_key: None,
        rekey_merge: Default::default(),
        own_purges: Default::default(),
        invitation_secrets: Default::default(),
    }
}

#[component]
pub fn PublicBoard() -> Element {
    use_context_provider(|| PublicBoardView);
    use_hook(super::permalink::install_permalink_click_interceptor);
    // A permalink in the page's fragment (`?room=<board>#/board/<board>/post/...`)
    // opens its post, and its reply highlighted.
    let start = use_hook(|| {
        let link = super::permalink::current_fragment()?;
        (Some(link.board) == viewed_owner()).then_some(link)
    });
    let start_category = use_hook(|| {
        let owner = viewed_owner()?;
        current_hash().and_then(|h| category_of_fragment(&h, &owner))
    });
    let mut place = use_signal(|| match (&start, &start_category) {
        (Some(link), _) => Place::Post(link.post.clone()),
        (None, Some(c)) => Place::Category(c.clone()),
        (None, None) => Place::Root,
    });
    let mut highlight = use_signal(|| start.as_ref().and_then(|l| l.reply.clone()));
    // Nothing here is deletable (a visitor can act on nothing); MessageCard
    // wants the handle.
    let pending_delete: PendingDelete = use_signal(|| None);
    let on_open = use_callback(move |id: MessageId| {
        highlight.set(None);
        place.set(Place::Post(id));
    });
    // A permalink clicked inside a post (forum::permalink) opens here.
    use_effect(move || {
        crate::util::signal_guard::anchor();
        let request = match super::permalink::PERMALINK_REQUEST.try_read() {
            Ok(r) => r.clone(),
            Err(_) => {
                crate::util::signal_guard::schedule_nudge();
                return;
            }
        };
        let Some(link) = request else { return };
        // Cleared here, synchronously (dioxus-signal-safety.md).
        *super::permalink::PERMALINK_REQUEST.write() = None;
        if Some(link.board) == viewed_owner() {
            highlight.set(link.reply);
            place.set(Place::Post(link.post));
        }
    });
    // The address bar follows the visitor's place, so it can be copied and
    // reloaded (`?room=` stays; the fragment names the place).
    use_effect(move || {
        let (p, h) = (place(), highlight());
        if let Some(owner) = viewed_owner() {
            replace_fragment(place_fragment(&owner, &p, h.as_ref()));
        }
    });
    let Some((owner_vk, state)) = viewed_public_state() else {
        return rsx! { div { class: "flex-1" } };
    };
    let room = visitor_room_data(owner_vk, state);
    let name = room.display_name();
    let index = crate::board_index::index_for(&owner_vk);
    let board = board_view(&room, index.as_deref());

    let body = match place() {
        Place::Post(id) => match board.find(&id).cloned() {
            Some(post) => {
                rsx! { PublicPost { board: board.clone(), post, pending_delete, place, highlight: highlight() } }
            }
            None => rsx! { Empty { text: "Post not found." } },
        },
        Place::Category(id) => match board.find(&id).filter(|m| m.is_category()).cloned() {
            Some(cat) => rsx! {
                PublicList { board: board.clone(), category: Some(cat), pending_delete, place, on_open }
            },
            None => rsx! { Empty { text: "Category not found." } },
        },
        Place::Root => rsx! {
            PublicList { board: board.clone(), category: None, pending_delete, place, on_open }
        },
    };

    rsx! {
        div { class: "flex-1 flex flex-col min-h-0", "data-testid": "public-board",
            div { class: "flex items-center justify-between gap-3 px-4 py-3 border-b border-border",
                button {
                    "data-testid": "public-board-home",
                    class: "text-2xl font-medium text-text truncate min-w-0 text-left",
                    onclick: move |_| place.set(Place::Root),
                    "{name}"
                }
                div { class: "flex items-center gap-3 flex-shrink-0",
                    span { class: "hidden sm:inline text-sm text-text-muted", "Read-only: you are not a member" }
                    button {
                        "data-testid": "public-board-chat-view",
                        class: "px-4 py-2.5 bg-accent hover:bg-accent-hover text-text-inverse rounded-xl",
                        title: "River's chat view of this board, where you can join it",
                        onclick: move |_| crate::util::defer(|| *PUBLIC_AS_CHAT.write() = true),
                        "💬 Chat view & join"
                    }
                    button {
                        "data-testid": "public-board-close",
                        class: "px-4 py-2.5 bg-surface hover:bg-surface-hover text-text rounded-xl",
                        onclick: move |_| {
                            // The router must not then open a post of a board
                            // the visitor is not a member of.
                            super::permalink::clear_fragment();
                            crate::public_room::close();
                        },
                        "Close"
                    }
                }
            }
            div { class: "flex-1 overflow-y-auto",
                div { class: "max-w-4xl mx-auto px-4 py-6", {body} }
            }
        }
    }
}

#[component]
fn Empty(text: String) -> Element {
    rsx! {
        div { class: "flex flex-col items-center justify-center h-64 text-text-muted",
            p { class: "text-xl", "{text}" }
        }
    }
}

/// The categories and posts at the root or in `category`.
#[component]
fn PublicList(
    board: BoardView,
    category: Option<ForumMessage>,
    pending_delete: PendingDelete,
    place: Signal<Place>,
    on_open: EventHandler<MessageId>,
) -> Element {
    let id = category.as_ref().map(|c| c.id.clone());
    let path = id
        .as_ref()
        .map(|c| board.category_path(c))
        .unwrap_or_default();
    let categories = board.categories_in(id.as_ref());
    // Leftovers: the root lists categories under the board index's home-page
    // groups, as the forum does.
    let groups: Vec<(Option<super::BoardGroup>, Vec<ForumMessage>)> = if id.is_none() {
        board.grouped_top_level()
    } else {
        vec![(None, categories.clone())]
    };
    let posts = board.posts_in(id.as_ref());
    rsx! {
        if !path.is_empty() {
            nav { class: "flex items-center gap-2 mb-6 text-sm flex-wrap", "data-testid": "public-board-breadcrumbs",
                button { class: "text-accent", "data-testid": "public-board-crumb-home", onclick: move |_| place.set(Place::Root), "🏠 Home" }
                for crumb in path {
                    span { key: "{crumb.id_string()}", class: "text-text-muted", "/" }
                    button {
                        "data-testid": "public-board-crumb-{crumb.id_string()}",
                        class: "text-accent",
                        onclick: {
                            let id = crumb.id.clone();
                            move |_| place.set(Place::Category(id.clone()))
                        },
                        "{category_icon(&crumb)} {crumb.title}"
                    }
                }
            }
        }
        if categories.is_empty() && posts.is_empty() {
            Empty { text: "No content yet." }
        }
        if !categories.is_empty() {
            h2 { class: "text-lg font-semibold text-text-muted mb-4",
                if id.is_some() { "Subcategories" } else { "Categories" }
            }
            div { class: "mb-8", "data-testid": "public-category-list",
                for (group, cats) in groups {
                    if let Some(g) = group.clone() {
                        h3 { class: "text-base font-semibold text-text mb-2", "data-testid": "public-category-group-{super::id_string(&g.id)}", "{g.name}" }
                    }
                    div { class: "grid grid-cols-1 md:grid-cols-2 lg:grid-cols-3 gap-4 mb-6",
                        for cat in cats {
                            button {
                                key: "{cat.id_string()}",
                                "data-testid": "public-category-item-{cat.id_string()}",
                                class: "text-left bg-panel rounded-xl border border-border shadow-sm overflow-hidden hover:border-accent/50 transition-all",
                                onclick: {
                                    let id = cat.id.clone();
                                    move |_| place.set(Place::Category(id.clone()))
                                },
                                div { class: "h-2", style: "background-color: {category_color(&cat)};" }
                                div { class: "p-4 flex items-center gap-3",
                                    span { class: "text-3xl", "{category_icon(&cat)}" }
                                    div { class: "min-w-0",
                                        h3 { class: "font-semibold text-text truncate", "{cat.title}" }
                                        if !cat.text.is_empty() {
                                            p { class: "text-sm text-text-muted truncate", "{cat.text}" }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        if !posts.is_empty() {
            h2 { class: "text-lg font-semibold text-text-muted mb-4", "Posts" }
            div { class: "space-y-6", "data-testid": "public-post-list",
                for post in posts {
                    MessageCard {
                        key: "{post.id_string()}",
                        board: board.clone(),
                        message: post.clone(),
                        style: CardStyle::Summary,
                        pending_delete,
                        on_open,
                    }
                }
            }
        }
    }
}

/// One post and its replies.
#[component]
fn PublicPost(
    board: BoardView,
    post: ForumMessage,
    pending_delete: PendingDelete,
    place: Signal<Place>,
    /// A permalink's reply, highlighted
    highlight: Option<MessageId>,
) -> Element {
    let back = match post.parent.as_ref().and_then(|p| board.find(p)) {
        Some(c) if c.is_category() => Place::Category(c.id.clone()),
        _ => Place::Root,
    };
    let replies = board.replies_to(&post.id);
    rsx! {
        div { class: "space-y-6",
            button {
                "data-testid": "public-post-back",
                class: "text-accent",
                onclick: move |_| place.set(back.clone()),
                "← Back"
            }
            MessageCard {
                board: board.clone(),
                message: post.clone(),
                style: CardStyle::Full,
                pending_delete,
            }
            div {
                h3 { class: "text-lg font-semibold text-text-muted border-b border-border pb-2 mb-4", "Replies" }
                if replies.is_empty() {
                    p { class: "text-text-muted", "No replies yet." }
                }
                div { class: "space-y-2",
                    for reply in replies {
                        MessageCard {
                            key: "{reply.id_string()}",
                            board: board.clone(),
                            message: reply.clone(),
                            style: CardStyle::Reply,
                            pending_delete,
                            highlight: highlight.clone(),
                        }
                    }
                }
            }
        }
    }
}

/// The fragment for a place: a post's permalink (with its reply), a
/// category's route, nothing for the root.
fn place_fragment(
    owner: &VerifyingKey,
    place: &Place,
    reply: Option<&MessageId>,
) -> Option<String> {
    match place {
        Place::Root => None,
        Place::Post(post) => {
            Some(super::permalink::Permalink::new(*owner, post.clone(), reply.cloned()).fragment())
        }
        Place::Category(c) => Some(format!(
            "#/board/{}/category/{}",
            bs58::encode(owner.as_bytes()).into_string(),
            super::id_string(c)
        )),
    }
}

/// The category a `#/board/<owner>/category/<id>` fragment names on
/// `owner`'s board.
fn category_of_fragment(hash: &str, owner: &VerifyingKey) -> Option<MessageId> {
    let path = hash.strip_prefix('#').unwrap_or(hash);
    let parts: Vec<&str> = path.strip_prefix('/')?.split('/').collect();
    match parts.as_slice() {
        ["board", b, "category", c] if *b == bs58::encode(owner.as_bytes()).into_string() => {
            super::parse_id(c)
        }
        _ => None,
    }
}

fn current_hash() -> Option<String> {
    #[cfg(target_arch = "wasm32")]
    {
        web_sys::window()?.location().hash().ok()
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        None
    }
}

/// Replace the page's fragment without a navigation (`?room=` stays).
fn replace_fragment(fragment: Option<String>) {
    #[cfg(target_arch = "wasm32")]
    {
        let Some(window) = web_sys::window() else {
            return;
        };
        let location = window.location();
        if location.hash().ok().as_deref().unwrap_or_default()
            == fragment.as_deref().unwrap_or_default()
        {
            return;
        }
        let url = format!(
            "{}{}{}",
            location.pathname().unwrap_or_default(),
            location.search().unwrap_or_default(),
            fragment.unwrap_or_default()
        );
        if let Ok(history) = window.history() {
            let _ = history.replace_state_with_url(&wasm_bindgen::JsValue::NULL, "", Some(&url));
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    let _ = fragment;
}

fn category_icon(m: &ForumMessage) -> String {
    m.category
        .as_ref()
        .and_then(|c| c.icon.clone())
        .unwrap_or_else(|| "📁".to_string())
}

fn category_color(m: &ForumMessage) -> String {
    m.category
        .as_ref()
        .map(|c| c.color.clone())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fragment_names_the_place_and_reads_back() {
        let owner = ed25519_dalek::SigningKey::from_bytes(&[3; 32]).verifying_key();
        let id = |h| MessageId(freenet_scaffold::util::FastHash(h));
        assert_eq!(place_fragment(&owner, &Place::Root, None), None);
        let post = place_fragment(&owner, &Place::Post(id(5)), Some(&id(6))).unwrap();
        let link = super::super::permalink::Permalink::parse(&post).unwrap();
        assert_eq!((link.post, link.reply), (id(5), Some(id(6))));
        let cat = place_fragment(&owner, &Place::Category(id(-7)), None).unwrap();
        assert_eq!(category_of_fragment(&cat, &owner), Some(id(-7)));
        let other = ed25519_dalek::SigningKey::from_bytes(&[4; 32]).verifying_key();
        assert_eq!(category_of_fragment(&cat, &other), None, "another board's");
    }

    /// A visitor's board has no identity, so nothing on it is actionable
    /// (`board_view` turns that into `self_id: None` and a post block).
    #[test]
    fn a_visitors_board_has_no_identity() {
        let owner = ed25519_dalek::SigningKey::from_bytes(&[3; 32]).verifying_key();
        let room = visitor_room_data(owner, ChatRoomStateV1::default());
        assert_eq!(room.self_member_id(), None);
        assert!(room.signing_key().is_none());
        assert!(room.can_participate().is_err());
        assert_eq!(
            room.contract_key,
            crate::util::owner_vk_to_contract_key(&owner)
        );
    }
}
