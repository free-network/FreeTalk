//! The board's category tree and post lists, and a single post with its
//! reply thread.

use super::category::CategoryCard;
use super::compose::open_compose;
use super::message_card::{CardStyle, DeleteConfirm, DeleteKind, MessageCard};
use super::routes::Route;
use super::{current_board, parse_id, BoardView, ForumMessage, PostBlock};
use crate::components::conversation::not_member_notification::NotMemberNotification;
use crate::components::loading_dots::SmallDots;
use dioxus::prelude::*;
use river_core::room_state::message::MessageId;

/// Shown in place of "No content yet" while the board awaits its first sync.
#[component]
fn Syncing() -> Element {
    rsx! {
        div {
            "data-testid": "forum-sync-notice",
            class: "flex items-center justify-center gap-3 h-64 text-text-muted",
            SmallDots { test_id: "forum-sync-dots" }
            p { class: "text-xl", "Syncing board state from the network…" }
        }
    }
}

/// A category's icon for the breadcrumbs, 📁 when it has none.
fn crumb_icon(crumb: &super::ForumMessage) -> String {
    crumb
        .category
        .as_ref()
        .and_then(|c| c.icon.clone())
        .unwrap_or_else(|| "📁".to_string())
}

/// Why you can't post here, as River's composer says it
/// (`conversation.rs`). Nothing while the board syncs or when you can post.
#[component]
pub fn PostBlockNotice(board: BoardView) -> Element {
    if board.awaiting_sync {
        return rsx! {};
    }
    let notice = "px-4 py-3 mb-4 bg-error-bg text-danger rounded-lg text-sm";
    match board.post_block_reason() {
        Ok(()) => rsx! {},
        Err(PostBlock::NotMember) => match board.self_vk {
            Some(user_verifying_key) => rsx! {
                div { "data-testid": "forum-not-member-notice", class: "-mx-4",
                    NotMemberNotification { user_verifying_key }
                }
            },
            None => rsx! {},
        },
        Err(PostBlock::Banned) => rsx! {
            div { "data-testid": "forum-banned-notice", class: notice,
                "You have been banned from sending messages on this board."
            }
        },
        Err(PostBlock::MissingSecret) => rsx! {
            div { "data-testid": "forum-missing-secret-notice", class: notice,
                "This private board's key hasn't reached this device yet, so you can't send messages here until it does."
            }
        },
        Err(PostBlock::NoKey) => rsx! {
            div { "data-testid": "forum-no-key-notice", class: notice,
                "This device doesn't hold your key for this board, so you can't send messages here."
            }
        },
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

/// Categories and posts at the board root (`category_id: None`) or in a category.
#[component]
pub fn PostsView(category_id: Option<String>) -> Element {
    let pending_delete = use_signal(|| None::<(MessageId, DeleteKind)>);
    let nav = navigator();
    let board = current_board();
    // One handler for every card (dioxus-signal-safety.md, list items): an
    // inline closure is a new prop each render and re-renders every card.
    let open_in = board.as_ref().map(|b| b.board_id());
    let on_open = use_callback(move |id: MessageId| {
        if let Some(board_id) = open_in.clone() {
            nav.push(Route::Post {
                board_id,
                post_id: super::id_string(&id),
            });
        }
    });
    // A board shown for the first time keeps River's read position as its
    // unread floor (forum::unread).
    let first_view = board.as_ref().map(|b| (b.board_id(), b.river_read_ms));
    use_effect(use_reactive!(|first_view| {
        if let Some((id, floor)) = first_view {
            super::unread::ensure_board(id, floor);
        }
    }));
    let Some(board) = board else {
        return rsx! { Empty { text: "Loading board…" } };
    };
    let category = category_id.as_deref().and_then(parse_id);
    if let Some(id) = &category {
        if board.find(id).is_none_or(|m| !m.is_category()) {
            return rsx! { Empty { text: "Category not found." } };
        }
    }
    let board_id = board.board_id();
    let path = category
        .as_ref()
        .map(|c| board.category_path(c))
        .unwrap_or_default();
    let categories = board.categories_in(category.as_ref());
    let posts = board.posts_in(category.as_ref());
    let has_categories = !categories.is_empty();
    let marks = super::unread::marks_for(&board).unwrap_or_default();
    let counts = super::unread::counts(&board, &marks);
    let unread_here = match &category {
        Some(c) => counts.category(c),
        None => counts.total,
    };
    let mark_read = {
        let (board, category, floor) = (board.clone(), category.clone(), board.river_read_ms);
        move |_| {
            let (b, c) = (board.clone(), category.clone());
            let newest = super::unread::board_newest_ms(&b);
            super::unread::update_marks(b.board_id(), floor, move |m| match c {
                Some(c) => super::unread::mark_category(&b, m, &c),
                None => m.mark_all(newest),
            });
        }
    };

    rsx! {
        div { class: "flex-1 overflow-y-auto", "data-testid": "forum-posts-view",
            div { class: "max-w-4xl mx-auto px-4 py-6",
                if !path.is_empty() {
                    nav { class: "flex items-center gap-2 mb-6 text-sm flex-wrap", "data-testid": "forum-breadcrumbs",
                        Link { to: Route::Board { board_id: board_id.clone() }, class: "text-accent", "🏠 Home" }
                        for (i, crumb) in path.iter().enumerate() {
                            span { class: "text-text-muted", "/" }
                            if i + 1 == path.len() {
                                span { class: "text-text font-medium", "{crumb_icon(crumb)} {crumb.title}" }
                            } else {
                                Link {
                                    to: Route::Category { board_id: board_id.clone(), category_id: crumb.id_string() },
                                    class: "text-accent",
                                    "{crumb_icon(crumb)} {crumb.title}"
                                }
                            }
                        }
                    }
                }
                if let Some(cat) = path.last().and_then(|c| c.category.clone()) {
                    div { class: "bg-panel rounded-xl border border-border overflow-hidden mb-6",
                        div { class: "h-2", style: "background-color: {cat.color};" }
                        div { class: "p-6 flex items-center gap-4",
                            span { class: "text-4xl", {cat.icon.clone().unwrap_or_else(|| "📁".into())} }
                            div { class: "flex-1 min-w-0",
                                h1 { class: "text-2xl font-bold text-text", "{cat.name}" }
                                if let Some(d) = cat.description.clone() {
                                    p { class: "text-text-muted mt-1", "{d}" }
                                }
                            }
                            if let Some(c) = category.clone() {
                                super::notify::FollowButton { board_id: board_id.clone(), category: c }
                            }
                        }
                    }
                }
                div { class: "flex flex-wrap items-center justify-end gap-3 mb-4 text-sm",
                    span { "data-testid": "forum-board-unread-count", class: "text-text-muted",
                        if unread_here == 0 { "All read" } else if unread_here == 1 { "1 unread" } else { "{unread_here} unread" }
                    }
                    if unread_here > 0 {
                        button {
                            "data-testid": "forum-mark-all-read",
                            class: "px-3 py-1.5 rounded-lg bg-surface hover:bg-surface-hover text-text",
                            onclick: mark_read,
                            if category.is_some() { "Mark category read" } else { "Mark all read" }
                        }
                    }
                }
                PostBlockNotice { board: board.clone() }
                if categories.is_empty() && posts.is_empty() && board.awaiting_sync {
                    Syncing {}
                } else if categories.is_empty() && posts.is_empty() {
                    Empty { text: "No content yet. Be the first to share something!" }
                }
                // Headings as FreeTalk: "Subcategories" only beside posts,
                // "Posts" only beside categories.
                if !categories.is_empty() {
                    if category.is_none() || !posts.is_empty() {
                        h2 { class: "text-lg font-semibold text-text-muted mb-4",
                            if category.is_some() { "Subcategories" } else { "Categories" }
                        }
                    }
                    div { class: "grid grid-cols-1 md:grid-cols-2 lg:grid-cols-3 gap-4 mb-8", "data-testid": "category-list",
                        for cat in categories {
                            CategoryCard { key: "{cat.id_string()}", board: board.clone(), category: cat.clone(), pending_delete, unread: counts.category(&cat.id) }
                        }
                    }
                }
                super::feedback::UnsentPosts { owner_vk: board.owner_vk, targets: vec![category.clone()] }
                if !posts.is_empty() {
                    if has_categories {
                        h2 { class: "text-lg font-semibold text-text-muted mb-4", "Posts" }
                    }
                    div { class: "space-y-6", "data-testid": "post-list",
                        for post in posts {
                            MessageCard {
                                key: "{post.id_string()}",
                                board: board.clone(),
                                message: post.clone(),
                                style: CardStyle::Summary,
                                pending_delete,
                                on_open,
                                unread: counts.thread(&post.id),
                            }
                        }
                    }
                }
            }
        }
        DeleteConfirm { pending: pending_delete }
    }
}

/// Where a post's back link goes, and its text: the category the post
/// lives in, else the board's posts.
fn back_of(board: &BoardView, post: &ForumMessage) -> (Route, String) {
    let board_id = board.board_id();
    match post.parent.as_ref().and_then(|p| board.find(p)) {
        Some(c) if c.is_category() => (
            Route::Category {
                board_id,
                category_id: c.id_string(),
            },
            format!("← Back to {}", c.title),
        ),
        _ => (Route::Board { board_id }, "← Back to posts".to_string()),
    }
}

/// One post, expanded, with its threaded replies. `reply_id` (a reply's
/// permalink) is scrolled to and highlighted.
#[component]
pub fn PostView(post_id: String, #[props(default)] reply_id: Option<String>) -> Element {
    let pending_delete = use_signal(|| None::<(MessageId, DeleteKind)>);
    let on_reply = use_callback(move |id: MessageId| open_compose(Some(id)));
    let nav = navigator();
    // Deleting the post you're viewing leaves for its category or the board,
    // rather than "Post not found".
    let viewed = parse_id(&post_id);
    let deleting = viewed.clone();
    let on_deleted = use_callback(move |id: MessageId| {
        if deleting.as_ref() != Some(&id) {
            return;
        }
        if let Some(board) = current_board() {
            if let Some(post) = board.find(&id) {
                nav.push(back_of(&board, post).0);
            }
        }
    });
    let board = current_board();
    // Each post opened in this view: how far its thread was read before
    // (replies after it are marked new while it stays open).
    let opened = use_hook(|| {
        std::rc::Rc::new(std::cell::RefCell::new(std::collections::HashMap::<
            String,
            i64,
        >::new()))
    });
    let marks = board.as_ref().and_then(super::unread::marks_for);
    crate::util::signal_guard::anchor();
    let visible = match crate::components::app::document_title::DOCUMENT_VISIBLE.try_read() {
        Ok(v) => *v,
        Err(_) => {
            crate::util::signal_guard::schedule_nudge();
            false
        }
    };
    // Reading the post marks its thread read (forum::unread), while the tab
    // is visible; arrivals while it stays open are read as they come.
    let mark = match (&board, &viewed, &marks) {
        (Some(b), Some(p), Some(m)) if visible && b.find(p).is_some() => {
            let newest = super::unread::thread_newest_ms(b, p);
            (newest > m.seen_until(p)).then(|| (b.board_id(), p.clone(), newest, b.river_read_ms))
        }
        _ => None,
    };
    use_effect(use_reactive!(|mark| {
        if let Some((board_id, post, newest, floor)) = mark {
            super::unread::update_marks(board_id, floor, move |m| m.mark_thread(&post, newest));
        }
    }));
    let Some(board) = board else {
        return rsx! { Empty { text: "Loading board…" } };
    };
    let board_id = board.board_id();
    let Some(post) = viewed.as_ref().and_then(|id| board.find(id).cloned()) else {
        return rsx! {
            div { class: "flex-1 overflow-y-auto", "data-testid": "forum-post-not-found",
                Empty { text: "Post not found." }
                div { class: "text-center",
                    Link {
                        "data-testid": "forum-post-not-found-back",
                        to: Route::Board { board_id },
                        class: "text-accent",
                        "← Back to posts"
                    }
                }
            }
        };
    };
    let (back, back_label) = back_of(&board, &post);
    let replies = board.replies_to(&post.id);
    let highlight = reply_id.as_deref().and_then(parse_id);
    let new_after = marks.as_ref().map(|m| {
        *opened
            .borrow_mut()
            .entry(post.id_string())
            .or_insert_with(|| m.seen_until(&post.id))
    });
    // Unsent replies to anything in this thread.
    let roots = super::unread::thread_roots(&board);
    let thread_targets: Vec<Option<MessageId>> = roots
        .iter()
        .filter(|(_, root)| **root == post.id)
        .map(|(id, _)| Some(id.clone()))
        .collect();

    rsx! {
        div { class: "flex-1 overflow-y-auto", "data-testid": "forum-post-view",
            div { class: "max-w-4xl mx-auto px-4 py-6 space-y-6",
                Link { "data-testid": "forum-post-back", to: back, class: "text-accent", "{back_label}" }
                MessageCard {
                    board: board.clone(),
                    message: post.clone(),
                    style: CardStyle::Full,
                    pending_delete,
                    on_reply,
                }
                div {
                    div { class: "flex items-center justify-between border-b border-border pb-2 mb-4",
                        h3 { class: "text-lg font-semibold text-text-muted", "Replies" }
                        if board.can_act() {
                            button {
                                "data-testid": "forum-compose-reply-button",
                                class: "px-4 py-2 bg-accent hover:bg-accent-hover text-text-inverse rounded-xl",
                                onclick: {
                                    let id = post.id.clone();
                                    move |_| open_compose(Some(id.clone()))
                                },
                                "✎ Reply"
                            }
                        }
                    }
                    if replies.is_empty() && board.awaiting_sync {
                        Syncing {}
                    } else if replies.is_empty() {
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
                                on_reply,
                                highlight: highlight.clone(),
                                new_after,
                            }
                        }
                    }
                    super::feedback::UnsentPosts { owner_vk: board.owner_vk, targets: thread_targets }
                    div { class: "mt-6",
                        PostBlockNotice { board: board.clone() }
                    }
                }
            }
        }
        DeleteConfirm { pending: pending_delete, on_deleted }
    }
}
