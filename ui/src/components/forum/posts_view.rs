//! The board's category tree and post lists, and a single post with its
//! reply thread.

use super::category::CategoryCard;
use super::compose::open_compose;
use super::layout;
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

/// Categories and posts at the board root (`category_id: None`) or in a
/// category, one page of posts at a time (`page`, 1-based; forum::layout).
#[component]
pub fn PostsView(category_id: Option<String>, #[props(default = 1)] page: usize) -> Element {
    let pending_delete = use_signal(|| None::<(MessageId, DeleteKind)>);
    let nav = navigator();
    let board = current_board();
    // One handler for every row (dioxus-signal-safety.md, list items): an
    // inline closure is a new prop each render and re-renders every row.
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
    let trail = category
        .as_ref()
        .map(|c| layout::category_crumbs(&board, c, false))
        .unwrap_or_default();
    let header = category
        .as_ref()
        .and_then(|c| board.find(c))
        .and_then(|m| m.category.clone());
    let categories = board.categories_in(category.as_ref());
    let groups = if category.is_none() {
        board.grouped_top_level()
    } else {
        vec![(None, categories.clone())]
    };
    let has_groups = !board.groups.is_empty() && category.is_none();
    let all_posts = board.posts_in(category.as_ref());
    let (posts, page, pages) = layout::page_of(&all_posts, page, layout::THREADS_PER_PAGE);
    let page_routes: Vec<Route> = (1..=pages)
        .map(|p| layout::list_route(board_id.clone(), category_id.clone(), p))
        .collect();
    let stats = layout::thread_stats(&board);
    // Announced threads head every list of the board (phase 2); purge
    // notices stand where the removed post was.
    let announcements = board.announcements();
    let notices = board.notices_in(category.as_ref());
    let has_categories = !categories.is_empty() || has_groups;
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
    let category_totals = |id: &MessageId| {
        let threads = board.posts_in(Some(id));
        let posts: usize = threads
            .iter()
            .map(|t| 1 + stats.get(&t.id).map(|s| s.replies).unwrap_or(0))
            .sum();
        (threads.len(), posts)
    };

    rsx! {
        div { class: "flex-1 overflow-y-auto", "data-testid": "forum-posts-view",
            div { class: "max-w-4xl mx-auto px-4 pb-6",
                layout::StickyHeader { board: board.clone(), trail,
                    div { class: "flex flex-wrap items-center gap-3",
                        if let Some(cat) = header.clone() {
                            div { "data-testid": "forum-category-header", class: "flex items-center gap-2 min-w-0 flex-1",
                                span { class: "w-1 self-stretch rounded", style: "background-color: {cat.color};" }
                                span { class: "text-2xl", {cat.icon.clone().unwrap_or_else(|| "📁".into())} }
                                div { class: "min-w-0",
                                    h1 { class: "text-lg font-bold text-text truncate", "{cat.name}" }
                                    if let Some(d) = cat.description.clone() {
                                        p { "data-testid": "forum-category-description", class: "text-sm text-text-muted truncate", "{d}" }
                                    }
                                }
                            }
                        } else {
                            div { class: "flex-1" }
                        }
                        span { "data-testid": "forum-board-unread-count", class: "text-sm text-text-muted",
                            if unread_here == 0 { "All read" } else if unread_here == 1 { "1 unread" } else { "{unread_here} unread" }
                        }
                        if unread_here > 0 {
                            button {
                                "data-testid": "forum-mark-all-read",
                                class: "px-3 py-1.5 rounded-lg bg-surface hover:bg-surface-hover text-text text-sm",
                                onclick: mark_read,
                                if category.is_some() { "Mark category read" } else { "Mark all read" }
                            }
                        }
                        if let Some(c) = category.clone() {
                            super::notify::FollowButton { board_id: board_id.clone(), category: c }
                        }
                    }
                }
                PostBlockNotice { board: board.clone() }
                // Phase 6: what the list includes from the board's archive.
                super::archive_view::ArchiveNotice { board: board.clone(), category: category.clone() }
                // Phase 5: a restricted category (its own room).
                if let Some(r) = category.as_ref().and_then(|c| board.restricted.get(c)).cloned() {
                    div {
                        "data-testid": "restricted-notice",
                        "data-state": r.slug(),
                        class: "my-3 px-3 py-2 rounded-xl border border-border bg-surface text-sm text-text",
                        "🔒 {r.notice()}"
                    }
                }
                if !has_categories && all_posts.is_empty() && board.awaiting_sync {
                    Syncing {}
                } else if !has_categories && all_posts.is_empty() {
                    Empty { text: "No content yet. Be the first to share something!" }
                }
                if has_categories {
                    // Headings as FreeTalk: "Subcategories" only beside posts,
                    // "Categories" at the root unless groups head the lists.
                    if !has_groups && (category.is_none() || !all_posts.is_empty()) {
                        h2 { class: "text-lg font-semibold text-text-muted mb-3",
                            if category.is_some() { "Subcategories" } else { "Categories" }
                        }
                    }
                    div { class: "space-y-5 mb-8", "data-testid": "category-list",
                        for (group, cats) in groups {
                            {
                                let gid = group.as_ref().map(|g| super::id_string(&g.id)).unwrap_or_else(|| "ungrouped".into());
                                rsx! {
                                    section { key: "{gid}", "data-testid": "category-group-{gid}",
                                        if let Some(g) = group.clone() {
                                            div { class: "mb-2",
                                                h2 { "data-testid": "category-group-title", class: "text-base font-semibold text-text", "{g.name}" }
                                                if let Some(d) = g.description.clone() {
                                                    p { class: "text-xs text-text-muted", "{d}" }
                                                }
                                            }
                                        } else if has_groups && !cats.is_empty() {
                                            h2 { "data-testid": "category-group-title", class: "text-base font-semibold text-text mb-2", "Other categories" }
                                        }
                                        if cats.is_empty() {
                                            p { "data-testid": "category-group-empty", class: "text-sm text-text-muted px-3 py-2 bg-panel rounded-xl border border-border",
                                                "No categories in this group yet."
                                            }
                                        } else {
                                            div { class: "rounded-xl border border-border overflow-hidden",
                                                for cat in cats {
                                                    {
                                                        let (threads, posts) = category_totals(&cat.id);
                                                        rsx! {
                                                            CategoryCard {
                                                                key: "{cat.id_string()}",
                                                                board: board.clone(),
                                                                category: cat.clone(),
                                                                pending_delete,
                                                                unread: counts.category(&cat.id),
                                                                threads,
                                                                posts,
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
                super::feedback::UnsentPosts { owner_vk: board.owner_vk, targets: vec![category.clone()] }
                if !announcements.is_empty() {
                    h2 { class: "text-lg font-semibold text-text-muted mb-3", "Announcements" }
                    div { class: "rounded-xl border border-border overflow-hidden mb-6", "data-testid": "forum-announcements",
                        for post in announcements {
                            layout::ThreadRow {
                                key: "{post.id_string()}",
                                board: board.clone(),
                                post: post.clone(),
                                stats: stats.get(&post.id).cloned().unwrap_or_default(),
                                unread: counts.thread(&post.id),
                                on_open,
                            }
                        }
                    }
                }
                if !notices.is_empty() {
                    div { class: "space-y-2 mb-6", "data-testid": "forum-purge-notices",
                        for n in notices {
                            p {
                                key: "{super::id_string(&n.post)}",
                                "data-testid": "forum-purge-notice-{super::id_string(&n.post)}",
                                class: "px-3 py-2 rounded-xl border border-dashed border-border text-sm text-text-muted",
                                "🗑 {n.text}"
                            }
                        }
                    }
                }
                if !posts.is_empty() {
                    if has_categories {
                        h2 { class: "text-lg font-semibold text-text-muted mb-3", "Posts" }
                    }
                    layout::Pager { page, routes: page_routes.clone(), testid: "forum-pager-top" }
                    div { class: "rounded-xl border border-border overflow-hidden", "data-testid": "post-list",
                        for post in posts {
                            layout::ThreadRow {
                                key: "{post.id_string()}",
                                board: board.clone(),
                                post: post.clone(),
                                stats: stats.get(&post.id).cloned().unwrap_or_default(),
                                unread: counts.thread(&post.id),
                                on_open,
                            }
                        }
                    }
                    layout::Pager { page, routes: page_routes, testid: "forum-pager" }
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
pub fn PostView(
    post_id: String,
    #[props(default)] reply_id: Option<String>,
    /// The page of replies (1-based); a reply's permalink shows its page.
    #[props(default = 1)]
    page: usize,
) -> Element {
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
                if let Some(p) = viewed.clone() {
                    super::archive_view::ArchivedPostLoading { board: board.clone(), post: p }
                }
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
    // Phase 6: a thread's category's archive (its pruned replies, revived
    // parts) is fetched while it is open.
    crate::archive::want(
        &board.owner_vk,
        super::archive_view::category_of(&board, &post.id),
    );
    let archived = board.archived.contains(&post.id);
    let closed = board.is_closed(&post.id);
    let late = board
        .moderation
        .late_replies
        .get(&post.id)
        .copied()
        .unwrap_or(0);
    let late_word = if late == 1 { "reply is" } else { "replies are" };
    let highlight = reply_id.as_deref().and_then(parse_id);
    let all_replies = board.replies_to(&post.id);
    let page = highlight
        .as_ref()
        .and_then(|r| layout::reply_page(&board, &post.id, r))
        .unwrap_or(page);
    let (replies, page, pages) = layout::page_of(&all_replies, page, layout::REPLIES_PER_PAGE);
    let page_routes: Vec<Route> = (1..=pages)
        .map(|p| layout::thread_route(board_id.clone(), post.id_string(), p))
        .collect();
    let mut trail = post
        .parent
        .as_ref()
        .filter(|p| board.find(p).is_some_and(|m| m.is_category()))
        .map(|c| layout::category_crumbs(&board, c, true))
        .unwrap_or_default();
    let post_label = if post.title.trim().is_empty() {
        "Post".to_string()
    } else {
        post.title.clone()
    };
    trail.push(layout::Crumb {
        label: if pages > 1 {
            format!("{post_label} (page {page} of {pages})")
        } else {
            post_label
        },
        to: None,
    });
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
            div { class: "max-w-4xl mx-auto px-4 pb-6 space-y-6",
                layout::StickyHeader { board: board.clone(), trail,
                    Link { "data-testid": "forum-post-back", to: back, class: "text-accent text-sm", "{back_label}" }
                }
                if closed {
                    div { "data-testid": "forum-thread-closed", class: "px-4 py-3 rounded-lg bg-surface text-sm text-text",
                        "🔒 This thread is closed: no new replies."
                        if late > 0 {
                            span { "data-testid": "forum-thread-late-replies", class: "text-text-muted",
                                " {late} later {late_word} not shown."
                            }
                        }
                    }
                }
                if page == 1 {
                    MessageCard {
                        board: board.clone(),
                        message: post.clone(),
                        style: CardStyle::Full,
                        pending_delete,
                        on_reply: (!closed).then_some(on_reply),
                    }
                    div { class: "flex flex-wrap items-center gap-2",
                        if archived {
                            span { "data-testid": "forum-thread-archived", class: "text-xs px-2 py-0.5 rounded bg-surface text-text", title: "The board pruned it; this is its signed copy from the archive", "🗄 From the archive" }
                        }
                        if board.is_pinned(&post.id) {
                            span { "data-testid": "forum-thread-pinned", class: "text-xs px-2 py-0.5 rounded bg-surface text-text", "📌 Pinned" }
                        }
                        if board.moderation.announced.contains(&post.id) {
                            span { "data-testid": "forum-thread-announced", class: "text-xs px-2 py-0.5 rounded bg-surface text-text", "📢 Announcement" }
                        }
                        super::moderate::ModerateMenu { board: board.clone(), post: post.clone(), thread: true }
                    }
                    super::reports::AuthorModeration { board: board.clone(), thread: post.clone() }
                } else {
                    p { "data-testid": "forum-post-continued", class: "text-sm text-text-muted",
                        "Page {page} of the replies to "
                        Link { to: layout::thread_route(board_id.clone(), post.id_string(), 1), class: "text-accent", "{post.title}" }
                    }
                }
                div {
                    div { class: "flex items-center justify-between border-b border-border pb-2 mb-4",
                        h3 { class: "text-lg font-semibold text-text-muted", "Replies" }
                        if board.can_act() && !closed {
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
                    layout::Pager { page, routes: page_routes.clone(), testid: "forum-reply-pager-top" }
                    div { class: "space-y-2", "data-testid": "forum-reply-list",
                        for reply in replies {
                            MessageCard {
                                key: "{reply.id_string()}",
                                board: board.clone(),
                                message: reply.clone(),
                                style: CardStyle::Reply,
                                pending_delete,
                                on_reply: (!closed).then_some(on_reply),
                                highlight: highlight.clone(),
                                new_after,
                            }
                        }
                    }
                    layout::Pager { page, routes: page_routes, testid: "forum-reply-pager" }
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
