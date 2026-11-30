//! The front page (`#/`): the FreeTalk logo and name as a hero, the boards
//! as a full-width list of buttons under it, and the ways to get a board
//! (create, discover, invite code, import an identity).

use super::board_list::{board_entries, move_board, BoardButton, InjectSampleButton};
use crate::components::app::chat_delegate::{retry_rooms_load, RoomsLoadState, ROOMS_LOAD_STATE};
use crate::components::app::CREATE_ROOM_MODAL;
use crate::components::icons::{
    line_icon, IMPORT_ICON_PATH, JOIN_ICON_PATH, REORDER_ICON_PATH, SEARCH_ICON_PATH,
};
use crate::components::loading_dots::{SmallDots, WaveDots};
use crate::components::members::ImportIdentityModal;
use crate::components::room_list::join_with_code_modal::JoinWithCodeModal;
use crate::components::room_list::{
    current_restoring_more_rooms, room_list_display_state, RoomListDisplay,
};
use dioxus::prelude::*;
use dioxus_free_icons::{
    icons::fa_solid_icons::{FaChevronDown, FaChevronUp},
    Icon,
};

/// A non-list state of "Your boards": loading, migrating, empty or failed.
const STATE: &str = "w-full p-6 rounded-xl border border-dashed border-border flex flex-col items-center gap-3 text-center text-text-muted";

/// Boards advertised on the front page: (owner key in base58, name, blurb).
const FEATURED_BOARDS: &[(&str, &str, &str)] = &[(
    "22BYL4sQEvjQ7r9frDELnyvuaS9zg6fivdGGprDZecgQ",
    "FreeTalk Board",
    "The community board for FreeTalk",
)];

const ACTION: &str = "flex-1 min-w-[10rem] flex items-center justify-center gap-2 px-4 py-3 rounded-xl border border-border bg-panel hover:bg-surface text-text font-medium transition-colors";

#[component]
pub fn FrontPage() -> Element {
    let mut join_active = use_signal(|| false);
    let mut import_active = use_signal(|| false);
    // River's touch-friendly reorder mode (room_list.rs, freenet/river#348):
    // up/down per board, through the same persisted move as the rail.
    let mut reorder = use_signal(|| false);
    let (boards, _) = board_entries();
    // River's room list states (room_list.rs, freenet/river#397): never "No
    // boards yet" while boards are loading, migrating, or failed to load. An
    // unreadable load state counts as Loading, never as empty.
    crate::util::signal_guard::anchor();
    let load_state = match ROOMS_LOAD_STATE.try_read() {
        Ok(state) => *state,
        Err(_) => {
            crate::util::signal_guard::schedule_nudge();
            RoomsLoadState::Loading
        }
    };
    let display = room_list_display_state(load_state, boards.len());
    let restoring_more = current_restoring_more_rooms();
    let reorder_now = match reorder.try_read() {
        Ok(on) => *on,
        Err(_) => {
            crate::util::signal_guard::schedule_nudge();
            false
        }
    };
    let board_count = boards.len();

    rsx! {
        div { class: "flex-1 overflow-y-auto", "data-testid": "forum-home",
            div { class: "max-w-2xl mx-auto px-4 py-12 flex flex-col items-center gap-10",
                // Hero
                div { class: "flex flex-col items-center text-center gap-4", "data-testid": "front-page-hero",
                    img {
                        src: asset!("/assets/freetalk_logo.svg"),
                        class: "w-32 h-32 sm:w-40 sm:h-40",
                        alt: "FreeTalk logo",
                    }
                    h1 { class: "text-5xl sm:text-6xl font-bold text-text tracking-tight", "FreeTalk" }
                    p { class: "text-lg text-text-muted", "A forum on Freenet" }
                }

                // Featured boards
                section { class: "w-full", "data-testid": "front-page-featured",
                    h2 { class: "text-lg font-semibold text-text-muted mb-3", "Featured" }
                    div { class: "flex flex-col gap-2",
                        for (key, name, blurb) in FEATURED_BOARDS.iter() {
                            {
                                let joined = boards.iter().any(|b| b.id == *key);
                                let key = *key;
                                rsx! {
                                    button {
                                        key: "{key}",
                                        "data-testid": "featured-board-{key}",
                                        class: "w-full flex items-center gap-4 px-5 py-4 rounded-xl bg-panel border border-accent/40 hover:border-accent hover:bg-surface text-left transition-colors",
                                        // Opens it as its `?room=` link would: a board you
                                        // belong to is switched to, any other opens
                                        // read-only to join (`public_room::open_from_discover`).
                                        onclick: move |_| crate::util::defer(move || {
                                            crate::public_room::open_from_discover(key);
                                        }),
                                        img { src: asset!("/assets/freetalk_logo.svg"), class: "w-10 h-10 flex-shrink-0", alt: "" }
                                        div { class: "flex-1 min-w-0",
                                            div { class: "text-lg font-semibold text-text truncate", "{name}" }
                                            div { class: "text-sm text-text-muted truncate", "{blurb}" }
                                        }
                                        span { class: "flex-shrink-0 text-sm text-accent",
                                            if joined { "Open →" } else { "Visit →" }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }

                // Boards
                section { class: "w-full",
                    div { class: "flex items-center justify-between mb-3",
                        h2 { class: "text-lg font-semibold text-text-muted", "Your boards" }
                        div { class: "flex items-center gap-2",
                        // With one board there is nothing to reorder, but the
                        // toggle stays while reordering so it can be turned off.
                        if board_count > 1 || reorder_now {
                            button {
                                r#type: "button",
                                "data-testid": "front-page-reorder-toggle",
                                class: if reorder_now { "flex items-center gap-2 px-3 py-2 rounded-xl text-link bg-accent-soft font-medium" } else { "flex items-center gap-2 px-3 py-2 rounded-xl text-text-muted hover:text-text hover:bg-surface font-medium" },
                                title: if reorder_now { "Done reordering" } else { "Reorder boards" },
                                "aria-pressed": "{reorder_now}",
                                // Deferred: this component reads it while rendering.
                                onclick: move |_| crate::util::defer(move || {
                                    let next = !*reorder.peek();
                                    reorder.set(next);
                                }),
                                {line_icon(REORDER_ICON_PATH, 15)}
                                span { if reorder_now { "Done" } else { "Reorder" } }
                            }
                        }
                        button {
                            "data-testid": "front-page-create-board",
                            class: "px-4 py-2 rounded-xl bg-accent hover:bg-accent-hover text-text-inverse font-medium",
                            onclick: move |_| crate::util::defer(|| CREATE_ROOM_MODAL.write().show = true),
                            "+ New board"
                        }
                        }
                    }
                    div { class: "flex flex-col gap-2", "data-testid": "front-page-board-list",
                        match display {
                            RoomListDisplay::Loading => rsx! {
                                div { class: STATE, "data-testid": "front-page-boards-loading",
                                    WaveDots { test_id: "front-page-boards-loading-dots" }
                                    span { "Loading your boards" }
                                }
                            },
                            RoomListDisplay::Migrating => rsx! {
                                div { class: STATE, "data-testid": "front-page-boards-migrating",
                                    WaveDots { test_id: "front-page-boards-migrating-dots" }
                                    span { "Migrating your boards" }
                                    span { class: "text-xs opacity-70", "(one-time step after an update)" }
                                }
                            },
                            RoomListDisplay::Empty => rsx! {
                                div { class: STATE, "data-testid": "front-page-boards-empty",
                                    span { "No boards yet. Create one, discover a public board, or join with an invite code." }
                                    button {
                                        r#type: "button",
                                        "data-testid": "front-page-older-boards",
                                        class: "px-3 py-1 rounded-lg text-sm text-text-muted hover:text-text hover:bg-surface transition-colors",
                                        // Clears the "nothing found" marker and sweeps
                                        // the older delegate versions again.
                                        onclick: move |_| retry_rooms_load(),
                                        "Look for boards from older versions"
                                    }
                                }
                            },
                            RoomListDisplay::LoadFailed => rsx! {
                                div { class: STATE, "data-testid": "front-page-boards-error",
                                    span { class: "text-text", "Couldn't load your boards" }
                                    span { class: "text-sm opacity-70", "Check your connection and try again." }
                                    button {
                                        r#type: "button",
                                        "data-testid": "front-page-boards-retry",
                                        class: "px-4 py-2 rounded-lg text-sm text-text bg-surface hover:bg-surface-hover transition-colors",
                                        // Defers its own signal write (room_list.rs).
                                        onclick: move |_| retry_rooms_load(),
                                        "Retry"
                                    }
                                }
                            },
                            RoomListDisplay::List => rsx! {},
                        }
                        for (idx, board) in boards.into_iter().enumerate() {
                            div { key: "{board.id}", class: "flex items-center gap-2",
                                BoardButton {
                                    class: "flex-1 min-w-0 flex items-center px-5 py-4 rounded-xl bg-panel border border-border hover:border-accent/50 hover:bg-surface text-left text-lg font-semibold text-text transition-colors",
                                    board: board.clone(),
                                }
                                if reorder_now {
                                    ReorderButtons {
                                        board_id: board.id.clone(),
                                        owner_vk: board.owner_vk,
                                        first: idx == 0,
                                        last: idx + 1 == board_count,
                                    }
                                }
                            }
                        }
                        // A migration is still bringing boards back under a
                        // list that already shows (freenet/river#802).
                        if restoring_more {
                            div {
                                "data-testid": "front-page-boards-restoring-more",
                                class: "flex items-center gap-2 px-3 py-2 text-sm text-text-muted",
                                SmallDots { test_id: "front-page-boards-restoring-dots" }
                                span { "Restoring more boards" }
                            }
                        }
                    }
                }

                // Ways in
                div { class: "w-full flex flex-wrap gap-2",
                    button {
                        "data-testid": "front-page-discover",
                        class: ACTION,
                        onclick: move |_| crate::components::discover::open_discover(),
                        {line_icon(SEARCH_ICON_PATH, 16)}
                        span { "Discover boards" }
                    }
                    button {
                        "data-testid": "front-page-join-with-code",
                        class: ACTION,
                        onclick: move |_| join_active.set(true),
                        {line_icon(JOIN_ICON_PATH, 16)}
                        span { "Enter invite code" }
                    }
                    button {
                        "data-testid": "front-page-import-id",
                        class: ACTION,
                        onclick: move |_| import_active.set(true),
                        {line_icon(IMPORT_ICON_PATH, 16)}
                        span { "Import ID" }
                    }
                    InjectSampleButton { class: ACTION.to_string() }
                }
                // Your things on this device (forum::{search,drafts,notify}).
                div { class: "w-full flex flex-wrap gap-2", "data-testid": "front-page-local",
                    Link { to: super::routes::Route::Search {}, class: ACTION, "data-testid": "front-page-search",
                        {line_icon(SEARCH_ICON_PATH, 16)}
                        span { "Search" }
                    }
                    Link { to: super::routes::Route::Notifications {}, class: ACTION, "data-testid": "front-page-notifications",
                        span { "🔔" }
                        super::top_bar::NotificationsLabel {}
                    }
                    Link { to: super::routes::Route::Drafts {}, class: ACTION, "data-testid": "front-page-drafts",
                        span { "📝" }
                        super::top_bar::DraftsLabel {}
                    }
                }
            }
        }
        JoinWithCodeModal { is_active: join_active }
        ImportIdentityModal { is_active: import_active }
    }
}

/// ↑/↓ for one board in reorder mode, disabled at the ends of the list.
#[component]
fn ReorderButtons(
    board_id: String,
    owner_vk: ed25519_dalek::VerifyingKey,
    first: bool,
    last: bool,
) -> Element {
    const ENABLED: &str =
        "p-3 rounded-xl border border-border bg-panel text-text-muted hover:text-accent hover:bg-surface";
    const DISABLED: &str =
        "p-3 rounded-xl border border-border bg-panel text-text-muted/30 cursor-not-allowed";
    rsx! {
        div { class: "flex flex-col sm:flex-row flex-shrink-0 gap-1",
            button {
                r#type: "button",
                "data-testid": "reorder-board-up-{board_id}",
                class: if first { DISABLED } else { ENABLED },
                disabled: first,
                title: "Move up",
                "aria-label": "Move board up",
                onclick: move |_| move_board(owner_vk, true),
                Icon { width: 14, height: 14, icon: FaChevronUp }
            }
            button {
                r#type: "button",
                "data-testid": "reorder-board-down-{board_id}",
                class: if last { DISABLED } else { ENABLED },
                disabled: last,
                title: "Move down",
                "aria-label": "Move board down",
                onclick: move |_| move_board(owner_vk, false),
                Icon { width: 14, height: 14, icon: FaChevronDown }
            }
        }
    }
}

/// The bar along the bottom of every forum page but `#/rooms`, whose rail
/// footer has its own: the connection to the Freenet node and the build.
#[component]
pub fn StatusBar(
    /// The open board, whose sync chip shows here (forum::feedback)
    #[props(default)]
    board: Option<ed25519_dalek::VerifyingKey>,
) -> Element {
    rsx! {
        div {
            "data-testid": "status-bar",
            class: "flex-shrink-0 flex items-center justify-between gap-4 px-2 border-t border-border bg-panel text-xs text-text-muted",
            div { class: "flex items-center gap-2 min-w-0",
                crate::components::members::ConnectionStatusIndicator {}
                if let Some(owner_vk) = board {
                    super::feedback::SyncChip { owner_vk }
                }
            }
            span { class: "pr-2 whitespace-nowrap", "data-testid": "status-bar-build-info",
                {"Built: "} {crate::components::room_list::format_build_time_local()}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn featured_boards_are_valid_board_links() {
        for (key, name, _) in super::FEATURED_BOARDS {
            assert!(
                crate::public_room::parse_room_param(key).is_ok(),
                "{name}: {key} is not a board key"
            );
        }
    }
}
