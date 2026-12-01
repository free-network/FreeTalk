//! FreeTalk's hash routes. A board route makes its board the current room;
//! selecting a room elsewhere (River's room list, a delegate restore, an
//! accepted invitation) navigates to that board.

use super::admin_view::AdminView;
use super::board_list::{BoardList, BoardSyncError};
use super::category::CreateCategoryModal;
use super::compose::ComposeModal;
use super::posts_view::{PostView, PostsView};
use super::top_bar::TopBar;
use crate::components::app::document_title::{DOCUMENT_VISIBLE, FRONT_PAGE_SHOWN, NEWEST_SEEN};
use crate::components::app::{CURRENT_ROOM, ROOMS};
use crate::room_data::CurrentRoom;
use dioxus::prelude::*;
use ed25519_dalek::VerifyingKey;
use std::cell::Cell;
use std::rc::Rc;

#[derive(Clone, Debug, PartialEq, Routable)]
#[rustfmt::skip]
pub enum Route {
    #[layout(ForumLayout)]
        #[route("/")]
        Home {},
        #[route("/rooms")]
        Rooms {},
        #[route("/board/:board_id")]
        Board { board_id: String },
        // Page 2 on of a long list (forum::layout); page 1 is the plain route.
        #[route("/board/:board_id/page/:page")]
        BoardPage { board_id: String, page: usize },
        #[route("/board/:board_id/category/:category_id")]
        Category { board_id: String, category_id: String },
        #[route("/board/:board_id/category/:category_id/page/:page")]
        CategoryPage { board_id: String, category_id: String, page: usize },
        #[route("/board/:board_id/post/:post_id")]
        Post { board_id: String, post_id: String },
        #[route("/board/:board_id/post/:post_id/page/:page")]
        PostPage { board_id: String, post_id: String, page: usize },
        // A reply's permalink: the post, scrolled to the reply (forum::permalink).
        #[route("/board/:board_id/post/:post_id/reply/:reply_id")]
        PostReply { board_id: String, post_id: String, reply_id: String },
        #[route("/board/:board_id/members")]
        Members { board_id: String },
        #[route("/board/:board_id/events")]
        Events { board_id: String },
        #[route("/board/:board_id/admin")]
        Admin { board_id: String },
        // Search what this device holds, from a board (forum::search).
        #[route("/board/:board_id/search")]
        BoardSearch { board_id: String },
        #[route("/search")]
        Search {},
        // Saved drafts (forum::drafts).
        #[route("/drafts")]
        Drafts {},
        // What is new for you, and the settings behind it (forum::notify).
        #[route("/notifications")]
        Notifications {},
        #[route("/:..route")]
        NotFound { route: Vec<String> },
}

pub(crate) fn parse_board(board_id: &str) -> Option<VerifyingKey> {
    let bytes: [u8; 32] = bs58::decode(board_id).into_vec().ok()?.try_into().ok()?;
    VerifyingKey::from_bytes(&bytes).ok()
}

fn board_route_of(route: &Route) -> Option<&str> {
    match route {
        Route::Board { board_id }
        | Route::BoardPage { board_id, .. }
        | Route::Category { board_id, .. }
        | Route::CategoryPage { board_id, .. }
        | Route::Post { board_id, .. }
        | Route::PostPage { board_id, .. }
        | Route::PostReply { board_id, .. }
        | Route::Members { board_id }
        | Route::Events { board_id }
        | Route::Admin { board_id }
        | Route::BoardSearch { board_id } => Some(board_id),
        _ => None,
    }
}

/// River keeps processed invitations in the fragment
/// (`#river-processed=...`, receive_invitation_modal.rs); that is not a page,
/// so it shows the front page.
fn is_processed_invitation(route: &[String]) -> bool {
    route
        .first()
        .is_some_and(|s| s.starts_with("river-processed="))
}

fn is_front_page(route: &Route) -> bool {
    match route {
        Route::Home {} => true,
        Route::NotFound { route } => is_processed_invitation(route),
        _ => false,
    }
}

#[component]
fn ForumLayout() -> Element {
    // FreeTalk: sync board indexes (crate::board_index) for the whole session.
    use_hook(crate::board_index::sync::start);
    // FreeTalk phase 5: the category room sync job (crate::category_rooms).
    use_hook(crate::category_rooms::runner::start);
    // Phase 6: the archives and the archivist.
    use_hook(crate::archive::sync::start);
    // Phase 7: files (crate::files).
    use_hook(crate::files::sync::start);
    use_hook(super::permalink::install_permalink_click_interceptor);
    let route = use_route::<Route>();
    let nav = navigator();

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
        if let Ok(route) = link.route().parse::<Route>() {
            nav.push(route);
        }
    });
    // The URL's board as of the latest render. The effects below read it
    // without subscribing: the CURRENT_ROOM -> URL effect must run on room
    // selections only, never on navigation, or leaving a board (Home,
    // /rooms) would bounce straight back to it.
    let url_now = use_hook(|| Rc::new(Cell::new(None::<VerifyingKey>)));
    let url_board = board_route_of(&route).and_then(parse_board);
    url_now.set(url_board);

    // URL -> CURRENT_ROOM for board routes.
    let url_seen = url_now.clone();
    let seen_guard = url_now.clone();
    use_effect(use_reactive!(|url_board| {
        if let Some(vk) = url_board {
            let url_seen = url_seen.clone();
            crate::util::defer(move || {
                // Navigated on before this ran: a stale write would fight the
                // newer route and the effect below would bounce between them.
                if url_seen.get() != Some(vk) {
                    return;
                }
                if CURRENT_ROOM.peek().owner_key != Some(vk) {
                    *CURRENT_ROOM.write() = CurrentRoom {
                        owner_key: Some(vk),
                    };
                }
            });
        }
    }));

    // CURRENT_ROOM -> URL: selecting a room anywhere (River's room list, a
    // notification, an accepted invitation, re-selecting the open room from
    // /rooms) opens its board. On mount a board URL wins over a CURRENT_ROOM
    // left from before (a deep link, or the router remounting after Discover).
    // "Mount" lives in a hook: `use_effect` swaps in each render's closure
    // (it wraps it in `use_callback`), so a plain local captured here would
    // read as the mount again after every re-render, and creating a board
    // while another was open left the URL on the old board.
    let first_run = use_hook(|| Rc::new(Cell::new(true)));
    use_effect(move || {
        crate::util::signal_guard::anchor();
        let current = match CURRENT_ROOM.try_read() {
            Ok(c) => c.owner_key,
            Err(_) => {
                crate::util::signal_guard::schedule_nudge();
                return;
            }
        };
        let url = url_now.get();
        let mount = first_run.replace(false);
        let Some(vk) = current else { return };
        if url != Some(vk) && !(mount && url.is_some()) {
            nav.push(Route::Board {
                board_id: bs58::encode(vk.as_bytes()).into_string(),
            });
        }
    });

    // Viewing a board's posts, a category or a post marks the board read up
    // to its newest message, as FreeTalk did on selecting a board. River marks
    // a room read only through `NEWEST_SEEN` (the newest message the reader
    // has had on screen), which the title effect in `document_title.rs` then
    // applies to the open room. The forum shows the whole board on those
    // routes, so its newest message counts as seen there, but only while the
    // tab is visible: an arrival into a hidden tab stays unread until the
    // reader comes back. "Latest events" is left to the history's own read
    // rule, which is what it shows.
    let viewed_board = match route {
        Route::Board { .. }
        | Route::BoardPage { .. }
        | Route::Category { .. }
        | Route::CategoryPage { .. }
        | Route::Post { .. }
        | Route::PostPage { .. }
        | Route::PostReply { .. } => url_board,
        _ => None,
    };
    use_effect(use_reactive!(|viewed_board| {
        crate::util::signal_guard::anchor();
        let Some(vk) = viewed_board else { return };
        let visible = match DOCUMENT_VISIBLE.try_read() {
            Ok(visible) => *visible,
            Err(_) => {
                crate::util::signal_guard::schedule_nudge();
                return;
            }
        };
        if !visible {
            return;
        }
        let newest = match ROOMS.try_read() {
            Ok(rooms) => rooms.map.get(&vk).and_then(|room| {
                room.room_state
                    .recent_messages
                    .messages
                    .last()
                    .map(|m| (vk, m.id()))
            }),
            Err(_) => {
                crate::util::signal_guard::schedule_nudge();
                return;
            }
        };
        if newest.is_none() || *NEWEST_SEEN.peek() == newest {
            return;
        }
        let seen_guard = seen_guard.clone();
        crate::util::defer(move || {
            // Left the board before this ran: its newest message was not seen.
            if seen_guard.get() == Some(vk) {
                *NEWEST_SEEN.write() = newest;
            }
        });
    }));

    // On the front page no board is open: the title names none and every
    // board notifies (`document_title::FRONT_PAGE_SHOWN`). CURRENT_ROOM is
    // left alone, so the CURRENT_ROOM -> URL effect above is unaffected.
    let front_page = is_front_page(&route);
    use_effect(use_reactive!(|front_page| {
        crate::util::defer(move || {
            if *FRONT_PAGE_SHOWN.peek() != front_page {
                *FRONT_PAGE_SHOWN.write() = front_page;
            }
        });
    }));

    let on_board = url_board.is_some();
    // River's room list carries its own connection pill in its rail footer;
    // a second one in the status bar would make two.
    let status_bar = !matches!(route, Route::Rooms {});
    rsx! {
        div { class: "flex flex-col h-full min-h-0",
            // The front page carries the logo and the boards itself.
            if !front_page {
                BoardList {}
            }
            if on_board {
                TopBar {}
            }
            // A board whose first sync failed must not look empty.
            if let Some(owner_vk) = url_board {
                BoardSyncError { owner_vk }
            }
            div { class: "flex-1 min-h-0 flex flex-col overflow-hidden",
                Outlet::<Route> {}
            }
            if status_bar {
                super::front_page::StatusBar { board: url_board }
            }
        }
        ComposeModal {}
        crate::files::view::Lightbox {}
        CreateCategoryModal {}
        super::quote::MultiQuoteBar {}
        super::feedback::FeedbackHost {}
        super::notify::NotifyCountDriver {}
        super::about::AboutModal {}
    }
}

/// Renders `children` once the URL's board is known locally.
#[component]
fn BoardGuard(board_id: String, children: Element) -> Element {
    crate::util::signal_guard::anchor();
    let known = match (parse_board(&board_id), ROOMS.try_read()) {
        (Some(vk), Ok(rooms)) => rooms.map.contains_key(&vk),
        (_, Err(_)) => {
            crate::util::signal_guard::schedule_nudge();
            false
        }
        (None, _) => false,
    };
    if known {
        children
    } else {
        rsx! {
            div { class: "flex-1 flex flex-col items-center justify-center p-8 text-center",
                p { class: "text-xl text-text-muted mb-4", "Board not found or not yet loaded" }
                p { class: "text-text-muted mb-6", "Select a board above, or wait for it to sync." }
                Link { to: Route::Home {}, class: "px-4 py-2 bg-accent text-text-inverse rounded-lg", "Go to Home" }
            }
        }
    }
}

#[component]
fn Home() -> Element {
    rsx! { super::front_page::FrontPage {} }
}

/// River's full room list: join by code, invitations, direct messages.
#[component]
fn Rooms() -> Element {
    rsx! {
        div { class: "flex-1 flex min-h-0 max-w-xl w-full mx-auto",
            crate::components::room_list::RoomList {}
        }
    }
}

#[component]
fn Board(board_id: String) -> Element {
    rsx! { BoardGuard { board_id, PostsView { category_id: None } } }
}

#[component]
fn BoardPage(board_id: String, page: usize) -> Element {
    rsx! { BoardGuard { board_id, PostsView { category_id: None, page } } }
}

#[component]
fn Category(board_id: String, category_id: String) -> Element {
    rsx! { BoardGuard { board_id, PostsView { category_id: Some(category_id) } } }
}

#[component]
fn CategoryPage(board_id: String, category_id: String, page: usize) -> Element {
    rsx! { BoardGuard { board_id, PostsView { category_id: Some(category_id), page } } }
}

#[component]
fn Post(board_id: String, post_id: String) -> Element {
    rsx! { BoardGuard { board_id, PostView { post_id } } }
}

#[component]
fn PostPage(board_id: String, post_id: String, page: usize) -> Element {
    rsx! { BoardGuard { board_id, PostView { post_id, page } } }
}

#[component]
fn PostReply(board_id: String, post_id: String, reply_id: String) -> Element {
    rsx! { BoardGuard { board_id, PostView { post_id, reply_id } } }
}

#[component]
fn Members(board_id: String) -> Element {
    rsx! {
        BoardGuard { board_id,
            div { class: "flex-1 flex flex-col min-h-0",
                super::layout::PageCrumbs { label: "👥 Members" }
                super::members_view::MembersView {}
            }
        }
    }
}

/// "Latest events": River's message history of the board, read-only.
#[component]
fn Events(board_id: String) -> Element {
    use_context_provider(|| super::ReadOnlyHistory);
    rsx! {
        BoardGuard { board_id,
            div { class: "flex-1 flex flex-col min-h-0",
                super::layout::PageCrumbs { label: "🕑 Latest events" }
                div { class: "flex-1 flex min-h-0",
                    crate::components::conversation::Conversation {}
                }
            }
        }
    }
}

#[component]
fn Admin(board_id: String) -> Element {
    rsx! {
        BoardGuard { board_id,
            div { class: "flex-1 flex flex-col min-h-0",
                super::layout::PageCrumbs { label: "⚙ Administration" }
                AdminView {}
            }
        }
    }
}

#[component]
fn BoardSearch(board_id: String) -> Element {
    rsx! {
        BoardGuard { board_id: board_id.clone(),
            div { class: "flex-1 flex flex-col min-h-0",
                super::layout::PageCrumbs { label: "🔍 Search" }
                super::search::SearchView { board_id: Some(board_id) }
            }
        }
    }
}

#[component]
fn Search() -> Element {
    rsx! { super::search::SearchView {} }
}

#[component]
fn Drafts() -> Element {
    rsx! { super::drafts::DraftsView {} }
}

#[component]
fn Notifications() -> Element {
    rsx! { super::notify::NotificationsView {} }
}

#[component]
fn NotFound(route: Vec<String>) -> Element {
    if is_processed_invitation(&route) {
        return rsx! { Home {} };
    }
    let path = format!("/{}", route.join("/"));
    rsx! {
        div { class: "flex-1 flex flex-col items-center justify-center p-8 text-center",
            h1 { class: "text-6xl font-bold text-text-muted mb-4", "404" }
            p { class: "text-text-muted mb-6", "The path \"{path}\" does not exist." }
            Link { to: Route::Home {}, class: "px-4 py-2 bg-accent text-text-inverse rounded-lg", "Go to Home" }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// FreeTalk's routes unmount River's conversation (leaving "Latest
    /// events"), which River's layout never does. A write River defers from
    /// it must not touch the conversation's own signals unguarded: one did,
    /// and leaving the events view right after opening it panicked with
    /// `ValueDroppedError` (forum-reports.spec.ts, Firefox, 1 run in 10).
    #[test]
    fn deferred_history_writes_survive_the_conversation_unmounting() {
        let src = include_str!("../conversation/history_scroll.rs");
        let start = src
            .find("pub(super) fn complete_scroll_request(")
            .expect("complete_scroll_request");
        let body = &src[start..];
        let body = &body[..body.find("\n}\n").expect("its end")];
        let deferred = &body[body
            .find("crate::util::defer(")
            .expect("its deferred write")..];
        assert!(
            deferred.contains("opening_snap_done.try_peek()"),
            "the deferred write must check that the conversation's signal is alive"
        );
        assert!(
            !deferred.contains("opening_snap_done.peek()"),
            "a bare peek panics once the conversation is gone"
        );
    }

    #[test]
    fn board_routes_roundtrip() {
        let vk = ed25519_dalek::SigningKey::from_bytes(&[7; 32]).verifying_key();
        let id = bs58::encode(vk.as_bytes()).into_string();
        let route = Route::Post {
            board_id: id.clone(),
            post_id: "-5".into(),
        };
        let parsed: Route = route.to_string().parse().unwrap();
        assert_eq!(parsed, route);
        assert_eq!(board_route_of(&parsed).and_then(parse_board), Some(vk));
        assert!(parse_board("nope").is_none());
    }

    #[test]
    fn the_front_page_is_home_and_a_processed_invitation() {
        assert!(is_front_page(&Route::Home {}));
        let processed: Route = "/river-processed=abc".parse().unwrap();
        assert!(is_front_page(&processed));
        assert!(!is_front_page(&Route::Rooms {}));
        assert!(!is_front_page(&Route::Board {
            board_id: "x".into()
        }));
        let missing: Route = "/nope".parse().unwrap();
        assert!(!is_front_page(&missing));
    }
}
