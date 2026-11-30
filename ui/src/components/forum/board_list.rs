//! The board selector across the top of the forum (FreeTalk's BoardList).

use super::routes::Route;
use crate::components::app::{CREATE_ROOM_MODAL, CURRENT_ROOM, ROOMS};
use crate::components::members::ImportIdentityModal;
use dioxus::prelude::*;

#[component]
pub fn BoardList() -> Element {
    let mut open = use_signal(|| false);
    let mut import_active = use_signal(|| false);
    let nav = navigator();

    crate::util::signal_guard::anchor();
    let current = match CURRENT_ROOM.try_read() {
        Ok(c) => c.owner_key,
        Err(_) => {
            crate::util::signal_guard::schedule_nudge();
            None
        }
    };
    let boards: Vec<(String, String, bool)> = match ROOMS.try_read() {
        Ok(rooms) => rooms
            .ordered_room_keys()
            .into_iter()
            .filter_map(|k| rooms.map.get(&k).map(|r| (k, r)))
            .map(|(k, r)| {
                (
                    bs58::encode(k.as_bytes()).into_string(),
                    r.display_name(),
                    r.is_awaiting_initial_sync(),
                )
            })
            .collect(),
        Err(_) => {
            crate::util::signal_guard::schedule_nudge();
            Vec::new()
        }
    };
    let current_id = current.map(|k| bs58::encode(k.as_bytes()).into_string());
    let current_name = boards
        .iter()
        .find(|(id, ..)| Some(id) == current_id.as_ref())
        .map(|(_, n, _)| n.clone())
        .unwrap_or_else(|| "Select a board".to_string());

    rsx! {
        div { class: "relative flex items-center justify-between gap-3 px-4 py-3 border-b border-border bg-panel",
            Link { to: Route::Home {}, class: "flex items-center gap-2 font-bold text-xl text-text",
                img { src: asset!("/assets/freetalk_logo.svg"), class: "w-8 h-8", alt: "" }
                span { class: "hidden sm:inline", "FreeTalk" }
            }
            button {
                "data-testid": "board-list-toggle",
                class: "flex-1 max-w-xl flex items-center justify-between gap-2 px-4 py-2 rounded-xl bg-surface hover:bg-surface-hover text-text text-lg font-semibold",
                onclick: move |_| open.set(!open()),
                span { class: "truncate", "{current_name}" }
                span { class: "text-text-muted", if open() { "▲" } else { "▼" } }
            }
            div { class: "flex gap-2",
                button {
                    "data-testid": "create-board-button",
                    class: "px-3 py-2 rounded-xl bg-accent hover:bg-accent-hover text-white",
                    title: "Create board",
                    onclick: move |_| crate::util::defer(|| CREATE_ROOM_MODAL.write().show = true),
                    "+"
                }
                Link {
                    to: Route::Rooms {},
                    class: "px-3 py-2 rounded-xl bg-surface hover:bg-surface-hover text-text",
                    title: "All boards, invitations and direct messages",
                    "☰"
                }
            }
            if open() {
                div { class: "fixed inset-0 z-30", onclick: move |_| open.set(false) }
                div {
                    "data-testid": "board-list",
                    class: "absolute left-1/2 -translate-x-1/2 top-full mt-1 w-full max-w-xl bg-panel border border-border rounded-xl shadow-lg z-40 max-h-[60vh] overflow-y-auto",
                    if boards.is_empty() {
                        p { class: "p-4 text-text-muted", "No boards yet. Create one or accept an invitation." }
                    }
                    for (id, name, syncing) in boards {
                        button {
                            key: "{id}",
                            "data-testid": "board-item-{id}",
                            class: if Some(&id) == current_id.as_ref() { "w-full text-left px-4 py-3 bg-surface text-accent font-semibold" } else { "w-full text-left px-4 py-3 hover:bg-surface text-text" },
                            onclick: {
                                let id = id.clone();
                                move |_| {
                                    open.set(false);
                                    nav.push(Route::Board { board_id: id.clone() });
                                }
                            },
                            "{name}"
                            if syncing {
                                span { class: "ml-2 text-xs text-text-muted", "(syncing…)" }
                            }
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
                        div { "data-testid": "board-list-build-info", class: "px-4 pt-1 text-xs text-text-muted",
                            {"Built: "} {crate::components::room_list::format_build_time_local()}
                        }
                    }
                }
            }
        }
        ImportIdentityModal { is_active: import_active }
    }
}
