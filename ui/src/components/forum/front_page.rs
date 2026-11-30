//! The front page (`#/`): the FreeTalk logo and name as a hero, the boards
//! as a full-width list of buttons under it, and the ways to get a board
//! (create, discover, invite code, import an identity).

use super::board_list::{board_entries, BoardButton, InjectSampleButton};
use crate::components::app::CREATE_ROOM_MODAL;
use crate::components::icons::{line_icon, IMPORT_ICON_PATH, JOIN_ICON_PATH, SEARCH_ICON_PATH};
use crate::components::members::ImportIdentityModal;
use crate::components::room_list::join_with_code_modal::JoinWithCodeModal;
use dioxus::prelude::*;

const ACTION: &str = "flex-1 min-w-[10rem] flex items-center justify-center gap-2 px-4 py-3 rounded-xl border border-border bg-panel hover:bg-surface text-text font-medium transition-colors";

#[component]
pub fn FrontPage() -> Element {
    let mut join_active = use_signal(|| false);
    let mut import_active = use_signal(|| false);
    let (boards, _) = board_entries();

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

                // Boards
                section { class: "w-full",
                    div { class: "flex items-center justify-between mb-3",
                        h2 { class: "text-lg font-semibold text-text-muted", "Your boards" }
                        button {
                            "data-testid": "front-page-create-board",
                            class: "px-4 py-2 rounded-xl bg-accent hover:bg-accent-hover text-white font-medium",
                            onclick: move |_| crate::util::defer(|| CREATE_ROOM_MODAL.write().show = true),
                            "+ New board"
                        }
                    }
                    div { class: "flex flex-col gap-2", "data-testid": "front-page-board-list",
                        if boards.is_empty() {
                            p { class: "w-full p-6 rounded-xl border border-dashed border-border text-center text-text-muted",
                                "No boards yet. Create one, discover a public board, or join with an invite code."
                            }
                        }
                        for board in boards {
                            BoardButton {
                                key: "{board.id}",
                                class: "w-full flex items-center px-5 py-4 rounded-xl bg-panel border border-border hover:border-accent/50 hover:bg-surface text-left text-lg font-semibold text-text transition-colors",
                                board: board.clone(),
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
            }
        }
        JoinWithCodeModal { is_active: join_active }
        ImportIdentityModal { is_active: import_active }
    }
}

/// The bar along the bottom of every forum page: the connection to the
/// Freenet node and the build.
#[component]
pub fn StatusBar() -> Element {
    rsx! {
        div {
            "data-testid": "status-bar",
            class: "flex-shrink-0 flex items-center justify-between gap-4 px-2 border-t border-border bg-panel text-xs text-text-muted",
            crate::components::members::ConnectionStatusIndicator {}
            span { class: "pr-2 whitespace-nowrap", "data-testid": "status-bar-build-info",
                {"Built: "} {crate::components::room_list::format_build_time_local()}
            }
        }
    }
}
