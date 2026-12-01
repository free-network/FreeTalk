//! Phase 5 in the admin view: restricted categories (each its own private
//! River room). The owner makes a category restricted; the owner and admins
//! manage its access group and its moderator group (board index groups),
//! and see the sync job's last run, what the room still needs, and what
//! waits for the owner's client. Until a sync runs, a member removed from
//! the access group can still read and post in the room: the view says so.

use std::collections::{BTreeSet, HashMap};

use dioxus::prelude::*;
use freetalk_index_core::{Frontier, GroupRole, IndexBody, Key, Principal, RecordId};
use river_core::room_state::member::MemberId;
use river_core::room_state::message::MessageId;

use crate::category_rooms::runner::{self, SyncStatus, CATEGORY_SYNC};
use crate::components::app::ROOMS;

fn key_of(b58: &str) -> Option<Key> {
    let bytes: [u8; 32] = bs58::decode(b58).into_vec().ok()?.try_into().ok()?;
    ed25519_dalek::VerifyingKey::from_bytes(&bytes)
        .ok()
        .map(Key)
}

fn ago(ms: f64) -> String {
    let now = crate::util::get_current_system_time()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as f64;
    let s = ((now - ms) / 1000.0).max(0.0) as u64;
    match s {
        0..=59 => format!("{s} s ago"),
        60..=3599 => format!("{} min ago", s / 60),
        _ => format!("{} h ago", s / 3600),
    }
}

/// One group's members with Add and Remove (written to the board index).
#[component]
fn GroupMembers(
    board: super::BoardView,
    group: RecordId,
    label: String,
    testid: String,
    members: Vec<(String, String)>,
    candidates: Vec<(String, String)>,
    error: Signal<Option<String>>,
) -> Element {
    let mut add = use_signal(String::new);
    let write = {
        let board = board.clone();
        move |body: IndexBody| {
            let mut error = error;
            match super::category_admin::write(&board, body) {
                Ok(()) => error.set(None),
                Err(e) => error.set(Some(e)),
            }
        }
    };
    rsx! {
        div { "data-testid": "{testid}", class: "space-y-1",
            p { class: "text-sm font-medium text-text", "{label}" }
            if members.is_empty() {
                p { class: "text-xs text-text-muted", "Nobody yet." }
            }
            for (k, name) in members {
                div { key: "{k}", "data-testid": "{testid}-item", class: "flex items-center justify-between text-sm",
                    span { class: "text-text", "{name}" }
                    button {
                        "data-testid": "{testid}-remove",
                        class: "text-xs text-text-muted hover:text-red-500",
                        onclick: {
                            let write = write.clone();
                            let board = board.clone();
                            move |_| {
                                let Some(key) = key_of(&k) else { return };
                                let entries = crate::board_index::index_for(&board.owner_vk)
                                    .map(|ix| ix.state.heads_by(&[key].into()))
                                    .unwrap_or_default();
                                write(IndexBody::GroupRemove {
                                    group,
                                    principal: Principal::Key(key),
                                    role: GroupRole::Member,
                                    frontier: Frontier { entries, pages: BTreeSet::new() },
                                })
                            }
                        },
                        "Remove"
                    }
                }
            }
            div { class: "flex gap-2",
                select {
                    "data-testid": "{testid}-add",
                    class: "flex-1 p-1 rounded bg-panel text-text text-sm",
                    value: "{add}",
                    oninput: move |e| add.set(e.value()),
                    option { value: "", "Choose a member" }
                    for (k, n) in candidates {
                        option { key: "{k}", value: "{k}", "{n}" }
                    }
                }
                button {
                    "data-testid": "{testid}-add-button",
                    class: "px-3 py-1 rounded bg-panel hover:bg-surface-hover text-text text-sm",
                    onclick: move |_| {
                        let Some(key) = key_of(&add()) else { return };
                        write(IndexBody::GroupAdd {
                            group,
                            principal: Principal::Key(key),
                            role: GroupRole::Member,
                        });
                        add.set(String::new());
                    },
                    "Add"
                }
            }
        }
    }
}

#[component]
pub fn RestrictedCategories() -> Element {
    let mut choose = use_signal(String::new);
    let error = use_signal(|| None::<String>);
    let Some(board) = super::current_board() else {
        return rsx! {};
    };
    if !board.is_admin {
        return rsx! {};
    }
    let Some(ix) = crate::board_index::index_for(&board.owner_vk) else {
        return rsx! {};
    };
    let names = super::audit::member_names(&board.owner_vk).unwrap_or_default();
    let by_id: HashMap<MemberId, String> = names
        .iter()
        .filter_map(|(k, n)| {
            ed25519_dalek::VerifyingKey::from_bytes(k)
                .ok()
                .map(|vk| (MemberId::from(&vk), n.clone()))
        })
        .collect();
    let name_of_id = |id: MemberId| {
        by_id
            .get(&id)
            .cloned()
            .unwrap_or_else(|| board.member_name(&id))
    };
    let name_of_key = |k: &Key| {
        names
            .get(k.0.as_bytes())
            .cloned()
            .unwrap_or_else(|| format!("key {}", super::index_panel::key_short(k)))
    };
    let candidates: Vec<(String, String)> = {
        let mut v: Vec<(String, String)> = names
            .iter()
            .filter(|(k, _)| **k != board.owner_vk.to_bytes())
            .map(|(k, n)| (bs58::encode(k).into_string(), n.clone()))
            .collect();
        v.sort_by(|a, b| a.1.cmp(&b.1));
        v
    };
    let statuses: HashMap<(ed25519_dalek::VerifyingKey, MessageId), SyncStatus> =
        match CATEGORY_SYNC.try_read() {
            Ok(m) => m.clone(),
            Err(_) => {
                crate::util::signal_guard::schedule_nudge();
                HashMap::new()
            }
        };
    let previews: HashMap<MessageId, crate::category_rooms::reconcile::Plan> =
        match ROOMS.try_read() {
            Ok(rooms) => ix
                .view
                .category_rooms
                .keys()
                .filter_map(|c| Some((c.clone(), runner::preview(&rooms, &board.owner_vk, c)?)))
                .collect(),
            Err(_) => {
                crate::util::signal_guard::schedule_nudge();
                HashMap::new()
            }
        };
    let group_rows = |g: &RecordId| -> Vec<(String, String)> {
        ix.view
            .groups
            .get(g)
            .map(|v| {
                v.members
                    .iter()
                    .filter_map(|p| match p {
                        Principal::Key(k) => {
                            Some((bs58::encode(k.0.as_bytes()).into_string(), name_of_key(k)))
                        }
                        Principal::Group(_) => None,
                    })
                    .collect()
            })
            .unwrap_or_default()
    };
    let unrestricted: Vec<(MessageId, String)> = board
        .messages
        .iter()
        .filter(|m| m.is_category() && !ix.view.category_rooms.contains_key(&m.id))
        .map(|m| (m.id.clone(), m.title.clone()))
        .collect();
    let owner_vk = board.owner_vk;
    let make = {
        let board = board.clone();
        move |_| {
            let mut error = error;
            let Some(category) = super::parse_id(&choose()) else {
                error.set(Some("Choose a category.".into()));
                return;
            };
            let name = board
                .find(&category)
                .map(|m| m.title.clone())
                .unwrap_or_default();
            // On a private board the index (public) must not carry its name.
            let label = if board.is_public {
                name.clone()
            } else {
                "Restricted category".into()
            };
            match runner::make_restricted(board.owner_vk, category, name, label, Vec::new()) {
                Ok(()) => {
                    error.set(None);
                    choose.set(String::new());
                }
                Err(e) => error.set(Some(e)),
            }
        }
    };

    rsx! {
        section { "data-testid": "restricted-categories", class: "space-y-3",
            h2 { class: "text-lg font-semibold text-text", "Restricted categories" }
            p { class: "text-sm text-text-muted",
                "A restricted category is its own private room: only members of its access group read and post there. Its moderators, with the board's admins, are the room's moderators. The owner's or an admin's client applies changes when it syncs (every few seconds while open); until then a member removed from access can still read and post there."
            }
            if board.is_owner && !unrestricted.is_empty() {
                div { class: "flex gap-2",
                    select {
                        "data-testid": "restricted-make-category",
                        class: "flex-1 p-2 rounded bg-surface text-text",
                        value: "{choose}",
                        oninput: move |e| choose.set(e.value()),
                        option { value: "", "Choose a category to restrict" }
                        for (id, name) in unrestricted {
                            option { key: "{super::id_string(&id)}", value: "{super::id_string(&id)}", "{name}" }
                        }
                    }
                    button {
                        "data-testid": "restricted-make-button",
                        class: "px-4 py-2 rounded-lg bg-accent hover:bg-accent-hover text-text-inverse",
                        onclick: make,
                        "Make restricted"
                    }
                }
            }
            if let Some(e) = error() {
                p { "data-testid": "restricted-error", class: "text-sm text-red-500", "{e}" }
            }
            if ix.view.category_rooms.is_empty() {
                p { class: "bg-surface rounded-lg p-4 text-text-muted", "No restricted categories." }
            }
            for (category, c) in ix.view.category_rooms.clone() {
                {
                    let cid = super::id_string(&category);
                    let title = board.find(&category).map(|m| m.title.clone()).unwrap_or_else(|| format!("category {cid}"));
                    let state = board.restricted.get(&category).cloned();
                    let status = statuses.get(&(owner_vk, category.clone())).cloned();
                    let preview = previews.get(&category).cloned();
                    // What the room needs now (the last run's list goes
                    // stale with the next group change).
                    let (pending, blocked) = match (&preview, &status) {
                        (Some(p), _) => (p.actions.clone(), p.blocked.clone()),
                        (None, Some(s)) => (s.pending.clone(), s.blocked.clone()),
                        (None, None) => (Vec::new(), Vec::new()),
                    };
                    // An admin's client only bans (River lets deputies ban).
                    let waiting = if board.is_owner {
                        0
                    } else {
                        pending.iter().filter(|a| a.owner_only()).count()
                    };
                    let pending: Vec<String> = pending.iter().map(|a| a.describe(&name_of_id)).collect();
                    let blocked: Vec<String> = blocked
                        .iter()
                        .map(|b| format!("{}: {}", name_of_key(&b.key), b.why))
                        .collect();
                    rsx! {
                        div { key: "{cid}", "data-testid": "restricted-item-{cid}", class: "bg-surface rounded-lg p-3 space-y-3",
                            div { class: "flex items-center justify-between gap-2",
                                p { "data-testid": "restricted-name", class: "font-medium text-text", "🔒 {title}" }
                                span { class: "text-xs text-text-muted font-mono", title: "The room's owner key (derived from the board owner's)",
                                    "room {super::index_panel::key_short(&c.room_owner)}"
                                }
                            }
                            if let Some(st) = state.clone() {
                                p { "data-testid": "restricted-room-state", "data-state": st.slug(), class: "text-xs text-text-muted", "{st.notice()}" }
                            }
                            GroupMembers {
                                board: board.clone(),
                                group: c.access,
                                label: "Access group".to_string(),
                                testid: "restricted-access".to_string(),
                                members: group_rows(&c.access),
                                candidates: candidates.clone(),
                                error,
                            }
                            if let Some(m) = c.moderators {
                                GroupMembers {
                                    board: board.clone(),
                                    group: m,
                                    label: "Moderators (with the board's admins, the room's deputies)".to_string(),
                                    testid: "restricted-moderators".to_string(),
                                    members: group_rows(&m),
                                    candidates: candidates.clone(),
                                    error,
                                }
                            }
                            div { "data-testid": "restricted-sync", class: "space-y-1 text-sm",
                                div { class: "flex items-center justify-between gap-2",
                                    p { "data-testid": "restricted-sync-last-run", class: "text-text-muted",
                                        match &status {
                                            Some(SyncStatus { last_run_ms: Some(ms), applied, .. }) => format!("Last sync on this device: {}, {applied} change(s) applied.", ago(*ms)),
                                            _ => "Not synced from this device yet.".to_string(),
                                        }
                                    }
                                    button {
                                        "data-testid": "restricted-sync-now",
                                        class: "px-3 py-1 rounded bg-panel hover:bg-surface-hover text-text",
                                        onclick: move |_| runner::run_now(owner_vk),
                                        "Sync now"
                                    }
                                }
                                if let Some(e) = status.as_ref().and_then(|s| s.error.clone()) {
                                    p { "data-testid": "restricted-sync-error", class: "text-amber-500", "{e}" }
                                }
                                if pending.is_empty() {
                                    p { "data-testid": "restricted-sync-clean", class: "text-text-muted", "The room matches the access groups." }
                                } else {
                                    p { class: "text-text", "Waiting for sync:" }
                                    ul { "data-testid": "restricted-sync-pending", class: "list-disc ml-5 text-text",
                                        for (i, line) in pending.into_iter().enumerate() {
                                            li { key: "{i}", "data-testid": "restricted-sync-pending-item", "{line}" }
                                        }
                                    }
                                    if waiting > 0 {
                                        p { "data-testid": "restricted-sync-waiting-owner", class: "text-text-muted",
                                            "{waiting} of these need the board owner's client (only it holds the room's key)."
                                        }
                                    }
                                }
                                for (i, line) in blocked.into_iter().enumerate() {
                                    p { key: "{i}", "data-testid": "restricted-sync-blocked", class: "text-amber-500", "⚠ {line}" }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
