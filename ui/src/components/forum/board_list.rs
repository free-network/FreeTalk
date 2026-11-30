//! The board selector across the top of the forum (FreeTalk's BoardList),
//! and the board list pieces the front page shares with it.

use super::routes::Route;
use crate::components::app::{CREATE_ROOM_MODAL, CURRENT_ROOM, ROOMS};
use crate::components::members::ImportIdentityModal;
use dioxus::prelude::*;
use ed25519_dalek::VerifyingKey;

/// A board as the lists show it.
#[derive(Clone, PartialEq)]
pub struct BoardEntry {
    /// Route id: the owner key, base58
    pub id: String,
    pub name: String,
    pub syncing: bool,
    pub owner_vk: VerifyingKey,
}

/// The user's boards in their saved order, and the open board's id. Empty
/// while the signals are busy (a nudge re-renders, per dioxus-signal-safety.md).
pub fn board_entries() -> (Vec<BoardEntry>, Option<String>) {
    crate::util::signal_guard::anchor();
    let current = match CURRENT_ROOM.try_read() {
        Ok(c) => c.owner_key,
        Err(_) => {
            crate::util::signal_guard::schedule_nudge();
            None
        }
    };
    let boards = match ROOMS.try_read() {
        Ok(rooms) => rooms
            .ordered_room_keys()
            .into_iter()
            .filter_map(|k| rooms.map.get(&k).map(|r| (k, r)))
            .map(|(k, r)| BoardEntry {
                id: bs58::encode(k.as_bytes()).into_string(),
                name: r.display_name(),
                syncing: r.is_awaiting_initial_sync(),
                owner_vk: k,
            })
            .collect(),
        Err(_) => {
            crate::util::signal_guard::schedule_nudge();
            Vec::new()
        }
    };
    (
        boards,
        current.map(|k| bs58::encode(k.as_bytes()).into_string()),
    )
}

/// "Inject sample board" (crate::sample_board). Debug builds only, and only
/// while disconnected from Freenet; release builds compile neither the
/// button nor the generator.
#[component]
pub fn InjectSampleButton(
    class: String,
    #[props(default)] on_click: Option<EventHandler<()>>,
) -> Element {
    #[cfg(debug_assertions)]
    {
        let nav = navigator();
        let allowed = match crate::components::app::SYNC_STATUS.try_read() {
            Ok(status) => crate::sample_board::injection_allowed(&status),
            Err(_) => {
                crate::util::signal_guard::schedule_nudge();
                false
            }
        };
        rsx! {
            button {
                "data-testid": "inject-sample-board-button",
                class: if allowed { "{class}" } else { "{class} opacity-50 cursor-not-allowed" },
                disabled: !allowed,
                title: if allowed { "Debug builds only: add a local board with sample members, posts and categories. It is never synced." } else { "Only while disconnected from Freenet: a sample board must never reach the network." },
                onclick: move |_| {
                    if let Some(h) = on_click {
                        h.call(());
                    }
                    crate::sample_board::inject_and_open(nav);
                },
                "🧪 Inject sample board"
            }
        }
    }
    #[cfg(not(debug_assertions))]
    {
        let _ = (class, on_click);
        rsx! {}
    }
}

/// One board as a button: its name, "(syncing…)" and the debug sample badge.
#[component]
pub fn BoardButton(
    board: BoardEntry,
    class: String,
    #[props(default)] on_click: Option<EventHandler<()>>,
) -> Element {
    let nav = navigator();
    let id = board.id.clone();
    rsx! {
        button {
            "data-testid": "board-item-{board.id}",
            class: "{class}",
            onclick: move |_| {
                if let Some(h) = on_click {
                    h.call(());
                }
                nav.push(Route::Board { board_id: id.clone() });
            },
            span { class: "truncate", "{board.name}" }
            if board.syncing {
                span { class: "ml-2 text-xs text-text-muted", "(syncing…)" }
            }
            // Debug builds' sample board (crate::local_only).
            {crate::local_only::local_only_badge(&board.owner_vk, "board-item-local-only", "ml-2 text-xs text-amber-500")}
        }
    }
}

#[component]
pub fn BoardList() -> Element {
    let mut open = use_signal(|| false);
    let mut import_active = use_signal(|| false);
    let (boards, current_id) = board_entries();
    let current_name = boards
        .iter()
        .find(|b| Some(&b.id) == current_id.as_ref())
        .map(|b| b.name.clone())
        .unwrap_or_else(|| "Select a board".to_string());

    rsx! {
        div { class: "relative flex items-center justify-between gap-3 px-4 py-3 border-b border-border bg-panel",
            Link { to: Route::Home {}, class: "flex items-center gap-2 font-bold text-xl text-text",
                img { src: asset!("/assets/freetalk_logo.svg"), class: "w-8 h-8", alt: "" }
                span { class: "hidden sm:inline", "FreeTalk" }
            }
            // The dropdown is anchored to the toggle, so it opens right under it.
            div { class: "relative flex-1 max-w-xl min-w-0",
                button {
                    "data-testid": "board-list-toggle",
                    class: "w-full flex items-center justify-between gap-2 px-4 py-2 rounded-xl bg-surface hover:bg-surface-hover text-text text-lg font-semibold",
                    onclick: move |_| open.set(!open()),
                    span { class: "truncate", "{current_name}" }
                    span { class: "text-text-muted", if open() { "▲" } else { "▼" } }
                }
                if open() {
                    div { class: "fixed inset-0 z-30", onclick: move |_| open.set(false) }
                    div {
                        "data-testid": "board-list",
                        class: "absolute left-0 right-0 top-full mt-1 bg-panel border border-border rounded-xl shadow-lg z-40 max-h-[60vh] overflow-y-auto",
                        if boards.is_empty() {
                            p { class: "p-4 text-text-muted", "No boards yet. Create one or accept an invitation." }
                        }
                        for board in boards {
                            BoardButton {
                                key: "{board.id}",
                                class: if Some(&board.id) == current_id.as_ref() { "w-full text-left px-4 py-3 bg-surface text-accent font-semibold" } else { "w-full text-left px-4 py-3 hover:bg-surface text-text" },
                                board: board.clone(),
                                on_click: move |_| open.set(false),
                            }
                        }
                        // Restoring an identity must work on a fresh node with
                        // no boards, so it lives here rather than with the board.
                        div { class: "border-t border-border p-2",
                            button {
                                "data-testid": "board-list-import-id-button",
                                class: "w-full text-left px-4 py-2 rounded-lg hover:bg-surface text-text-muted hover:text-text text-sm",
                                onclick: move |_| {
                                    open.set(false);
                                    import_active.set(true);
                                },
                                "⇩ Import ID"
                            }
                            InjectSampleButton {
                                class: "w-full text-left px-4 py-2 rounded-lg hover:bg-surface text-text-muted hover:text-text text-sm",
                                on_click: move |_| open.set(false),
                            }
                        }
                    }
                }
            }
            div { class: "flex gap-2",
                button {
                    "data-testid": "create-board-button",
                    // Square, as tall as the board toggle beside it (py-2 + text-lg).
                    class: "w-11 h-11 flex-shrink-0 flex items-center justify-center rounded-xl bg-accent hover:bg-accent-hover text-white text-2xl leading-none",
                    title: "Create board",
                    onclick: move |_| crate::util::defer(|| CREATE_ROOM_MODAL.write().show = true),
                    "+"
                }
            }
        }
        ImportIdentityModal { is_active: import_active }
    }
}
