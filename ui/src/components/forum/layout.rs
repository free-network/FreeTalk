//! FreeTalk's forum layout (phase 1c, Plaza parity): breadcrumbs on every
//! board route, a sticky header, compact thread rows, paging for long
//! thread and reply lists, and the home page's category groups.
//!
//! Pages are in the URL (`/page/<n>`, `routes.rs`); page 1 is the plain
//! route. A reply's permalink lands on the page holding the reply
//! ([`reply_page`]).

use super::routes::Route;
use super::{BoardView, ForumMessage};
use dioxus::prelude::*;
use river_core::room_state::message::MessageId;
use std::collections::HashMap;

/// Threads (posts) per page of a category or the board root.
pub const THREADS_PER_PAGE: usize = 20;
/// Top-level replies per page of a thread (a reply's own replies stay with it).
pub const REPLIES_PER_PAGE: usize = 20;

/// How many pages `n` items fill (at least one).
pub fn page_count(n: usize, per_page: usize) -> usize {
    n.div_ceil(per_page).max(1)
}

/// Page `page` (1-based, clamped to the pages there are) of `items`, with
/// the page it is and the page count.
pub fn page_of<T: Clone>(items: &[T], page: usize, per_page: usize) -> (Vec<T>, usize, usize) {
    let pages = page_count(items.len(), per_page);
    let page = page.clamp(1, pages);
    let start = (page - 1) * per_page;
    let end = (start + per_page).min(items.len());
    (items[start.min(end)..end].to_vec(), page, pages)
}

/// The page of `post`'s thread that shows `reply`: the page of the post's
/// direct reply that `reply` is, or is under. `None` when `reply` is not in
/// the thread.
pub fn reply_page(board: &BoardView, post: &MessageId, reply: &MessageId) -> Option<usize> {
    let mut cur = board.find(reply)?;
    let mut steps = 0;
    while cur.parent.as_ref() != Some(post) {
        cur = board.find(cur.parent.as_ref()?)?;
        if cur.is_category() || steps > board.messages.len() {
            return None;
        }
        steps += 1;
    }
    let position = board.replies_to(post).iter().position(|r| r.id == cur.id)?;
    Some(position / REPLIES_PER_PAGE + 1)
}

/// The route of page `page` of the board root (`category: None`) or a
/// category.
pub fn list_route(board_id: String, category: Option<String>, page: usize) -> Route {
    match (category, page) {
        (None, p) if p <= 1 => Route::Board { board_id },
        (None, page) => Route::BoardPage { board_id, page },
        (Some(category_id), p) if p <= 1 => Route::Category {
            board_id,
            category_id,
        },
        (Some(category_id), page) => Route::CategoryPage {
            board_id,
            category_id,
            page,
        },
    }
}

/// The route of page `page` of a thread.
pub fn thread_route(board_id: String, post_id: String, page: usize) -> Route {
    if page <= 1 {
        Route::Post { board_id, post_id }
    } else {
        Route::PostPage {
            board_id,
            post_id,
            page,
        }
    }
}

/// One step of the breadcrumbs: its label and, unless it is where you are,
/// where it goes.
#[derive(Clone, PartialEq, Debug)]
pub struct Crumb {
    pub label: String,
    pub to: Option<Route>,
}

/// The crumbs for a category's chain, root first (`category_path`). The
/// last one is a link only if `link_last`.
pub fn category_crumbs(board: &BoardView, category: &MessageId, link_last: bool) -> Vec<Crumb> {
    let path = board.category_path(category);
    let n = path.len();
    path.iter()
        .enumerate()
        .map(|(i, c)| Crumb {
            label: format!("{} {}", crumb_icon(c), c.title),
            to: (link_last || i + 1 < n).then(|| Route::Category {
                board_id: board.board_id(),
                category_id: c.id_string(),
            }),
        })
        .collect()
}

/// A category's icon for the breadcrumbs, 📁 when it has none.
pub fn crumb_icon(crumb: &ForumMessage) -> String {
    crumb
        .category
        .as_ref()
        .and_then(|c| c.icon.clone())
        .unwrap_or_else(|| "📁".to_string())
}

/// The trail from the board down to where you are: the board's name (its
/// posts) first, then `trail`. Shown on every board route.
#[component]
pub fn Breadcrumbs(board: BoardView, trail: Vec<Crumb>) -> Element {
    let board_id = board.board_id();
    let name = if board.name.trim().is_empty() {
        "Board".to_string()
    } else {
        board.name.clone()
    };
    let last = trail.len();
    rsx! {
        nav {
            class: "flex items-center gap-1.5 text-sm flex-wrap min-w-0",
            "data-testid": "forum-breadcrumbs",
            "aria-label": "Breadcrumbs",
            if trail.is_empty() {
                span { "data-testid": "forum-breadcrumb-board", class: "text-text font-medium truncate", "🏠 {name}" }
            } else {
                Link {
                    "data-testid": "forum-breadcrumb-board",
                    to: Route::Board { board_id },
                    class: "text-accent truncate",
                    "🏠 {name}"
                }
            }
            for (i, crumb) in trail.into_iter().enumerate() {
                span { key: "sep-{i}", class: "text-text-muted", "›" }
                if let Some(to) = crumb.to.clone() {
                    Link {
                        key: "crumb-{i}",
                        "data-testid": "forum-breadcrumb-{i}",
                        to,
                        class: "text-accent truncate max-w-[16rem]",
                        "{crumb.label}"
                    }
                } else {
                    span {
                        key: "crumb-{i}",
                        "data-testid": "forum-breadcrumb-{i}",
                        class: if i + 1 == last { "text-text font-medium truncate max-w-[20rem]" } else { "text-text-muted truncate" },
                        "aria-current": "page",
                        "{crumb.label}"
                    }
                }
            }
        }
    }
}

/// The bar that stays at the top of a board view while it scrolls: the
/// breadcrumbs, then `children` (a title, counts, actions).
#[component]
pub fn StickyHeader(board: BoardView, trail: Vec<Crumb>, children: Element) -> Element {
    rsx! {
        div {
            "data-testid": "forum-sticky-header",
            class: "sticky top-0 z-10 bg-bg/95 backdrop-blur border-b border-border -mx-4 px-4 py-2 mb-4 space-y-1",
            Breadcrumbs { board, trail }
            {children}
        }
        // Phase 3: warnings addressed to you, under every list's header.
        super::reports::WarningBanner {}
    }
}

/// The breadcrumbs over a board page that is not a list: members, latest
/// events, administration, search. Hidden in a very short window, where the
/// page itself (River's history on latest events) needs every line.
#[component]
pub fn PageCrumbs(label: String) -> Element {
    let Some(board) = super::current_board() else {
        return rsx! {};
    };
    rsx! {
        div {
            "data-testid": "forum-page-header",
            class: "shrink-0 px-4 py-2 border-b border-border bg-bg [@media(max-height:480px)]:hidden",
            div { class: "max-w-4xl mx-auto",
                Breadcrumbs { board, trail: vec![Crumb { label, to: None }] }
            }
        }
    }
}

/// Page links: previous, numbers (with gaps), next. Nothing for one page.
/// `routes[i]` is page `i + 1`.
#[component]
pub fn Pager(page: usize, routes: Vec<Route>, testid: String) -> Element {
    let pages = routes.len();
    if pages <= 1 {
        return rsx! {};
    }
    let shown: Vec<usize> = (1..=pages)
        .filter(|p| *p == 1 || *p == pages || p.abs_diff(page) <= 2)
        .collect();
    let link = "px-2.5 py-1 rounded-lg bg-surface hover:bg-surface-hover text-text text-sm";
    rsx! {
        nav {
            "data-testid": "{testid}",
            "aria-label": "Pages",
            class: "flex items-center justify-center gap-1 flex-wrap my-4",
            if page > 1 {
                Link { "data-testid": "{testid}-prev", to: routes[page - 2].clone(), class: link, "‹ Previous" }
            }
            for (i, p) in shown.iter().copied().enumerate() {
                if i > 0 && p > shown[i - 1] + 1 {
                    span { key: "gap-{p}", class: "px-1 text-text-muted", "…" }
                }
                if p == page {
                    span {
                        key: "page-{p}",
                        "data-testid": "{testid}-page-{p}",
                        "aria-current": "page",
                        class: "px-2.5 py-1 rounded-lg bg-accent text-text-inverse text-sm font-semibold",
                        "{p}"
                    }
                } else {
                    Link { key: "page-{p}", "data-testid": "{testid}-page-{p}", to: routes[p - 1].clone(), class: link, "{p}" }
                }
            }
            if page < pages {
                Link { "data-testid": "{testid}-next", to: routes[page].clone(), class: link, "Next ›" }
            }
        }
    }
}

/// A thread's numbers for its row: replies under the post, and the newest
/// message in it (time ms, author name).
#[derive(Clone, PartialEq, Debug, Default)]
pub struct ThreadStats {
    pub replies: usize,
    pub last_ms: i64,
    pub last_author: String,
}

/// [`ThreadStats`] for every post on the board, in one pass.
pub fn thread_stats(board: &BoardView) -> HashMap<MessageId, ThreadStats> {
    let roots = super::unread::thread_roots(board);
    let mut out: HashMap<MessageId, ThreadStats> = HashMap::new();
    for m in board.messages.iter().filter(|m| !m.is_category()) {
        let Some(root) = roots.get(&m.id) else {
            continue;
        };
        let s = out.entry(root.clone()).or_default();
        if m.id != *root {
            s.replies += 1;
        }
        let ms = m.time.timestamp_millis();
        if ms >= s.last_ms {
            s.last_ms = ms;
            s.last_author = m.author_name.clone();
        }
    }
    out
}

/// A post's first line, for its row (plain text, cut short).
fn excerpt(text: &str) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with("```"))
        .unwrap_or_default()
        .trim_start_matches(['#', '>', '-', '*', ' ']);
    let mut out: String = line.chars().take(140).collect();
    if line.chars().count() > 140 {
        out.push('…');
    }
    out
}

/// One thread in a list: title, a line of its text, author, replies and the
/// newest activity. Opens the thread on click.
#[component]
pub fn ThreadRow(
    board: BoardView,
    post: ForumMessage,
    stats: ThreadStats,
    unread: usize,
    on_open: EventHandler<MessageId>,
) -> Element {
    let id = post.id.clone();
    // Phase 7: file references leave the excerpt; the row counts them.
    let (text, file_refs) = crate::files::refs_of(&post.text);
    let images = file_refs.len();
    let line = excerpt(&text);
    let title = if post.title.trim().is_empty() {
        line.clone()
    } else {
        post.title.clone()
    };
    let outcome = super::feedback::records_snapshot()
        .iter()
        .find(|r| r.board == board.owner_vk && r.messages.contains(&id))
        .map(|r| (r.outcome.clone(), r.id));
    let started = crate::util::format_utc_as_local_time(post.time.timestamp_millis());
    let last = crate::util::format_utc_as_local_time(stats.last_ms);
    let replies = match stats.replies {
        0 => "No replies".to_string(),
        1 => "1 reply".to_string(),
        n => format!("{n} replies"),
    };
    let author = post.author_name.clone();
    rsx! {
        div {
            "data-testid": "forum-post-item-{post.id_string()}",
            role: "link",
            tabindex: 0,
            class: "flex items-center gap-3 px-3 py-2.5 bg-panel hover:bg-surface-hover cursor-pointer border-b border-border last:border-b-0",
            onclick: {
                let id = id.clone();
                move |_| on_open.call(id.clone())
            },
            onkeydown: {
                let id = id.clone();
                move |e: KeyboardEvent| {
                    if e.key() == Key::Enter {
                        on_open.call(id.clone());
                    }
                }
            },
            div { class: "flex-1 min-w-0",
                div { class: "flex items-center gap-2 min-w-0",
                    if board.is_pinned(&post.id) {
                        span { "data-testid": "forum-thread-pin-badge", title: "Pinned", "📌" }
                    }
                    if board.is_closed(&post.id) {
                        span { "data-testid": "forum-thread-closed-badge", title: "Closed", "🔒" }
                    }
                    span { "data-testid": "forum-thread-title", class: "font-medium text-text truncate", "{title}" }
                    super::poll_view::PollBadge { board: board.clone(), id: id.clone() }
                    if images > 0 {
                        span { "data-testid": "post-image-count", class: "text-xs text-text-muted",
                            if images == 1 { "🖼 1 image" } else { "🖼 {images} images" }
                        }
                    }
                    if board.reposts.contains_key(&id) {
                        span { "data-testid": "forum-thread-repost-badge", class: "text-xs text-text-muted", title: "Moved here by a moderator (a repost)", "↪ Repost" }
                    }
                    if post.edited {
                        span { class: "text-xs text-text-muted", "(edited)" }
                    }
                    if board.archived.contains(&id) {
                        span { "data-testid": "forum-thread-archived-badge", class: "text-xs text-text-muted", title: "Read from the board's archive: the board pruned it", "🗄 Archived" }
                    }
                    super::unread::UnreadBadge { count: unread, testid: "forum-unread-badge" }
                    super::reports::ApprovalBadge { board: board.clone(), id: id.clone() }
                    if let Some((outcome, record)) = outcome {
                        super::feedback::OutcomeBadge { outcome, record: Some(record) }
                    }
                }
                if !post.title.trim().is_empty() && !line.is_empty() {
                    p { "data-testid": "forum-thread-excerpt", class: "text-xs text-text-muted truncate", "{line}" }
                }
                p { class: "text-xs text-text-muted truncate sm:hidden", "{author} · {replies}" }
            }
            div { class: "hidden sm:block w-36 shrink-0 text-xs text-text-muted truncate",
                p { class: "truncate", "{author}" }
                p { "{started}" }
            }
            div { "data-testid": "forum-thread-replies", class: "hidden sm:block w-24 shrink-0 text-xs text-text-muted text-right", "{replies}" }
            div { class: "w-28 shrink-0 text-xs text-text-muted text-right",
                p { "{last}" }
                p { class: "truncate", "{stats.last_author}" }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{board, msg};
    use super::*;

    fn id(h: i64) -> MessageId {
        MessageId(freenet_scaffold::util::FastHash(h))
    }

    #[test]
    fn pages_clamp_and_slice() {
        let v: Vec<u32> = (0..45).collect();
        assert_eq!(page_count(0, 20), 1);
        assert_eq!(page_count(45, 20), 3);
        let (p, page, pages) = page_of(&v, 2, 20);
        assert_eq!((p.first(), p.len(), page, pages), (Some(&20), 20, 2, 3));
        let (p, page, _) = page_of(&v, 9, 20);
        assert_eq!((p.len(), page), (5, 3), "past the end: the last page");
        let (p, page, _) = page_of(&v, 0, 20);
        assert_eq!((p.first(), page), (Some(&0), 1));
        let (p, page, pages) = page_of::<u32>(&[], 3, 20);
        assert_eq!((p.len(), page, pages), (0, 1, 1));
    }

    #[test]
    fn a_reply_permalink_lands_on_its_page() {
        // Post 1000 with 25 direct replies (1..=25, oldest first), and 100,
        // a reply to the 22nd.
        let mut msgs = vec![msg(1000, None, false)];
        for i in 1..=25 {
            msgs.push(msg(i, Some(1000), false));
        }
        msgs.push(msg(100, Some(22), false));
        let b = board(msgs);
        assert_eq!(reply_page(&b, &id(1000), &id(3)), Some(1));
        assert_eq!(reply_page(&b, &id(1000), &id(20)), Some(1));
        assert_eq!(reply_page(&b, &id(1000), &id(21)), Some(2));
        assert_eq!(
            reply_page(&b, &id(1000), &id(100)),
            Some(2),
            "nested under 22"
        );
        assert_eq!(reply_page(&b, &id(1000), &id(999)), None);
        assert_eq!(reply_page(&b, &id(5), &id(100)), None, "not in that thread");
    }

    #[test]
    fn page_one_is_the_plain_route() {
        assert_eq!(
            list_route("b".into(), None, 1),
            Route::Board {
                board_id: "b".into()
            }
        );
        assert_eq!(
            list_route("b".into(), Some("c".into()), 3),
            Route::CategoryPage {
                board_id: "b".into(),
                category_id: "c".into(),
                page: 3
            }
        );
        assert_eq!(
            thread_route("b".into(), "p".into(), 1),
            Route::Post {
                board_id: "b".into(),
                post_id: "p".into()
            }
        );
        let r = thread_route("b".into(), "p".into(), 2);
        assert_eq!(r.to_string().parse::<Route>().unwrap(), r);
    }

    #[test]
    fn thread_stats_count_replies_and_the_newest() {
        let b = board(vec![
            msg(10, None, true),
            msg(11, Some(10), false),
            msg(12, Some(11), false),
            msg(13, Some(12), false),
            msg(14, None, false),
        ]);
        let s = thread_stats(&b);
        assert_eq!(s[&id(11)].replies, 2);
        assert_eq!(s[&id(11)].last_ms, 13_000);
        assert_eq!(s[&id(14)].replies, 0);
        assert!(!s.contains_key(&id(10)), "a category is no thread");
    }

    #[test]
    fn excerpts_are_one_plain_line() {
        assert_eq!(excerpt("# Title\nmore"), "Title");
        assert_eq!(excerpt("\n\n> quoted"), "quoted");
        assert_eq!(excerpt(&"x".repeat(200)).chars().count(), 141);
    }
}
