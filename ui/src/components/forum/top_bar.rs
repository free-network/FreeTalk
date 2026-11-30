//! The bar under the board selector: your identity on the board, navigation,
//! the direct-message inbox, and the compose / new-category buttons for the
//! category being viewed.

use super::category::open_create_category;
use super::compose::open_compose;
use super::routes::Route;
use super::{current_board, parse_id};
use crate::components::app::{EDIT_ROOM_MODAL, MEMBER_INFO_MODAL, NOTIFICATION_MODAL};
use crate::components::back_to_chat::CountBadge;
use crate::components::conversation::avatar;
use crate::components::room_list::dm_rail_section::{dm_inbox_counts, DmRailSection};
use crate::room_data::SendMessageError;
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
        Route::Category { category_id, .. } => parse_id(category_id),
        _ => None,
    };
    let board_id = board.board_id();
    let (self_name, self_hue, can_post, banned) = {
        let rooms = crate::components::app::ROOMS.try_read();
        match rooms.as_ref().ok().and_then(|r| r.map.get(&board.owner_vk)) {
            Some(room) => {
                let self_vk = room.self_verifying_key();
                let name = self_vk
                    .map(|vk| crate::components::conversation::own_display_name(room, &vk))
                    .unwrap_or_default();
                // The same salted hue your posts' avatars use (message_card.rs).
                let hue = self_vk.and_then(|vk| {
                    crate::avatar_salt::salt_for_render(&room.owner_vk.to_bytes())
                        .map(|salt| avatar::display_hue(&salt, &vk.to_bytes()))
                });
                let p = room.can_participate();
                (
                    name,
                    hue,
                    p.is_ok(),
                    matches!(p, Err(SendMessageError::UserBanned)),
                )
            }
            None => {
                crate::util::signal_guard::schedule_nudge();
                (String::new(), None, false, false)
            }
        }
    };
    let avatar_class = if self_hue.is_some() {
        "msg-avatar msg-avatar-hued msg-avatar-self"
    } else {
        "msg-avatar msg-avatar-self"
    };
    let avatar_style = avatar::avatar_style(self_hue);
    let initials = avatar::initials(&self_name);
    let self_id = board.self_id;
    let nav_link = "flex items-center gap-2 px-4 py-2.5 bg-surface hover:bg-surface-hover text-text font-medium rounded-xl";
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
        if board.is_admin {
            Link { to: Route::Admin { board_id: board_id.clone() }, class: nav_link, onclick: move |_| menu_open.set(false), "⚙ Admin" }
            if !board.awaiting_sync {
            button {
                "data-testid": "new-category-button",
                class: "flex items-center gap-2 px-4 py-2.5 bg-accent hover:bg-accent-hover text-white font-medium rounded-xl",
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
                div { class: "hidden md:flex items-center gap-3", {links.clone()} }
                DmInbox {}
                button {
                    "data-testid": "forum-notification-button",
                    class: "p-3 bg-surface hover:bg-surface-hover text-text rounded-xl",
                    title: "Notification settings",
                    "aria-label": "Notification settings",
                    onclick: {
                        let owner_vk = board.owner_vk;
                        move |_| crate::util::defer(move || NOTIFICATION_MODAL.write().room = Some(owner_vk))
                    },
                    "🔔"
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
                        }
                    }
                }
                if board.awaiting_sync {
                    span { class: "px-4 py-2 text-sm text-text-muted", "data-testid": "forum-top-bar-syncing", "Syncing…" }
                } else if can_post {
                    button {
                        "data-testid": "compose-post-button",
                        class: "px-4 py-2.5 bg-accent hover:bg-accent-hover text-white rounded-xl",
                        title: "Compose post",
                        onclick: move |_| open_compose(category.clone()),
                        "✎ Post"
                    }
                } else if banned {
                    span { class: "px-4 py-2 text-sm text-red-500", "You have been banned from this board." }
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
