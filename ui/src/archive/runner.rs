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
use ed25519_dalek::{SigningKey, VerifyingKey};
use freetalk_archive_core::archivist::{Archivist, Limits, Slot};
use freetalk_archive_core::{ArchiveDelta, ArchiveState};
use freetalk_index_core::{ArchiveHead, IndexBody, IndexRecord, Key, ModAction, RecordId};
use river_core::room_state::member::MemberId;
use river_core::room_state::message::MessageId;

use crate::board_index::BoardIndex;
use crate::room_data::RoomData;

/// How often a connected archivist runs.
pub const RUN_MS: f64 = 20_000.0;

/// What the last run did, per board, for the admin view.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RunStatus {
    pub last_run_ms: Option<f64>,
    pub threads: usize,
    pub messages: usize,
    pub tombstones: usize,
    pub sealed: usize,
    pub error: Option<String>,
}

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
    let me = sk.verifying_key();
    me == room.owner_vk || ix.is_some_and(|ix| ix.view.archivist_grant(&Key(me)).is_some())
}

/// One run's inputs, owned (read from `ROOMS` and the index, then
/// released).
pub struct Job {
    pub board: VerifyingKey,
    /// The board's room (`None`) and each restricted category's room
    /// (`Some(category)`) this client holds.
    pub rooms: Vec<(Option<MessageId>, RoomData)>,
    pub signer: SigningKey,
    pub grant: Option<RecordId>,
    /// Owner-signed index records the archives must carry, per room.
    pub authority: BTreeMap<Option<MessageId>, Vec<IndexRecord>>,
    pub categories: BTreeSet<MessageId>,
    pub purged: BTreeSet<MessageId>,
    pub banned: BTreeSet<MemberId>,
    pub force: bool,
    pub limits: Limits,
    /// The owner's client: archivist grants to write or revoke.
    pub index: Option<BoardIndex>,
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

/// The posts a purge notice names, by the owner or an admin.
pub fn purged_by_notices(ix: &BoardIndex) -> BTreeSet<MessageId> {
    ix.state
        .records()
        .values()
        .filter(|r| r.signer.0 == ix.owner || ix.view.admins.contains(&r.signer))
        .filter_map(|r| match &r.body {
            IndexBody::Moderate {
                action: ModAction::Notice { post, text, .. },
                ..
            } if !text.is_empty() => Some(post.clone()),
            _ => None,
        })
        .collect()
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
    let me = Key(signer.verifying_key());
    let grant = if me.0 == *board {
        None
    } else {
        ix.and_then(|ix| ix.view.archivist_grant(&me))
    };
    let grant_record = grant.and_then(|g| ix.and_then(|ix| ix.state.records().get(&g).cloned()));
    let mut authority: BTreeMap<Option<MessageId>, Vec<IndexRecord>> = BTreeMap::new();
    authority.insert(None, grant_record.clone().into_iter().collect());
    let mut held = vec![(None, room.clone())];
    let mut categories = super::room_categories(room);
    if let Some(ix) = ix {
        categories.extend(ix.view.categories.keys().cloned());
        for (cat, c) in &ix.view.category_rooms {
            if let Some(croom) = rooms.map.get(&c.room_owner.0) {
                if croom.is_awaiting_initial_sync() {
                    continue;
                }
                let mut auth: Vec<IndexRecord> = grant_record.clone().into_iter().collect();
                auth.extend(ix.state.records().get(&c.record).cloned());
                authority.insert(Some(cat.clone()), auth);
                held.push((Some(cat.clone()), croom.clone()));
            }
        }
    }
    let banned = room
        .room_state
        .bans
        .0
        .iter()
        .map(|b| b.ban.banned_user)
        .collect();
    Some(Job {
        board: *board,
        rooms: held,
        signer,
        grant,
        authority,
        categories,
        purged: ix.map(purged_by_notices).unwrap_or_default(),
        banned,
        force,
        limits: Limits::default(),
        index: ix.filter(|_| me.0 == *board).cloned(),
    })
}

/// Plans `job` against `states` (the board's archives this client holds)
/// and returns the writes per archive, with the run's status.
pub fn plan(
    job: &Job,
    states: &BTreeMap<Slot, ArchiveState>,
) -> (Vec<(Slot, ArchiveDelta)>, RunStatus) {
    let mut status = RunStatus {
        last_run_ms: Some(super::sync::now_ms()),
        ..Default::default()
    };
    let mut writes = Vec::new();
    let mut work = states.clone();
    // Archived posts by members the room bans are purged too.
    let mut purged = job.purged.clone();
    for s in states.values() {
        for (id, m) in &s.messages {
            if job.banned.contains(&m.message.author) {
                purged.insert(id.clone());
            }
        }
    }
    for (fixed, room) in &job.rooms {
        let reader = super::reader::RoomReader {
            secrets: &room.secrets,
            private: room.is_private(),
            current: room.get_secret(),
        };
        let a = Archivist {
            board_owner: job.board,
            room_owner: room.owner_vk,
            fixed_category: fixed.clone(),
            signer: &job.signer,
            grant: job.grant,
            authority: job.authority.get(fixed).cloned().unwrap_or_default(),
            categories: job.categories.clone(),
            limits: job.limits,
        };
        // A category room's archive is its category's alone; the board's
        // room never writes there.
        let mine: BTreeMap<Slot, ArchiveState> = work
            .iter()
            .filter(|((c, _), _)| match fixed {
                Some(f) => c.as_ref() == Some(f),
                None => true,
            })
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let p = a.plan(&room.room_state, &mine, &reader, &purged, job.force);
        status.threads += p.threads.len();
        status.messages += p.messages;
        status.tombstones += p.tombstones;
        status.sealed += p.sealed;
        for (slot, d) in p.writes {
            let params =
                super::protocol::params(&job.board, &slot, super::protocol::CURRENT_PROTOCOL);
            let _ = work
                .entry(slot.clone())
                .or_default()
                .apply_delta(&params, &d);
            writes.push((slot, d));
        }
    }
    (writes, status)
}

/// The owner's client: index records that bring the archivist grants in
/// step with the admins. `heads`: each key's batch chain heads per archive
/// this client holds (a revocation's frontier).
pub fn grant_records(
    ix: &BoardIndex,
    heads: &BTreeMap<Key, BTreeSet<ArchiveHead>>,
) -> Vec<IndexBody> {
    let mut out = Vec::new();
    for admin in &ix.view.admins {
        if ix.view.archivist_grant(admin).is_none() {
            out.push(IndexBody::ArchivistGrant { key: *admin });
        }
    }
    for (id, a) in &ix.view.archivists {
        if a.revoked.is_empty() && !ix.view.admins.contains(&a.key) && a.key != ix.view.owner {
            out.push(IndexBody::ArchivistRevoke {
                grant: *id,
                frontier: heads.get(&a.key).cloned().unwrap_or_default(),
            });
        }
    }
    out
}

/// Each signer's batch chain heads in `states`.
pub fn chain_heads(states: &BTreeMap<Slot, ArchiveState>) -> BTreeMap<Key, BTreeSet<ArchiveHead>> {
    let mut out: BTreeMap<Key, BTreeSet<ArchiveHead>> = BTreeMap::new();
    for ((cat, seg), s) in states {
        for (k, st) in s.view().archivists {
            for h in st.heads {
                out.entry(k).or_default().insert(ArchiveHead {
                    category: cat.clone(),
                    segment: *seg,
                    batch: h,
                });
            }
        }
    }
    out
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
    if let Some(ix) = &job.index {
        let bodies = grant_records(ix, &chain_heads(&states));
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
