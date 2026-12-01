//! The archivist in this client (phase 6), and its status for the admin
//! view.
//!
//! On a connected client, for every board it owns or holds an archivist
//! grant for, every [`RUN_MS`] (or at once after Archive now): the
//! planner (`freetalk_archive_core::archivist`) over the board's room and
//! each restricted category's room this client holds, against the archives
//! it tracks; the writes go into the tracked archives, which push them. A
//! purged post (a purge notice in the board index, or a post by a member the
//! room bans) is tombstoned where an archive holds it.
//!
//! The owner's client also keeps the index's archivist grants in step with
//! the board's admins: an admin without a standing grant gets one, and a
//! grant whose key is no longer an admin is revoked with the heads of its
//! batch chains this client holds as the frontier.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Mutex;

use dioxus::prelude::*;
use ed25519_dalek::VerifyingKey;
use freetalk_archive_core::archivist::Slot;
use freetalk_archive_core::{ArchiveDelta, ArchiveState};
use freetalk_index_core::{ArchiveHead, IndexBody, Key};

use crate::board_index::BoardIndex;
use crate::room_data::RoomData;

// The job and its planning are shared with riverctl's headless archivist
// (`freetalk-client`); this module feeds them from the app's signals.
pub use freetalk_client::job::{chain_heads, Job, RunStatus};

/// How often a connected archivist runs.
pub const RUN_MS: f64 = 20_000.0;

/// Written only from `defer`.
pub static ARCHIVE_STATUS: GlobalSignal<HashMap<VerifyingKey, RunStatus>> =
    Global::new(HashMap::new);

static LAST_RUN: Mutex<BTreeMap<[u8; 32], f64>> = Mutex::new(BTreeMap::new());
static FORCE: Mutex<BTreeSet<[u8; 32]>> = Mutex::new(BTreeSet::new());

/// Whether this client archives `room`'s board: the owner, or a key with a
/// standing archivist grant, holding its signing key.
pub fn may_archive(room: &RoomData, ix: Option<&BoardIndex>) -> bool {
    let Some(sk) = room.self_sk.as_ref() else {
        return false;
    };
    freetalk_client::job::may_archive(&sk.verifying_key(), &room.owner_vk, ix.map(|i| &i.view))
}

/// A room as the shared planner reads it.
fn input(room: &RoomData) -> freetalk_client::job::RoomInput {
    freetalk_client::job::RoomInput {
        owner_vk: room.owner_vk,
        state: room.room_state.clone(),
        secrets: room.secrets.clone(),
        current_version: room.get_secret().map(|(_, v)| v),
    }
}

/// Archive `board` now (the admin view's Archive now): every thread, at the
/// next tick, or at once on a local example board.
pub fn archive_now(board: VerifyingKey) {
    if super::local_archives(&board).is_some() {
        crate::util::defer(move || run_local(board));
        return;
    }
    FORCE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(board.to_bytes());
    LAST_RUN
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&board.to_bytes());
}

/// Builds a job for `board` from the rooms and its index.
pub fn job_for(
    rooms: &crate::room_data::Rooms,
    board: &VerifyingKey,
    ix: Option<&BoardIndex>,
    force: bool,
) -> Option<Job> {
    let room = rooms.map.get(board)?;
    if !may_archive(room, ix) || room.is_awaiting_initial_sync() {
        return None;
    }
    let signer = room.self_sk.clone()?;
    let category_room = |owner: &VerifyingKey| {
        rooms
            .map
            .get(owner)
            .filter(|r| !r.is_awaiting_initial_sync())
            .map(input)
    };
    Some(freetalk_client::job::build_job(
        *board,
        signer,
        input(room),
        &category_room,
        ix.map(|ix| (&ix.state, &ix.view)),
        force,
    ))
}

/// Plans `job` against `states` (the board's archives this client holds)
/// and returns the writes per archive, with the run's status.
pub fn plan(
    job: &Job,
    states: &BTreeMap<Slot, ArchiveState>,
) -> (Vec<(Slot, ArchiveDelta)>, RunStatus) {
    freetalk_client::job::plan(job, states, super::sync::now_ms())
}

/// The owner's client: index records that bring the archivist grants in
/// step with the admins. `heads`: each key's batch chain heads per archive
/// this client holds (a revocation's frontier).
pub fn grant_records(
    ix: &BoardIndex,
    heads: &BTreeMap<Key, BTreeSet<ArchiveHead>>,
) -> Vec<IndexBody> {
    freetalk_client::job::grant_records(&ix.view, heads)
}

fn publish_status(board: VerifyingKey, status: RunStatus) {
    crate::util::defer(move || {
        ARCHIVE_STATUS.write().insert(board, status);
    });
}

/// The jobs due now (read outside every signal but `ROOMS`'s peek).
#[cfg_attr(feature = "no-sync", allow(dead_code))]
pub fn jobs(rooms: &crate::room_data::Rooms) -> Vec<Job> {
    let now = super::sync::now_ms();
    let mut out = Vec::new();
    for (owner, room) in rooms.map.iter() {
        if crate::local_only::is_local_only(owner)
            || super::local_archives(owner).is_some()
            || crate::category_rooms::is_category_room(room)
        {
            continue;
        }
        let force = FORCE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(&owner.to_bytes());
        let due = LAST_RUN
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&owner.to_bytes())
            .is_none_or(|at| now - at >= RUN_MS);
        if !due && !force {
            continue;
        }
        let ix = crate::board_index::sync::snapshot_of(owner);
        if let Some(job) = job_for(rooms, owner, ix.as_ref(), force) {
            out.push(job);
        }
    }
    out
}

/// Runs `job` against the tracked archives. Returns whether it wrote.
#[cfg_attr(feature = "no-sync", allow(dead_code))]
pub(crate) fn run(
    job: &Job,
    tracked: &mut BTreeMap<([u8; 32], Slot), super::sync::SlotTrack>,
    _local: bool,
) -> bool {
    let ob = job.board.to_bytes();
    // Wait until every archive this job may write to has answered, so it
    // never writes what the network already holds.
    if tracked
        .iter()
        .any(|((o, _), t)| *o == ob && t.on_network.is_none())
    {
        return false;
    }
    let states: BTreeMap<Slot, ArchiveState> = tracked
        .iter()
        .filter(|((o, _), _)| *o == ob)
        .map(|((_, s), t)| (s.clone(), t.state.clone()))
        .collect();
    LAST_RUN
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(ob, super::sync::now_ms());
    FORCE.lock().unwrap_or_else(|e| e.into_inner()).remove(&ob);
    let (writes, status) = plan(job, &states);
    let mut changed = false;
    for (slot, d) in writes {
        let t = tracked
            .entry((ob, slot.clone()))
            .or_insert_with(|| super::sync::SlotTrack::new(job.board, slot.clone()));
        // A slot first seen here: nothing on the network yet.
        if t.on_network.is_none() {
            t.on_network = Some(false);
        }
        changed |= t.write(&d);
    }
    // The owner's grants follow the admins.
    if let Some(view) = &job.owner_view {
        let bodies = freetalk_client::job::grant_records(view, &chain_heads(&states));
        let sk = job.signer.clone();
        let board = job.board;
        if !bodies.is_empty() {
            crate::util::defer(move || {
                for b in bodies {
                    if let Err(e) = crate::board_index::write_now(&board, b, &sk) {
                        dioxus::logger::tracing::warn!("archivist grant not written: {e}");
                    }
                }
            });
        }
    }
    publish_status(job.board, status);
    changed
}

/// Archive now on a local example board: plans against its local archives
/// and replaces them. Must run inside `defer`.
fn run_local(board: VerifyingKey) {
    use crate::components::app::ROOMS;
    let Some(local) = super::local_archives(&board) else {
        return;
    };
    let ix = crate::board_index::local_index(&board);
    let job = {
        let rooms = ROOMS.peek();
        job_for(&rooms, &board, ix.as_deref(), true)
    };
    let Some(job) = job else {
        return;
    };
    let states: BTreeMap<Slot, ArchiveState> = local
        .slots
        .iter()
        .map(|(s, v)| (s.clone(), v.state.clone()))
        .collect();
    let (writes, status) = plan(&job, &states);
    let mut slots = local.slots.clone();
    for (slot, d) in writes {
        let params = super::protocol::params(&board, &slot, super::protocol::CURRENT_PROTOCOL);
        let prev = slots.get(&slot).map(|s| (**s).clone());
        let (mut state, mut ignored) = prev.map(|s| (s.state, s.ignored)).unwrap_or_default();
        if let Ok(ig) = state.apply_delta(&params, &d) {
            ignored.extend(ig);
        }
        slots.insert(
            slot,
            std::sync::Arc::new(super::SlotView::new(
                state,
                ignored,
                super::SlotSource::Local,
            )),
        );
    }
    super::set_local(board, slots);
    ARCHIVE_STATUS.write().insert(board, status);
    *super::LOCAL_REVISION.write() += 1;
}
