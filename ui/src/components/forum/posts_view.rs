//! The board's category tree and post lists, and a single post with its
//! reply thread.

use super::category::CategoryCard;
use super::compose::open_compose;
use super::message_card::{CardStyle, DeleteConfirm, MessageCard};
use super::routes::Route;
use super::{current_board, parse_id};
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
    let pending_delete = use_signal(|| None::<MessageId>);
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
                            div {
                                h1 { class: "text-2xl font-bold text-text", "{cat.name}" }
                                if let Some(d) = cat.description.clone() {
                                    p { class: "text-text-muted mt-1", "{d}" }
                                }
                            }
                        }
                    }
                }
                if categories.is_empty() && posts.is_empty() && board.awaiting_sync {
                    Syncing {}
                } else if categories.is_empty() && posts.is_empty() {
                    Empty { text: "No content yet. Be the first to share something!" }
                }
                if !categories.is_empty() {
                    h2 { class: "text-lg font-semibold text-text-muted mb-4",
                        if category.is_some() { "Subcategories" } else { "Categories" }
                    }
                    div { class: "grid grid-cols-1 md:grid-cols-2 lg:grid-cols-3 gap-4 mb-8", "data-testid": "category-list",
                        for cat in categories {
                            CategoryCard { key: "{cat.id_string()}", board: board.clone(), category: cat.clone(), pending_delete }
                        }
                    }
                }
                if !posts.is_empty() {
                    h2 { class: "text-lg font-semibold text-text-muted mb-4", "Posts" }
                    div { class: "space-y-6", "data-testid": "post-list",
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
        DeleteConfirm { pending: pending_delete }
    }
}

/// One post, expanded, with its threaded replies.
#[component]
pub fn PostView(post_id: String) -> Element {
    let pending_delete = use_signal(|| None::<MessageId>);
    let on_reply = use_callback(move |id: MessageId| open_compose(Some(id)));
    let Some(board) = current_board() else {
        return rsx! { Empty { text: "Loading board…" } };
    };
    let board_id = board.board_id();
    let Some(post) = parse_id(&post_id).and_then(|id| board.find(&id).cloned()) else {
        return rsx! { Empty { text: "Post not found." } };
    };
    // Back to the category this post lives in, else the board root.
    let back = match post.parent.as_ref().and_then(|p| board.find(p)) {
        Some(c) if c.is_category() => Route::Category {
            board_id: board_id.clone(),
            category_id: c.id_string(),
        },
        _ => Route::Board {
            board_id: board_id.clone(),
        },
    };
    let replies = board.replies_to(&post.id);

    rsx! {
        div { class: "flex-1 overflow-y-auto", "data-testid": "forum-post-view",
            div { class: "max-w-4xl mx-auto px-4 py-6 space-y-6",
                Link { to: back, class: "text-accent", "← Back" }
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
                                class: "px-4 py-2 bg-accent hover:bg-accent-hover text-white rounded-xl",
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
                            }
                        }
                    }
                }
            }
        }
        DeleteConfirm { pending: pending_delete }
    }
}
