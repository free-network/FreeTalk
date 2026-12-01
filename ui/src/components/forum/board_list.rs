//! The board selector across the top of the forum (FreeTalk's BoardList),
//! and the board list pieces the front page shares with it.

use super::routes::Route;
use crate::components::app::document_title::count_unread_in_room_data_with_mode;
use crate::components::app::freenet_api::error_report::ErrorReport;
use crate::components::app::sync_info::{RoomSyncStatus, SYNC_INFO};
use crate::components::app::{CREATE_ROOM_MODAL, CURRENT_ROOM, ROOMS};
use crate::components::icons::{line_icon, LOCK_ICON_PATH};
use crate::components::members::ImportIdentityModal;
use crate::components::room_list::unread_badge_label;
use crate::components::tooltip::WithTooltip;
use crate::room_data::NotificationMode;
use dioxus::prelude::*;
use dioxus_free_icons::{icons::fa_solid_icons::FaTriangleExclamation, Icon};
use ed25519_dalek::VerifyingKey;

/// A board as the lists show it.
#[derive(Clone, PartialEq)]
pub struct BoardEntry {
    /// Route id: the owner key, base58
    pub id: String,
    pub name: String,
    /// Awaiting its first sync, and not given up on (see `sync_error`)
    pub syncing: bool,
    pub owner_vk: VerifyingKey,
    /// Unread messages under the board's notification mode (0 when muted),
    /// as River's room list counts them
    pub unread: usize,
    /// The mode is Mentions & replies, so `unread` counts only those
    pub unread_is_mentions: bool,
    pub is_private: bool,
    /// The first sync failed for good (River's room list error marker)
    pub sync_error: Option<ErrorReport>,
}

/// River's room list rule for a sync-failed room: one still awaiting its
/// first sync whose status is a terminal error. A room that synced and later
/// hit a transient error is not "failed". `None` also when SYNC_INFO is busy;
/// that read nudges (dioxus-signal-safety.md), so the caller must have
/// anchored.
pub(crate) fn initial_sync_error(
    room: &crate::room_data::RoomData,
    owner_vk: &VerifyingKey,
) -> Option<ErrorReport> {
    if !room.is_awaiting_initial_sync() {
        return None;
    }
    let status = match SYNC_INFO.try_read() {
        Ok(si) => si.get_sync_status(owner_vk).cloned(),
        Err(_) => {
            crate::util::signal_guard::schedule_nudge();
            None
        }
    };
    match status {
        Some(RoomSyncStatus::Error(report)) => Some(report),
        _ => None,
    }
}

/// A board's unread badge (leftovers): River's count over the board's room
/// and the category rooms this client holds for it (phase 5), under the
/// board's mode. In All mode FreeTalk's own records are left out (thread
/// authors' hiding, votes, poll changes, and reports, which only the
/// board's moderators read and which count for them); polls and reposts
/// are posts and count.
pub fn board_unread(
    rooms: &crate::room_data::Rooms,
    room: &crate::room_data::RoomData,
    mode: NotificationMode,
) -> usize {
    use crate::components::forum::room_records::{CONTENT_TYPE_REPORT, CONTENT_TYPE_TOPIC_MOD};
    use crate::components::forum::polls::{CONTENT_TYPE_POLL_CHANGE, CONTENT_TYPE_VOTE};
    let index = crate::board_index::index_for(&room.owner_vk);
    let moderator = room.self_verifying_key().is_some_and(|k| {
        index
            .as_ref()
            .is_some_and(|ix| ix.view.is_moderator(&freetalk_index_core::Key(k)))
    });
    let held = crate::components::forum::held_category_rooms(rooms, index.as_deref());
    std::iter::once(room)
        .chain(held)
        .map(|r| match mode {
            NotificationMode::All => {
                crate::components::app::document_title::unread_candidate_messages(r)
                    .filter(|m| match m.message.content.content_type() {
                        CONTENT_TYPE_REPORT => moderator,
                        CONTENT_TYPE_TOPIC_MOD | CONTENT_TYPE_VOTE | CONTENT_TYPE_POLL_CHANGE => {
                            false
                        }
                        _ => true,
                    })
                    .count()
            }
            _ => count_unread_in_room_data_with_mode(r, mode),
        })
        .sum()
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
            // Phase 5: a restricted category's room is part of its board.
            .filter(|(_, r)| !crate::category_rooms::is_category_room(r))
            .map(|(k, r)| {
                let sync_error = initial_sync_error(r, &k);
                let mode = rooms.notification_mode(&k);
                BoardEntry {
                    id: bs58::encode(k.as_bytes()).into_string(),
                    name: r.display_name(),
                    syncing: r.is_awaiting_initial_sync() && sync_error.is_none(),
                    owner_vk: k,
                    unread: board_unread(&rooms, r, mode),
                    unread_is_mentions: mode == NotificationMode::MentionsAndReplies,
                    is_private: r.is_private(),
                    sync_error,
                }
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

/// River's copyable sync error (conversation.rs, `RoomSyncStatus::Error`)
/// for a board whose first sync failed for good, so the board does not look
/// merely empty. Renders nothing otherwise.
#[component]
pub fn BoardSyncError(owner_vk: VerifyingKey) -> Element {
    crate::util::signal_guard::anchor();
    let report = match ROOMS.try_read() {
        Ok(rooms) => rooms
            .map
            .get(&owner_vk)
            .and_then(|room| initial_sync_error(room, &owner_vk)),
        Err(_) => {
            crate::util::signal_guard::schedule_nudge();
            None
        }
    };
    let Some(report) = report else {
        return rsx! {};
    };
    rsx! {
        div { class: "px-4 pt-3 flex-shrink-0",
            WithTooltip {
                tip: report.summary.clone(),
                copy: report.diagnostics(),
                class: "w-full px-4 py-3 bg-error-bg rounded-lg text-sm text-danger flex items-center gap-3 text-left",
                // River's banner, so the same id: the read-only history drops its own.
                test_id: "room-sync-error",
                Icon { width: 16, height: 16, icon: FaTriangleExclamation }
                span { "{report.label}" }
            }
        }
    }
}

/// Move a board one place up or down in the saved order and persist it:
/// River's reorder (`Rooms::move_room_up`/`move_room_down`, as the room
/// list's reorder mode calls them). Deferred, so it is safe from a handler.
pub(crate) fn move_board(owner_vk: VerifyingKey, up: bool) {
    crate::util::defer(move || {
        ROOMS.with_mut(|rooms| {
            if up {
                rooms.move_room_up(owner_vk);
            } else {
                rooms.move_room_down(owner_vk);
            }
        });
        spawn(async move {
            if let Err(e) = crate::components::app::chat_delegate::save_rooms_to_delegate().await {
                dioxus::logger::tracing::error!("Failed to save board order: {}", e);
            }
        });
    });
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

/// One board as a button: its name, the private lock, the unread count,
/// "(syncing…)" or the sync-failed marker, and the debug sample badge.
#[component]
pub fn BoardButton(
    board: BoardEntry,
    class: String,
    #[props(default)] on_click: Option<EventHandler<()>>,
) -> Element {
    let nav = navigator();
    let id = board.id.clone();
    let unread_title = unread_badge_label(board.unread, board.unread_is_mentions);
    rsx! {
        button {
            "data-testid": "board-item-{board.id}",
            // The frame the sync-error marker's tooltip spans (main.css).
            class: "tooltip-frame {class}",
            onclick: move |_| {
                if let Some(h) = on_click {
                    h.call(());
                }
                nav.push(Route::Board { board_id: id.clone() });
            },
            span { class: "flex items-center gap-2 w-full min-w-0",
                span { class: "truncate", "{board.name}" }
                if board.is_private {
                    span {
                        "data-testid": "board-private-marker",
                        class: "flex-shrink-0 text-text-muted",
                        title: "Private board (members-only, end-to-end encrypted)",
                        "aria-label": "Private board",
                        {line_icon(LOCK_ICON_PATH, 14)}
                    }
                }
                if board.syncing {
                    span { class: "text-xs font-normal text-text-muted", "(syncing…)" }
                } else if let Some(report) = board.sync_error.clone() {
                    // No copy here: the marker sits inside the board's button,
                    // and the board's own page shows the copyable error.
                    WithTooltip {
                        tip: report.summary.clone(),
                        class: "flex-shrink-0 text-danger tooltip-host--end tooltip-host--framed tooltip-host--below",
                        test_id: "board-sync-error-marker",
                        role: "img",
                        "aria-label": "Board sync failed: {report.label}",
                        Icon { width: 12, height: 12, icon: FaTriangleExclamation }
                    }
                }
                // Debug builds' sample board (crate::local_only).
                {crate::local_only::local_only_badge(&board.owner_vk, "board-item-local-only", "text-xs font-normal text-amber-500")}
                if board.unread > 0 {
                    span {
                        "data-testid": "board-unread-badge",
                        class: "ml-auto flex-shrink-0 inline-flex items-center justify-center min-w-5 h-[18px] px-1.5 rounded-full text-[11.5px] font-bold tabular-nums bg-accent-soft text-link",
                        title: "{unread_title}",
                        "aria-label": "{unread_title}",
                        "{board.unread}"
                    }
                }
            }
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
                    class: "w-11 h-11 flex-shrink-0 flex items-center justify-center rounded-xl bg-accent hover:bg-accent-hover text-text-inverse text-2xl leading-none",
                    title: "Create board",
                    onclick: move |_| crate::util::defer(|| CREATE_ROOM_MODAL.write().show = true),
                    "+"
                }
            }
        }
        ImportIdentityModal { is_active: import_active }
    }
}
