//! FreeTalk's hash routes. A board route makes its board the current room;
//! selecting a room elsewhere (River's room list, a delegate restore, an
//! accepted invitation) navigates to that board.

use super::admin_view::AdminView;
use super::board_list::BoardList;
use super::category::CreateCategoryModal;
use super::compose::ComposeModal;
use super::posts_view::{PostView, PostsView};
use super::top_bar::TopBar;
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
        #[route("/board/:board_id/category/:category_id")]
        Category { board_id: String, category_id: String },
        #[route("/board/:board_id/post/:post_id")]
        Post { board_id: String, post_id: String },
        #[route("/board/:board_id/members")]
        Members { board_id: String },
        #[route("/board/:board_id/chat")]
        Chat { board_id: String },
        #[route("/board/:board_id/admin")]
        Admin { board_id: String },
        #[route("/:..route")]
        NotFound { route: Vec<String> },
}

fn parse_board(board_id: &str) -> Option<VerifyingKey> {
    let bytes: [u8; 32] = bs58::decode(board_id).into_vec().ok()?.try_into().ok()?;
    VerifyingKey::from_bytes(&bytes).ok()
}

fn board_route_of(route: &Route) -> Option<&str> {
    match route {
        Route::Board { board_id }
        | Route::Category { board_id, .. }
        | Route::Post { board_id, .. }
        | Route::Members { board_id }
        | Route::Chat { board_id }
        | Route::Admin { board_id } => Some(board_id),
        _ => None,
    }
}

#[component]
fn ForumLayout() -> Element {
    let route = use_route::<Route>();
    let nav = navigator();
    // The URL's board as of the latest render. The effects below read it
    // without subscribing: the CURRENT_ROOM -> URL effect must run on room
    // selections only, never on navigation, or leaving a board (Home,
    // /rooms) would bounce straight back to it.
    let url_now = use_hook(|| Rc::new(Cell::new(None::<VerifyingKey>)));
    let url_board = board_route_of(&route).and_then(parse_board);
    url_now.set(url_board);

    // URL -> CURRENT_ROOM for board routes.
    let url_seen = url_now.clone();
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
    let mut first_run = true;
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
        let mount = std::mem::replace(&mut first_run, false);
        let Some(vk) = current else { return };
        if url != Some(vk) && !(mount && url.is_some()) {
            nav.push(Route::Board {
                board_id: bs58::encode(vk.as_bytes()).into_string(),
            });
        }
    });

    let on_board = url_board.is_some();
    rsx! {
        div { class: "flex flex-col h-full min-h-0",
            BoardList {}
            if on_board {
                TopBar {}
            }
            div { class: "flex-1 min-h-0 flex flex-col overflow-hidden",
                Outlet::<Route> {}
            }
        }
        ComposeModal {}
        CreateCategoryModal {}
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
                Link { to: Route::Home {}, class: "px-4 py-2 bg-accent text-white rounded-lg", "Go to Home" }
            }
        }
    }
}

#[component]
fn Home() -> Element {
    rsx! {
        div { class: "flex-1 flex flex-col items-center justify-center text-text-muted", "data-testid": "forum-home",
            p { class: "text-xl", "Select a board above or create one" }
            p { class: "text-sm mt-2", "Posts will appear here" }
        }
    }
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
fn Category(board_id: String, category_id: String) -> Element {
    rsx! { BoardGuard { board_id, PostsView { category_id: Some(category_id) } } }
}

#[component]
fn Post(board_id: String, post_id: String) -> Element {
    rsx! { BoardGuard { board_id, PostView { post_id } } }
}

#[component]
fn Members(board_id: String) -> Element {
    rsx! {
        BoardGuard { board_id,
            div { class: "flex-1 flex min-h-0 max-w-xl w-full mx-auto",
                crate::components::members::MemberList {}
            }
        }
    }
}

/// River's chat view of the same room.
#[component]
fn Chat(board_id: String) -> Element {
    rsx! {
        BoardGuard { board_id,
            div { class: "flex-1 flex min-h-0",
                crate::components::conversation::Conversation {}
            }
        }
    }
}

#[component]
fn Admin(board_id: String) -> Element {
    rsx! { BoardGuard { board_id, AdminView {} } }
}

#[component]
fn NotFound(route: Vec<String>) -> Element {
    // River keeps processed invitations in the fragment
    // (`#river-processed=...`, receive_invitation_modal.rs); that is not a
    // page, so show Home for it.
    if route
        .first()
        .is_some_and(|s| s.starts_with("river-processed="))
    {
        return rsx! { Home {} };
    }
    let path = format!("/{}", route.join("/"));
    rsx! {
        div { class: "flex-1 flex flex-col items-center justify-center p-8 text-center",
            h1 { class: "text-6xl font-bold text-text-muted mb-4", "404" }
            p { class: "text-text-muted mb-6", "The path \"{path}\" does not exist." }
            Link { to: Route::Home {}, class: "px-4 py-2 bg-accent text-white rounded-lg", "Go to Home" }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
