//! The bar under the board selector: your identity on the board, navigation,
//! the direct-message inbox, and the compose / new-category buttons for the
//! category being viewed.

use super::category::open_create_category;
use super::compose::open_compose;
use super::routes::Route;
use super::{current_board, parse_id, PostBlock};
use crate::components::app::{EDIT_ROOM_MODAL, MEMBER_INFO_MODAL};
use crate::components::back_to_chat::CountBadge;
use crate::components::conversation::avatar;
use crate::components::room_list::dm_rail_section::{dm_inbox_counts, DmRailSection};
use dioxus::prelude::*;

#[component]
pub fn TopBar() -> Element {
    let mut menu_open = use_signal(|| false);
    let route = use_route::<Route>();
    let Some(board) = current_board() else {
        return rsx! {};
    };
    // Posts and categories created here go under the category being viewed.
    let category = match &route {
        Route::Category { category_id, .. } | Route::CategoryPage { category_id, .. } => {
            parse_id(category_id)
        }
        _ => None,
    };
    let board_id = board.board_id();
    let (self_name, self_hue) = {
        let rooms = crate::components::app::ROOMS.try_read();
        match rooms.as_ref().ok().and_then(|r| r.map.get(&board.owner_vk)) {
            Some(room) => {
                let self_vk = room.self_verifying_key();
                let name = self_vk
                    .filter(|_| board.self_id.is_some())
                    .map(|vk| crate::components::conversation::own_display_name(room, &vk))
                    .unwrap_or_default();
                // The same salted hue your posts' avatars use (message_card.rs).
                let hue = self_vk.and_then(|vk| {
                    crate::avatar_salt::salt_for_render(&room.owner_vk.to_bytes())
                        .map(|salt| avatar::display_hue(&salt, &vk.to_bytes()))
                });
                (name, hue)
            }
            None => {
                crate::util::signal_guard::schedule_nudge();
                (String::new(), None)
            }
        }
    };
    // A non-member (or a name still being decrypted) is "You", not a blank.
    let self_name = if self_name.trim().is_empty() {
        "You".to_string()
    } else {
        self_name
    };
    let post_block = board.post_block_reason().err();
    let avatar_class = if self_hue.is_some() {
        "msg-avatar msg-avatar-hued msg-avatar-self"
    } else {
        "msg-avatar msg-avatar-self"
    };
    let avatar_style = avatar::avatar_style(self_hue);
    let initials = avatar::initials(&self_name);
    let self_id = board.self_id;
    let nav_link = "flex items-center gap-2 px-3 py-2.5 bg-surface hover:bg-surface-hover text-text font-medium rounded-xl whitespace-nowrap";
    let links = rsx! {
        Link { to: Route::Board { board_id: board_id.clone() }, class: nav_link, onclick: move |_| menu_open.set(false), "📝 Posts" }
        Link { to: Route::Members { board_id: board_id.clone() }, class: nav_link, onclick: move |_| menu_open.set(false), "👥 Members" }
        Link { to: Route::Events { board_id: board_id.clone() }, class: nav_link, onclick: move |_| menu_open.set(false), "🕑 Latest events" }
        // River's board details: name, description, public link, and Leave
        // board for everyone (the owner also edits them here).
        button {
            "data-testid": "forum-board-details-button",
            class: nav_link,
            onclick: {
                let owner_vk = board.owner_vk;
                move |_| {
                    menu_open.set(false);
                    crate::util::defer(move || EDIT_ROOM_MODAL.write().room = Some(owner_vk));
                }
            },
            "ℹ Board details"
        }
        if !board.is_admin && super::moderate::Powers::of(&board).moderates_anything() {
            Link { to: Route::Admin { board_id: board_id.clone() }, class: nav_link, "data-testid": "moderator-admin-link", onclick: move |_| menu_open.set(false), "⚙ Moderation" }
        }
        if board.is_admin {
            Link { to: Route::Admin { board_id: board_id.clone() }, class: nav_link, onclick: move |_| menu_open.set(false), "⚙ Admin" }
            if !board.awaiting_sync {
            button {
                "data-testid": "new-category-button",
                class: "flex items-center gap-2 px-3 py-2.5 bg-accent hover:bg-accent-hover text-text-inverse font-medium rounded-xl whitespace-nowrap",
                onclick: {
                    let category = category.clone();
                    move |_| {
                        menu_open.set(false);
                        open_create_category(category.clone());
                    }
                },
                "📁 Category"
            }
            }
        }
    };

    rsx! {
        div { class: "flex items-center justify-between gap-3 px-4 py-3 border-b border-border", "data-testid": "forum-top-bar",
            div {
                class: "flex items-center gap-3 cursor-pointer min-w-0",
                onclick: move |_| {
                    if let Some(id) = self_id {
                        crate::util::defer(move || MEMBER_INFO_MODAL.with_mut(|m| m.member = Some(id)));
                    }
                },
                if self_id.is_some() {
                    span {
                        "aria-hidden": "true",
                        "data-testid": "forum-self-avatar",
                        class: avatar_class,
                        style: avatar_style,
                        "{initials}"
                    }
                }
                span { class: "text-2xl font-medium text-text truncate", "{self_name}" }
                if board.is_admin {
                    span { class: "text-lg", title: if board.is_owner { "Board owner" } else { "Admin" }, "👑" }
                }
                // Debug builds' sample board (crate::local_only).
                {crate::local_only::local_only_badge(&board.owner_vk, "forum-top-bar-local-only", "px-2 py-1 text-xs rounded-lg bg-surface text-amber-500 whitespace-nowrap")}
            }
            div { class: "flex items-center gap-3",
                div { class: "hidden md:flex items-center gap-2", {links.clone()} }
                Link {
                    to: Route::BoardSearch { board_id: board_id.clone() },
                    "data-testid": "forum-search-link",
                    class: "p-3 bg-surface hover:bg-surface-hover text-text rounded-xl",
                    title: "Search",
                    "aria-label": "Search",
                    "🔍"
                }
                DmInbox {}
                Link {
                    to: Route::Notifications {},
                    "data-testid": "forum-notification-button",
                    class: "relative p-3 bg-surface hover:bg-surface-hover text-text rounded-xl",
                    title: "Notifications",
                    "aria-label": "Notifications",
                    "🔔"
                    NotificationCount { testid: "forum-notification-count" }
                }
                div { class: "relative md:hidden",
                    button {
                        "data-testid": "forum-menu-button",
                        class: "p-3 bg-surface hover:bg-surface-hover text-text rounded-xl",
                        onclick: move |_| menu_open.set(!menu_open()),
                        "☰"
                    }
                    if menu_open() {
                        div { class: "fixed inset-0 z-10", onclick: move |_| menu_open.set(false) }
                        div { class: "absolute right-0 top-full mt-2 bg-panel shadow-lg rounded-xl z-20 min-w-48 flex flex-col gap-1 p-2",
                            {links}
                            Link { to: Route::Drafts {}, class: nav_link, "data-testid": "forum-menu-drafts-link", onclick: move |_| menu_open.set(false), "📝 " DraftsLabel {} }
                        }
                    }
                }
                if board.awaiting_sync {
                    span { class: "px-4 py-2 text-sm text-text-muted", "data-testid": "forum-top-bar-syncing", "Syncing…" }
                } else if let Some(r) = board.restricted_block(category.as_ref()) {
                    button {
                        "data-testid": "compose-post-button-restricted",
                        class: "px-4 py-2.5 bg-surface text-text-muted rounded-xl cursor-not-allowed",
                        disabled: true,
                        title: r.notice(),
                        "aria-label": "Post: {r.notice()}",
                        "🔒 Post"
                    }
                } else if post_block.is_none() {
                    button {
                        "data-testid": "compose-post-button",
                        class: "px-4 py-2.5 bg-accent hover:bg-accent-hover text-text-inverse rounded-xl whitespace-nowrap",
                        title: "Compose post",
                        onclick: move |_| open_compose(category.clone()),
                        "✎ Post"
                    }
                } else if post_block == Some(PostBlock::Banned) {
                    span { class: "px-4 py-2 text-sm text-red-500", "data-testid": "forum-top-bar-banned", "You have been banned from this board." }
                } else if let Some(reason) = post_block {
                    button {
                        "data-testid": "compose-post-button-disabled",
                        class: "px-4 py-2.5 bg-surface text-text-muted rounded-xl cursor-not-allowed",
                        disabled: true,
                        title: post_block_tooltip(reason),
                        "aria-label": "Post: {post_block_tooltip(reason)}",
                        "✎ Post"
                    }
                }
            }
        }
    }
}

/// ✉ with the DM unread count; opens River's DM rail (`DmRailSection`), so
/// the threads, unread counts, archiving and the thread modal are River's.
#[component]
fn DmInbox() -> Element {
    let mut open = use_signal(|| false);
    // Opening a thread from the list shows River's thread modal; close the
    // dropdown so it is not left open behind it. Keyed on OPEN_DM_THREAD
    // rather than on row clicks, so archiving or "Archived (N)" keep it open.
    use_effect(move || {
        crate::util::signal_guard::anchor();
        let Ok(thread) = crate::components::direct_messages::OPEN_DM_THREAD.try_read() else {
            crate::util::signal_guard::schedule_nudge();
            return;
        };
        if thread.is_some() && *open.peek() {
            open.set(false);
        }
    });
    let counts = use_memo(dm_inbox_counts);
    let (threads, unread, archived) = *counts.read();
    let label = if unread > 0 {
        format!("Direct messages, {unread} unread")
    } else {
        "Direct messages".to_string()
    };
    rsx! {
        div { class: "relative",
            button {
                "data-testid": "forum-dm-inbox-button",
                class: "relative p-3 bg-surface hover:bg-surface-hover text-text rounded-xl",
                title: "Direct messages",
                "aria-label": "{label}",
                "aria-expanded": if open() { "true" } else { "false" },
                onclick: move |_| open.set(!open()),
                "✉"
                CountBadge { count: unread, position: "-top-1 -right-1", testid: "forum-dm-unread-badge" }
            }
            if open() {
                div { class: "fixed inset-0 z-10", onclick: move |_| open.set(false) }
                div {
                    "data-testid": "forum-dm-inbox",
                    class: "absolute right-0 top-full mt-2 bg-panel shadow-lg rounded-xl z-20 w-72 max-h-[70vh] overflow-y-auto py-1",
                    if threads == 0 && archived == 0 {
                        p { class: "px-4 py-3 text-sm text-text-muted", "data-testid": "forum-dm-inbox-empty",
                            "No direct messages yet. Open a member's profile to send one."
                        }
                    } else {
                        DmRailSection {}
                    }
                }
            }
        }
    }
}

/// The number of notifications (forum::notify) as a badge; nothing at 0.
#[component]
pub fn NotificationCount(testid: &'static str) -> Element {
    let count = super::notify::count_snapshot();
    rsx! {
        CountBadge { count, position: "-top-1 -right-1", testid }
    }
}

/// "Notifications (N)", for the front page.
#[component]
pub fn NotificationsLabel() -> Element {
    let n = super::notify::count_snapshot();
    rsx! {
        span { "data-testid": "notifications-count", "data-count": "{n}",
            if n == 0 { "Notifications" } else { "Notifications ({n})" }
        }
    }
}

/// "Drafts (N)" (forum::drafts).
#[component]
pub fn DraftsLabel() -> Element {
    let n = super::drafts::drafts_snapshot().len();
    rsx! {
        span { "data-testid": "drafts-count", "data-count": "{n}",
            if n == 0 { "Drafts" } else { "Drafts ({n})" }
        }
    }
}

/// Why the Post button is disabled, as its tooltip.
fn post_block_tooltip(reason: PostBlock) -> &'static str {
    match reason {
        PostBlock::NotMember => "You're not a member of this board yet. A member has to invite you.",
        PostBlock::Banned => "You have been banned from this board.",
        PostBlock::MissingSecret => {
            "This private board's key hasn't reached this device yet, so you can't post until it does."
        }
        PostBlock::NoKey => "This device doesn't hold your key for this board, so you can't post here.",
    }
}
