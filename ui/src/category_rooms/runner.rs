//! Running the category room sync job (phase 5) in this client, and its
//! status for the admin view.
//!
//! - [`make_restricted`]: the board owner turns a category into a
//!   restricted one: an access group and a moderator group in the board
//!   index, the category's room created with the derived key, then the
//!   `CategoryRoom` record naming them.
//! - [`run_now`]: one pass of [`super::reconcile`] over a board's category
//!   rooms that this client holds, applying what it may (everything as the
//!   owner, bans as a deputy) and recording the rest as pending.
//! - [`start`]: on a connected client, every [`TICK_MS`]: add the category
//!   rooms the viewer belongs to ([`super::import_room`]) and run the job on
//!   the boards this client owns or administers. If every owner and admin
//!   client is offline nothing syncs; the admin view says so.

use std::collections::HashMap;

use dioxus::logger::tracing::{info, warn};
use dioxus::prelude::*;
use ed25519_dalek::VerifyingKey;
use freetalk_index_core::{IndexBody, Key, Principal};
use river_core::room_state::member::MemberId;
use river_core::room_state::message::MessageId;

use super::reconcile::{self, Blocked, SyncAction};
use crate::components::app::ROOMS;

/// How often a connected client runs the job.
#[cfg_attr(feature = "no-sync", allow(dead_code))]
pub const TICK_MS: u64 = 15_000;

/// The job's state for one category room, as the admin view shows it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SyncStatus {
    /// When this client last ran it (ms since the epoch).
    pub last_run_ms: Option<f64>,
    /// What that run applied.
    pub applied: usize,
    /// What the room still needs (after that run).
    pub pending: Vec<SyncAction>,
    /// Of `pending`, what this client may not do (waits for the owner).
    pub waiting_for_owner: usize,
    pub blocked: Vec<Blocked>,
    /// Why it could not run.
    pub error: Option<String>,
}

/// Per (board, category). Written only from `defer`.
pub static CATEGORY_SYNC: GlobalSignal<HashMap<(VerifyingKey, MessageId), SyncStatus>> =
    Global::new(HashMap::new);

fn now_ms() -> f64 {
    crate::util::get_current_system_time()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as f64
}

/// The plan for one category room now, without applying it: what the
/// admin view lists as pending before any run.
pub fn preview(
    rooms: &crate::room_data::Rooms,
    board: &VerifyingKey,
    category: &MessageId,
) -> Option<reconcile::Plan> {
    let ix = crate::board_index::index_for(board)?;
    let c = ix.view.category_rooms.get(category)?;
    let room = rooms.map.get(&c.room_owner.0)?;
    if room.is_awaiting_initial_sync() {
        return None;
    }
    let board_room = rooms.map.get(board)?;
    Some(reconcile::plan(
        &ix.view,
        category,
        &c.room_owner.0,
        &room.room_state,
        &reconcile::board_bans(board_room),
    ))
}

/// One pass over `board`'s category rooms. Must run inside `defer`.
fn run_pass(board: VerifyingKey) {
    let Some(ix) = crate::board_index::index_for(&board) else {
        return;
    };
    let mut statuses = Vec::new();
    let mut touched = Vec::new();
    ROOMS.with_mut(|rooms| {
        let Some(board_room) = rooms.map.get(&board) else {
            return;
        };
        let bans = reconcile::board_bans(board_room);
        let me_board = board_room.self_verifying_key();
        for (category, c) in &ix.view.category_rooms {
            let room_vk = c.room_owner.0;
            let mut status = SyncStatus {
                last_run_ms: Some(now_ms()),
                ..Default::default()
            };
            let Some(room) = rooms.map.get_mut(&room_vk) else {
                status.error = Some("This device does not hold the category's room.".into());
                statuses.push((category.clone(), status));
                continue;
            };
            if room.is_awaiting_initial_sync() {
                status.error =
                    Some("The category's room has not arrived from the network yet.".into());
                statuses.push((category.clone(), status));
                continue;
            }
            let plan = reconcile::plan(&ix.view, category, &room_vk, &room.room_state, &bans);
            let sk = room.signing_key().cloned();
            let deputy = me_board.is_some_and(|vk| {
                room.room_state
                    .member_info
                    .deputies_of(MemberId::from(&room_vk))
                    .contains(&MemberId::from(&vk))
            });
            let doable = sk
                .as_ref()
                .map(|sk| plan.doable_by(&sk.verifying_key(), &room_vk, deputy))
                .unwrap_or_default();
            if let (Some(sk), false) = (sk.as_ref(), doable.is_empty()) {
                match reconcile::apply(room, sk, &doable) {
                    Ok(n) => {
                        status.applied = n;
                        touched.push(room_vk);
                        info!("category room sync: applied {n} change(s)");
                    }
                    Err(e) => {
                        warn!("category room sync failed: {e}");
                        status.error = Some(e);
                    }
                }
            }
            let after = reconcile::plan(&ix.view, category, &room_vk, &room.room_state, &bans);
            let doable_after = sk
                .as_ref()
                .map(|sk| after.doable_by(&sk.verifying_key(), &room_vk, deputy).len())
                .unwrap_or(0);
            status.waiting_for_owner = after.actions.len() - doable_after;
            status.pending = after.actions;
            status.blocked = after.blocked;
            statuses.push((category.clone(), status));
        }
    });
    for vk in touched {
        if !crate::local_only::is_local_only(&vk) {
            crate::components::app::mark_needs_sync(vk);
        }
    }
    let mut map = CATEGORY_SYNC.write();
    for (category, status) in statuses {
        map.insert((board, category), status);
    }
}

/// Runs the job for `board` now (the admin view's button, and the timer).
pub fn run_now(board: VerifyingKey) {
    crate::util::defer(move || run_pass(board));
}

/// The board owner makes `category` restricted: two groups (access, with
/// `members`; moderators, empty) named after `group_label` (the index is
/// public: a private board's caller passes no category name), the
/// category's room named `name`, then the `CategoryRoom` record. Must be
/// the board owner on this device.
pub fn make_restricted(
    board: VerifyingKey,
    category: MessageId,
    name: String,
    group_label: String,
    members: Vec<Key>,
) -> Result<(), String> {
    let (sk, nickname) = {
        let rooms = ROOMS
            .try_read()
            .map_err(|_| "Busy; try again.".to_string())?;
        let room = rooms.map.get(&board).ok_or("No such board.")?;
        let sk = room
            .signing_key()
            .cloned()
            .ok_or("This device doesn't hold your key for this board.")?;
        if sk.verifying_key() != board {
            return Err("Only the board's owner can restrict a category.".into());
        }
        let nickname = room
            .room_state
            .member_info
            .canonical(MemberId::from(&board))
            .map(|i| {
                crate::util::display_name::display_nickname(
                    &i.member_info.preferred_nickname,
                    &room.secrets,
                )
            })
            .unwrap_or_else(|| "Owner".into());
        (sk, nickname)
    };
    let ix = crate::board_index::index_for(&board).ok_or("The board index has not arrived yet.")?;
    if ix.view.category_rooms.contains_key(&category) {
        return Err("This category is already restricted.".into());
    }
    let access = crate::board_index::write_now(
        &board,
        IndexBody::GroupCreate {
            name: format!("{group_label}: access"),
            owners: Default::default(),
            members: members.into_iter().map(Principal::Key).collect(),
        },
        &sk,
    )?;
    let moderators = crate::board_index::write_now(
        &board,
        IndexBody::GroupCreate {
            name: format!("{group_label}: moderators"),
            owners: Default::default(),
            members: Default::default(),
        },
        &sk,
    )?;
    let room = super::create_room(&sk, &category, &name, &nickname);
    let room_vk = room.owner_vk;
    crate::board_index::write_now(
        &board,
        IndexBody::CategoryRoom {
            category: category.clone(),
            room_owner_vk: Key(room_vk),
            access,
            moderators: Some(moderators),
        },
        &sk,
    )?;
    add_owned_room(board, room);
    run_now(board);
    Ok(())
}

/// Puts a category room this client owns into `ROOMS` (local with a local
/// board), and lets the delegate hold its key, as River does for a room the
/// user creates.
fn add_owned_room(board: VerifyingKey, room: crate::room_data::RoomData) {
    let room_vk = room.owner_vk;
    let local = crate::local_only::is_local_only(&board);
    #[cfg(debug_assertions)]
    if local {
        crate::local_only::mark_local_only(room_vk);
    }
    #[cfg(not(feature = "no-sync"))]
    let (sk, contract_id) = (room.self_sk.clone(), **room.contract_key.id());
    crate::util::defer(move || {
        ROOMS.with_mut(|rooms| {
            rooms.map.entry(room_vk).or_insert(room);
        });
    });
    #[cfg(not(feature = "no-sync"))]
    if !local {
        if let Some(sk) = sk {
            crate::util::safe_spawn_local(async move {
                let key = room_vk.to_bytes();
                if let Err(e) = crate::signing::store_signing_key(key, &sk).await {
                    warn!("category room: key not stored in the delegate: {e}");
                    return;
                }
                let _ = crate::components::app::chat_delegate::ensure_room_subscription_once(
                    key,
                    contract_id,
                )
                .await;
            });
        }
        crate::components::app::mark_needs_sync(room_vk);
    }
}

/// Adds the category rooms of every board in `ROOMS` that this client
/// should hold and does not: as a member of the access group, with the
/// board key; as the board owner (another device created the room), with
/// the derived key. Their state comes from the network.
#[cfg_attr(feature = "no-sync", allow(dead_code))]
fn join_missing() {
    let Ok(rooms) = ROOMS.try_read() else {
        return;
    };
    let mut add = Vec::new();
    for (board, room) in rooms.map.iter() {
        if crate::local_only::is_local_only(board) || super::is_category_room(room) {
            continue;
        }
        let Some(ix) = crate::board_index::index_for(board) else {
            continue;
        };
        let Some(sk) = room.signing_key() else {
            continue;
        };
        for (category, c) in &ix.view.category_rooms {
            if rooms.map.contains_key(&c.room_owner.0) {
                continue;
            }
            let me = Key(sk.verifying_key());
            let key = if me.0 == *board {
                freetalk_index_core::category_room::category_room_key(sk, category)
            } else if ix.view.category_room_members(category).contains(&me) {
                sk.clone()
            } else {
                continue;
            };
            if key.verifying_key() == c.room_owner.0 || key.verifying_key() == me.0 {
                add.push(super::import_room(c.room_owner.0, key));
            }
        }
    }
    drop(rooms);
    for room in add {
        let vk = room.owner_vk;
        info!("category room: adding a restricted category's room");
        crate::util::defer(move || {
            ROOMS.with_mut(|rooms| {
                rooms.map.entry(vk).or_insert(room);
            });
        });
        crate::components::app::mark_needs_sync(vk);
    }
}

/// Starts the job's timer once per page. Builds without a node (`no-sync`)
/// run it only from the admin view's button.
pub fn start() {
    #[cfg(not(feature = "no-sync"))]
    {
        use std::sync::atomic::{AtomicBool, Ordering};
        static STARTED: AtomicBool = AtomicBool::new(false);
        if STARTED.swap(true, Ordering::SeqCst) {
            return;
        }
        crate::util::safe_spawn_local(async {
            loop {
                crate::util::sleep(std::time::Duration::from_millis(TICK_MS)).await;
                tick();
            }
        });
    }
}

#[cfg(not(feature = "no-sync"))]
fn tick() {
    use crate::components::app::freenet_api::freenet_synchronizer::SynchronizerStatus;
    use crate::components::app::SYNC_STATUS;
    let connected = SYNC_STATUS
        .try_peek()
        .is_ok_and(|s| matches!(*s, SynchronizerStatus::Connected));
    if !connected {
        return;
    }
    crate::util::defer(join_missing);
    let boards: Vec<VerifyingKey> = match ROOMS.try_peek() {
        Ok(rooms) => rooms
            .map
            .iter()
            .filter(|(vk, r)| {
                !crate::local_only::is_local_only(vk)
                    && !super::is_category_room(r)
                    && r.self_verifying_key().is_some_and(|me| {
                        me == **vk || crate::board_index::room_facts_deputy(r, &me)
                    })
            })
            .map(|(vk, _)| *vk)
            .collect(),
        Err(_) => return,
    };
    for board in boards {
        let restricted = crate::board_index::index_for(&board)
            .is_some_and(|ix| !ix.view.category_rooms.is_empty());
        if restricted {
            run_now(board);
        }
    }
}
