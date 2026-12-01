//! FreeTalk phase 6: a board's archives in the app
//! (`docs/freetalk-archive.md`, `freetalk/archive-core`).
//!
//! - [`protocol`]: where each archive lives (category index = segment 0,
//!   segments 1 and up) and the committed archive WASM.
//! - [`sync`]: GETs, subscribes (indexes), merges and pushes archives, the
//!   answers routed here through `board_index`'s delivery functions.
//! - [`runner`]: the archivist on the owner's or a granted archivist's
//!   client: archives threads before River prunes them, tombstones purged
//!   posts, and on the owner's client grants and revokes archivists in the
//!   board index.
//! - Reading: [`augment`] adds the archived messages (the same signed River
//!   messages) to a copy of the room before `forum::board_view_merged`
//!   reads it, so edits, reactions, moderation and polls apply across both.
//!   Category indexes are fetched for every synced board; segments only for
//!   the categories being read ([`want`]), or everything on an archivist.
//! - [`example`]: the sample board's archives, local and never synced.

#[cfg(any(feature = "example-data", debug_assertions))]
pub mod example;
pub mod protocol;
pub mod reader;
pub mod runner;
pub mod sync;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex};

use dioxus::prelude::*;
use ed25519_dalek::VerifyingKey;
use freetalk_archive_core::archivist::Slot;
use freetalk_archive_core::{ArchiveState, ArchiveView, BatchId, Ignored, ThreadHeader};
use river_core::room_state::member::MemberId;
use river_core::room_state::message::MessageId;

use crate::room_data::RoomData;

/// Where an archive's copy came from.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SlotSource {
    Network {
        on_network: Option<bool>,
        /// Batches this client wrote that the network has not shown back.
        unconfirmed: usize,
        push_failures: u32,
    },
    /// Example data: built locally, never synced.
    Local,
}

/// One archive as the views read it.
#[derive(Clone, PartialEq, Debug)]
pub struct SlotView {
    pub state: ArchiveState,
    pub view: ArchiveView,
    /// Batches seen and not held, with why (a revoked archivist's, ...).
    pub ignored: BTreeMap<BatchId, Ignored>,
    pub source: SlotSource,
}

impl SlotView {
    pub fn new(
        state: ArchiveState,
        ignored: BTreeMap<BatchId, Ignored>,
        source: SlotSource,
    ) -> Self {
        let view = state.view();
        SlotView {
            state,
            view,
            ignored,
            source,
        }
    }
}

/// A board's archives.
#[derive(Clone, PartialEq, Debug)]
pub struct BoardArchives {
    pub owner: VerifyingKey,
    pub slots: BTreeMap<Slot, Arc<SlotView>>,
    pub revision: u64,
}

impl BoardArchives {
    /// The archived threads of `category` (winning headers), not removed.
    pub fn threads_in(&self, category: &Option<MessageId>) -> Vec<(MessageId, ThreadHeader)> {
        self.slots
            .get(&(category.clone(), 0))
            .map(|s| {
                s.view
                    .headers
                    .iter()
                    .filter(|(_, h)| !h.removed)
                    .map(|(id, h)| (id.clone(), h.clone()))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The category whose index lists thread root `root`.
    pub fn locate(&self, root: &MessageId) -> Option<Option<MessageId>> {
        self.slots
            .iter()
            .filter(|((_, seg), _)| *seg == 0)
            .find(|(_, s)| s.view.headers.contains_key(root))
            .map(|((c, _), _)| c.clone())
    }

    /// The category of the segment holding message `id`, if any.
    pub fn holder_of(&self, id: &MessageId) -> Option<Option<MessageId>> {
        self.slots
            .iter()
            .filter(|((_, seg), _)| *seg > 0)
            .find(|(_, s)| s.state.messages.contains_key(id) || s.view.tombstones.contains(id))
            .map(|((c, _), _)| c.clone())
    }

    /// Segments `category`'s index lists that this client does not hold.
    pub fn missing_segments(&self, category: &Option<MessageId>) -> usize {
        let Some(index) = self.slots.get(&(category.clone(), 0)) else {
            return 0;
        };
        let listed: BTreeSet<u32> = index
            .view
            .headers
            .values()
            .flat_map(|h| h.segments.iter().copied())
            .collect();
        listed
            .iter()
            .filter(|s| {
                self.slots
                    .get(&(category.clone(), **s))
                    .is_none_or(|v| v.state.is_empty())
            })
            .count()
    }
}

/// The synced boards' archives, as last published by [`sync`]. Written only
/// from `defer`.
pub static ARCHIVES: GlobalSignal<HashMap<VerifyingKey, Arc<BoardArchives>>> =
    Global::new(HashMap::new);

/// Example data's archives, set before the board enters `ROOMS`.
static LOCAL: Mutex<Vec<Arc<BoardArchives>>> = Mutex::new(Vec::new());

/// Bumped when a local archive changes (the sample board's Archive now).
pub static LOCAL_REVISION: GlobalSignal<u64> = Global::new(|| 0);

pub fn set_local(owner: VerifyingKey, slots: BTreeMap<Slot, Arc<SlotView>>) {
    let mut local = LOCAL.lock().unwrap_or_else(|e| e.into_inner());
    let revision = local
        .iter()
        .find(|b| b.owner == owner)
        .map_or(0, |b| b.revision + 1);
    local.retain(|b| b.owner != owner);
    local.push(Arc::new(BoardArchives {
        owner,
        slots,
        revision,
    }));
}

pub fn local_archives(owner: &VerifyingKey) -> Option<Arc<BoardArchives>> {
    LOCAL
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find(|b| b.owner == *owner)
        .cloned()
}

/// `owner`'s archives for a render: the local ones, else the synced ones. A
/// contended read nudges a re-render and reads as none this time.
pub fn archives_for(owner: &VerifyingKey) -> Option<Arc<BoardArchives>> {
    if LOCAL_REVISION.try_read().is_err() {
        crate::util::signal_guard::schedule_nudge();
    }
    if let Some(a) = local_archives(owner) {
        return Some(a);
    }
    match ARCHIVES.try_read() {
        Ok(map) => map.get(owner).cloned(),
        Err(_) => {
            crate::util::signal_guard::schedule_nudge();
            None
        }
    }
}

/// Categories whose segments a reader wants (the category or a thread in it
/// is open). Not a signal: [`sync`] reads it on its timer.
static WANTED: Mutex<BTreeSet<([u8; 32], Option<MessageId>)>> = Mutex::new(BTreeSet::new());

/// Asks for `category`'s segments on `board` (lazily, when a reader opens it).
pub fn want(board: &VerifyingKey, category: Option<MessageId>) {
    WANTED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert((board.to_bytes(), category));
}

/// The category ids a board's room holds (content type 5, sealed or not).
pub fn room_categories(room: &RoomData) -> BTreeSet<MessageId> {
    room.room_state
        .recent_messages
        .messages
        .iter()
        .filter(|m| {
            m.message.content.content_type()
                == river_core::room_state::content::CONTENT_TYPE_CATEGORY
        })
        .map(|m| m.id())
        .collect()
}

/// The archives the sync job should track: each synced board's category
/// indexes (its room's and its index's categories, and the board root);
/// the segments their headers list for categories a reader wants, or for
/// every category where this client archives; and every archive an
/// archivist already writes to.
#[cfg_attr(feature = "no-sync", allow(dead_code))]
pub(crate) fn wanted_slots(
    rooms: &crate::room_data::Rooms,
    tracked: &BTreeMap<([u8; 32], Slot), sync::SlotTrack>,
) -> BTreeSet<([u8; 32], Slot)> {
    let wanted = WANTED.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let mut out = BTreeSet::new();
    for (owner, room) in rooms.map.iter() {
        if crate::local_only::is_local_only(owner)
            || local_archives(owner).is_some()
            || crate::board_index::local_index(owner).is_some()
            || crate::category_rooms::is_category_room(room)
        {
            continue;
        }
        let ob = owner.to_bytes();
        let ix = crate::board_index::sync::snapshot_of(owner);
        let mut cats: BTreeSet<Option<MessageId>> =
            room_categories(room).into_iter().map(Some).collect();
        if let Some(ix) = &ix {
            cats.extend(ix.view.categories.keys().cloned().map(Some));
        }
        cats.insert(None);
        let archivist = runner::may_archive(room, ix.as_ref());
        for c in &cats {
            out.insert((ob, (c.clone(), 0)));
            let read = archivist || wanted.contains(&(ob, c.clone()));
            if !read {
                continue;
            }
            if let Some(t) = tracked.get(&(ob, (c.clone(), 0))) {
                for h in t.state.view().headers.values() {
                    for s in &h.segments {
                        out.insert((ob, (c.clone(), *s)));
                    }
                }
            }
            if archivist {
                // Follow the seals from segment 1 to the newest.
                let mut s = 1;
                loop {
                    out.insert((ob, (c.clone(), s)));
                    match tracked
                        .get(&(ob, (c.clone(), s)))
                        .and_then(|t| t.state.view().sealed)
                    {
                        Some(next) if next > s && next < s + 1000 => s = next,
                        _ => break,
                    }
                }
            }
        }
        // Whatever this client already writes to stays tracked.
        for ((o, slot), t) in tracked {
            if *o == ob && (archivist || t.unconfirmed() > 0) && !t.state.is_empty() {
                out.insert((ob, slot.clone()));
            }
        }
    }
    out
}

/// Which archives belong to which room: the board's room reads every
/// category's archive but the restricted ones', which their category rooms
/// read.
pub fn slots_for_room(
    archives: &BoardArchives,
    restricted: &BTreeSet<MessageId>,
    category_room_of: Option<&MessageId>,
) -> Vec<Arc<SlotView>> {
    archives
        .slots
        .iter()
        .filter(|((c, seg), _)| {
            *seg > 0
                && match category_room_of {
                    Some(cat) => c.as_ref() == Some(cat),
                    None => c.as_ref().is_none_or(|c| !restricted.contains(c)),
                }
        })
        .map(|(_, s)| s.clone())
        .collect()
}

thread_local! {
    /// The last augmented copy per room, by a fingerprint of the room and
    /// the archives: `board_view` runs on every render.
    static AUGMENTED: std::cell::RefCell<HashMap<VerifyingKey, (u64, Arc<(RoomData, HashSet<MessageId>)>)>> =
        std::cell::RefCell::new(HashMap::new());
}

fn fingerprint(room: &RoomData, slots: &[Arc<SlotView>]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    let st = &room.room_state;
    st.recent_messages.messages.len().hash(&mut h);
    for m in &st.recent_messages.messages {
        m.id().0 .0.hash(&mut h);
    }
    st.members.members.len().hash(&mut h);
    st.member_info.member_info.len().hash(&mut h);
    st.bans.0.len().hash(&mut h);
    let mut versions: Vec<&u32> = room.secrets.keys().collect();
    versions.sort();
    versions.hash(&mut h);
    room.self_member_id().map(|i| i.0 .0).hash(&mut h);
    for s in slots {
        s.state.messages.len().hash(&mut h);
        for id in s.state.messages.keys() {
            id.0 .0.hash(&mut h);
        }
        s.view.tombstones.len().hash(&mut h);
    }
    h.finish()
}

/// `room` with the archived messages of `slots` it no longer holds, their
/// members and member infos, and River's actions rebuilt over both; plus
/// the ids that came from the archive. Messages by members the room bans
/// are left out (River removed them from the room; the archivist
/// tombstones them), and so are tombstoned ones. `None` when the archives
/// add nothing.
pub fn augment(
    room: &RoomData,
    slots: &[Arc<SlotView>],
) -> Option<Arc<(RoomData, HashSet<MessageId>)>> {
    if slots.iter().all(|s| s.state.messages.is_empty()) {
        return None;
    }
    let key = fingerprint(room, slots);
    if let Some(hit) = AUGMENTED.with(|a| {
        a.borrow()
            .get(&room.owner_vk)
            .filter(|(k, _)| *k == key)
            .map(|(_, v)| v.clone())
    }) {
        return Some(hit);
    }
    let mut r = room.clone();
    let st = &mut r.room_state;
    let held: HashSet<MessageId> = st.recent_messages.messages.iter().map(|m| m.id()).collect();
    let banned: HashSet<MemberId> = st.bans.0.iter().map(|b| b.ban.banned_user).collect();
    let tombstoned: HashSet<MessageId> = slots
        .iter()
        .flat_map(|s| s.view.tombstones.iter().cloned())
        .collect();
    let self_id = room.self_member_id();
    let mut added = HashSet::new();
    let mut members: HashSet<MemberId> = st.members.members.iter().map(|m| m.member.id()).collect();
    let mut infos: HashSet<MemberId> = st
        .member_info
        .member_info
        .iter()
        .map(|i| i.member_info.member_id)
        .collect();
    for s in slots {
        for (id, m) in &s.state.messages {
            if held.contains(id)
                || added.contains(id)
                || tombstoned.contains(id)
                || banned.contains(&m.message.author)
            {
                continue;
            }
            added.insert(id.clone());
            st.recent_messages.messages.push(m.clone());
        }
        for (id, m) in &s.state.members {
            if Some(*id) != self_id && members.insert(*id) {
                st.members.members.push(m.clone());
            }
        }
        for (id, i) in &s.state.member_info {
            if infos.insert(*id) {
                st.member_info.member_info.push(i.clone());
            }
        }
    }
    if added.is_empty() {
        return None;
    }
    st.recent_messages.messages.sort_by_key(|m| m.order_key());
    if r.is_private() {
        r.rebuild_private_actions_state();
    } else {
        r.room_state.recent_messages.rebuild_actions_state();
    }
    let out = Arc::new((r, added));
    AUGMENTED.with(|a| a.borrow_mut().insert(room.owner_vk, (key, out.clone())));
    Some(out)
}

#[cfg(all(test, debug_assertions))]
mod tests;
