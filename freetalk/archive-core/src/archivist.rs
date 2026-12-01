//! The archivist: what an owner's or archivist's client writes into a
//! board's archives before River prunes the room (client side).
//!
//! A pure planner over the room's state and the archives this client holds;
//! the caller applies the returned deltas to its copies and pushes them. It
//! is idempotent: run again on the result, it plans nothing.
//!
//! - **When.** The room holds `trigger_percent` of `max_recent_messages` or
//!   more: every thread with a message among the oldest
//!   `count - keep_percent` messages is archived whole (River prunes oldest
//!   first, by `(time, id)`). `force` archives every thread now.
//! - **What.** A thread is a root post and everything whose parent chain
//!   reaches it: replies, edits, deletes, reactions, FreeTalk's records
//!   (the caller's [`Reader`] says what a message's parent is). Only
//!   messages no segment of the thread's archive lists yet. Categories are
//!   the board index's, and never archived.
//! - **Where.** The archive of the root's category (`None`: the board
//!   root; a category room's archive is its category's), in the newest
//!   segment while it has room under [`Limits`], else that segment is sealed
//!   and the next one used. A header per touched thread in the category
//!   index.
//! - **Purges.** Ids in `purged` that a segment holds get a tombstone; a
//!   purged root's header is marked removed.

use std::collections::{BTreeMap, BTreeSet};

use ed25519_dalek::{SigningKey, VerifyingKey};
use freetalk_index_core::{IndexRecord, Key, ModReason, ReasonCode, RecordId};
use river_core::room_state::member::{AuthorizedMember, MemberId};
use river_core::room_state::member_info::AuthorizedMemberInfo;
use river_core::room_state::message::{AuthorizedMessageV1, MessageId};
use river_core::room_state::privacy::SealedBytes;
use river_core::ChatRoomStateV1;

use crate::batch::{ArchiveBatch, BatchBody, Digest, Entry, ThreadHeader};
use crate::state::{ArchiveDelta, ArchiveState};
use crate::{digest_of, encode, ArchiveParamsV1, MAX_BATCH_ENTRIES};

/// An archive: its category and segment.
pub type Slot = (Option<MessageId>, u32);

/// When to archive and how full a segment may get.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Limits {
    pub trigger_percent: usize,
    pub keep_percent: usize,
    pub segment_messages: usize,
    pub segment_bytes: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            trigger_percent: 80,
            keep_percent: 60,
            // Below the contract's caps, so a segment never refuses a batch.
            segment_messages: 1500,
            segment_bytes: 1536 * 1024,
        }
    }
}

/// How the caller reads the room's messages: FreeTalk's content types and
/// private boards' decryption live in the UI.
pub trait Reader {
    /// The message `m` is filed under, answers or acts on (a reply's
    /// target, an action's target, a vote's poll); `None` at the top level.
    fn parent(&self, m: &AuthorizedMessageV1) -> Option<MessageId>;
    /// A category message (never archived).
    fn is_category(&self, m: &AuthorizedMessageV1) -> bool;
    /// Whether `m` belongs in an archive at all (River's join events don't).
    fn archivable(&self, m: &AuthorizedMessageV1) -> bool;
    /// A thread root's title, sealed as the room seals its messages.
    /// `previous`: the title the thread's header holds; return it unchanged
    /// when it still says the same (sealing is randomized, so a fresh seal
    /// would rewrite the header on every run).
    fn title(&self, root: &AuthorizedMessageV1, previous: Option<&SealedBytes>) -> SealedBytes;
    /// Whether `m` counts as a reply in a header.
    fn is_reply(&self, m: &AuthorizedMessageV1) -> bool;
}

/// One archivist's settings for one room.
pub struct Archivist<'a> {
    pub board_owner: VerifyingKey,
    /// The room's owner: the board owner, or a restricted category room's
    /// derived owner key.
    pub room_owner: VerifyingKey,
    /// A restricted category's room: every thread goes to this category's
    /// archive.
    pub fixed_category: Option<MessageId>,
    pub signer: &'a SigningKey,
    /// `None` when the signer is the board owner.
    pub grant: Option<RecordId>,
    /// Owner-signed index records every archive this writes to must carry:
    /// the grant, and a category room's `CategoryRoom` record.
    pub authority: Vec<IndexRecord>,
    /// Category ids the board knows (room and index).
    pub categories: BTreeSet<MessageId>,
    pub limits: Limits,
}

/// What to write.
#[derive(Clone, Default, Debug)]
pub struct Plan {
    pub writes: BTreeMap<Slot, ArchiveDelta>,
    /// Threads given new messages or a new header.
    pub threads: BTreeSet<MessageId>,
    pub messages: usize,
    pub tombstones: usize,
    /// Segments sealed.
    pub sealed: usize,
}

impl Plan {
    pub fn is_empty(&self) -> bool {
        self.writes.values().all(ArchiveDelta::is_empty)
    }
}

/// The thread `m` belongs to: its root and the root's category, or `None`
/// when its parent chain leaves what this client holds.
fn root_of<'m>(
    m: &'m AuthorizedMessageV1,
    all: &BTreeMap<MessageId, &'m AuthorizedMessageV1>,
    reader: &dyn Reader,
    categories: &BTreeSet<MessageId>,
) -> Option<(&'m AuthorizedMessageV1, Option<MessageId>)> {
    let mut cur = m;
    for _ in 0..256 {
        match reader.parent(cur) {
            None => return Some((cur, None)),
            Some(p)
                if categories.contains(&p)
                    || all.get(&p).is_some_and(|x| reader.is_category(x)) =>
            {
                return Some((cur, Some(p)))
            }
            Some(p) => cur = all.get(&p)?,
        }
    }
    None
}

impl Archivist<'_> {
    fn params(&self, slot: &Slot) -> ArchiveParamsV1 {
        ArchiveParamsV1::new(self.board_owner, slot.0.clone(), slot.1)
    }

    /// The member records `author`'s chain needs, from the room, else from
    /// the archives.
    fn chain(
        &self,
        author: MemberId,
        room: &BTreeMap<MemberId, &AuthorizedMember>,
        archives: &BTreeMap<Slot, ArchiveState>,
    ) -> Vec<AuthorizedMember> {
        let owner_id = MemberId::from(&self.room_owner);
        let mut out = Vec::new();
        let mut cur = author;
        while cur != owner_id && out.len() < 64 {
            let m = room
                .get(&cur)
                .map(|m| (*m).clone())
                .or_else(|| archives.values().find_map(|a| a.members.get(&cur).cloned()));
            let Some(m) = m else { break };
            cur = m.member.invited_by;
            out.push(m);
        }
        out
    }

    /// Plans this client's writes. `archives`: what it holds of every
    /// archive of the room's categories (absent: empty).
    pub fn plan(
        &self,
        room: &ChatRoomStateV1,
        archives: &BTreeMap<Slot, ArchiveState>,
        reader: &dyn Reader,
        purged: &BTreeSet<MessageId>,
        force: bool,
    ) -> Plan {
        let me = Key(self.signer.verifying_key());
        let empty = ArchiveState::default();
        let mut work: BTreeMap<Slot, ArchiveState> = archives.clone();
        let mut plan = Plan::default();
        let state_of = |work: &BTreeMap<Slot, ArchiveState>, s: &Slot| {
            work.get(s).cloned().unwrap_or_else(|| empty.clone())
        };
        // Every message this client holds, room and archives.
        let mut all: BTreeMap<MessageId, &AuthorizedMessageV1> = BTreeMap::new();
        for a in archives.values() {
            for (id, m) in &a.messages {
                all.insert(id.clone(), m);
            }
        }
        let room_msgs = &room.recent_messages.messages;
        for m in room_msgs {
            all.insert(m.id(), m);
        }
        // What is archived already, per category.
        let mut archived: BTreeMap<Option<MessageId>, BTreeSet<MessageId>> = BTreeMap::new();
        for ((cat, seg), a) in archives {
            if *seg == 0 {
                continue;
            }
            let set = archived.entry(cat.clone()).or_default();
            set.extend(a.listed());
            set.extend(a.view().tombstones);
        }
        // Threads of the room's messages.
        let mut threads: BTreeMap<MessageId, (Option<MessageId>, Vec<&AuthorizedMessageV1>)> =
            BTreeMap::new();
        let mut thread_of: BTreeMap<MessageId, MessageId> = BTreeMap::new();
        for m in room_msgs {
            if !reader.archivable(m) || reader.is_category(m) {
                continue;
            }
            let Some((root, cat)) = root_of(m, &all, reader, &self.categories) else {
                continue;
            };
            if !reader.archivable(root) || reader.is_category(root) {
                continue;
            }
            let cat = self.fixed_category.clone().or(cat);
            let e = threads.entry(root.id()).or_insert((cat, Vec::new()));
            e.1.push(m);
            thread_of.insert(m.id(), root.id());
        }
        // Which threads to archive now.
        let cap = room.configuration.configuration.max_recent_messages.max(1);
        let count = room_msgs.len();
        let mut selected: BTreeSet<MessageId> = BTreeSet::new();
        if force {
            selected.extend(threads.keys().cloned());
        } else if count * 100 >= cap * self.limits.trigger_percent {
            let mut order: Vec<&AuthorizedMessageV1> = room_msgs.iter().collect();
            order.sort_by_key(|m| m.order_key());
            let danger = count.saturating_sub(cap * self.limits.keep_percent / 100);
            for m in order.into_iter().take(danger) {
                if let Some(r) = thread_of.get(&m.id()) {
                    selected.insert(r.clone());
                }
            }
        }
        let members_by_id: BTreeMap<MemberId, &AuthorizedMember> = room
            .members
            .members
            .iter()
            .map(|m| (m.member.id(), m))
            .collect();
        // Per category: the messages to write, thread by thread.
        let mut todo: BTreeMap<Option<MessageId>, Vec<(MessageId, Vec<&AuthorizedMessageV1>)>> =
            BTreeMap::new();
        for root in &selected {
            let (cat, msgs) = &threads[root];
            let done = archived.get(cat);
            let mut new: Vec<&AuthorizedMessageV1> = msgs
                .iter()
                .copied()
                .filter(|m| {
                    let id = m.id();
                    !done.is_some_and(|d| d.contains(&id)) && !purged.contains(&id)
                })
                .collect();
            if new.is_empty() {
                continue;
            }
            new.sort_by_key(|m| m.order_key());
            todo.entry(cat.clone())
                .or_default()
                .push((root.clone(), new));
        }
        let mut touched: BTreeMap<MessageId, (Option<MessageId>, BTreeSet<u32>)> = BTreeMap::new();
        for (cat, mut list) in todo {
            // Oldest threads first, so segments follow the board's history.
            list.sort_by_key(|(_, msgs)| msgs[0].order_key());
            // The newest segment with batches, else 1.
            let mut seg = work
                .iter()
                .filter(|((c, s), a)| *c == cat && *s > 0 && !a.batches.is_empty())
                .map(|((_, s), _)| *s)
                .max()
                .unwrap_or(1);
            // A sealed segment is never written again.
            while let Some(next) = state_of(&work, &(cat.clone(), seg)).view().sealed {
                seg = next.max(seg + 1);
            }
            let mut pending: Vec<&AuthorizedMessageV1> = Vec::new();
            let flush = |work: &mut BTreeMap<Slot, ArchiveState>,
                         plan: &mut Plan,
                         seg: u32,
                         msgs: &mut Vec<&AuthorizedMessageV1>| {
                for chunk in msgs.chunks(MAX_BATCH_ENTRIES) {
                    let slot = (cat.clone(), seg);
                    let mut members: BTreeMap<MemberId, AuthorizedMember> = BTreeMap::new();
                    let mut infos: Vec<AuthorizedMemberInfo> = Vec::new();
                    let mut authors: BTreeSet<MemberId> = BTreeSet::new();
                    for m in chunk {
                        authors.insert(m.message.author);
                        for c in self.chain(m.message.author, &members_by_id, archives) {
                            members.insert(c.member.id(), c);
                        }
                    }
                    for a in &authors {
                        let info = room.member_info.canonical(*a).cloned().or_else(|| {
                            archives
                                .values()
                                .find_map(|x| x.member_info.get(a).cloned())
                        });
                        infos.extend(info);
                    }
                    let body = BatchBody::Messages {
                        messages: chunk
                            .iter()
                            .map(|m| {
                                let bytes = encode(*m);
                                (
                                    m.id(),
                                    Entry {
                                        digest: Digest::of_bytes(&bytes),
                                        len: bytes.len() as u32,
                                    },
                                )
                            })
                            .collect(),
                        members: members.iter().map(|(id, m)| (*id, digest_of(m))).collect(),
                    };
                    let delta = ArchiveDelta {
                        messages: chunk.iter().map(|m| (*m).clone()).collect(),
                        members: members.into_values().collect(),
                        member_info: infos,
                        ..Default::default()
                    };
                    plan.messages += chunk.len();
                    self.write(work, plan, &slot, body, delta, &me);
                }
                msgs.clear();
            };
            let (mut used_n, mut used_b) = {
                let v = state_of(&work, &(cat.clone(), seg)).view();
                (v.used_messages, v.used_bytes)
            };
            for (root, msgs) in list {
                for m in msgs {
                    let len = encode(m).len() as u64;
                    if used_n + 1 > self.limits.segment_messages
                        || used_b + len > self.limits.segment_bytes
                    {
                        if used_n == 0 {
                            continue; // one message larger than a segment: never archived
                        }
                        flush(&mut work, &mut plan, seg, &mut pending);
                        let slot = (cat.clone(), seg);
                        self.write(
                            &mut work,
                            &mut plan,
                            &slot,
                            BatchBody::Seal { next: seg + 1 },
                            ArchiveDelta::default(),
                            &me,
                        );
                        plan.sealed += 1;
                        seg += 1;
                        used_n = 0;
                        used_b = 0;
                    }
                    used_n += 1;
                    used_b += len;
                    pending.push(m);
                    touched
                        .entry(root.clone())
                        .or_insert_with(|| (cat.clone(), BTreeSet::new()))
                        .1
                        .insert(seg);
                }
            }
            flush(&mut work, &mut plan, seg, &mut pending);
        }
        // Tombstones, in every segment holding a purged message.
        let mut removed_roots: BTreeMap<MessageId, Option<MessageId>> = BTreeMap::new();
        let slots: Vec<Slot> = work.keys().cloned().collect();
        for slot in slots {
            if slot.1 == 0 {
                continue;
            }
            let a = &work[&slot];
            let v = a.view();
            let listed = a.listed();
            let hit: BTreeSet<MessageId> = purged
                .iter()
                .filter(|id| listed.contains(*id) && !v.tombstones.contains(*id))
                .cloned()
                .collect();
            if hit.is_empty() {
                continue;
            }
            for id in &hit {
                removed_roots.insert(id.clone(), slot.0.clone());
            }
            plan.tombstones += hit.len();
            for chunk in hit
                .into_iter()
                .collect::<Vec<_>>()
                .chunks(MAX_BATCH_ENTRIES)
            {
                self.write(
                    &mut work,
                    &mut plan,
                    &slot,
                    BatchBody::Tombstones {
                        messages: chunk.iter().cloned().collect(),
                        reason: ModReason::new(ReasonCode::Illegal, ""),
                    },
                    ArchiveDelta::default(),
                    &me,
                );
            }
        }
        // Headers.
        let mut by_cat: BTreeMap<Option<MessageId>, BTreeMap<MessageId, ThreadHeader>> =
            BTreeMap::new();
        let mut all_now: BTreeMap<MessageId, &AuthorizedMessageV1> = all.clone();
        for m in room_msgs {
            all_now.insert(m.id(), m);
        }
        for (root, (cat, segs)) in &touched {
            let index = state_of(&work, &(cat.clone(), 0)).view();
            let old = index.headers.get(root);
            let Some(root_msg) = all_now.get(root) else {
                continue;
            };
            let in_thread: Vec<&AuthorizedMessageV1> = all_now
                .values()
                .copied()
                .filter(|m| {
                    root_of(m, &all_now, reader, &self.categories)
                        .is_some_and(|(r, _)| r.id() == *root)
                })
                .collect();
            let mut segments = old.map(|h| h.segments.clone()).unwrap_or_default();
            segments.extend(segs.iter().copied());
            let h = ThreadHeader {
                version: old.map_or(0, |h| h.version + 1),
                title: reader.title(root_msg, old.map(|h| &h.title)),
                author: root_msg.message.author,
                created: root_msg.message.time.secs(),
                last_activity: in_thread
                    .iter()
                    .map(|m| m.message.time.secs())
                    .max()
                    .unwrap_or(0),
                replies: in_thread
                    .iter()
                    .filter(|m| m.id() != *root && reader.is_reply(m))
                    .count() as u32,
                segments,
                removed: purged.contains(root),
            };
            if old.is_some_and(|o| {
                ThreadHeader {
                    version: o.version,
                    ..h.clone()
                } == *o
            }) {
                continue;
            }
            plan.threads.insert(root.clone());
            by_cat
                .entry(cat.clone())
                .or_default()
                .insert(root.clone(), h);
        }
        for (root, cat) in &removed_roots {
            let index = state_of(&work, &(cat.clone(), 0)).view();
            if let Some(o) = index.headers.get(root).filter(|o| !o.removed) {
                let h = ThreadHeader {
                    version: o.version + 1,
                    title: SealedBytes::public(Vec::new()),
                    removed: true,
                    ..o.clone()
                };
                by_cat
                    .entry(cat.clone())
                    .or_default()
                    .insert(root.clone(), h);
            }
        }
        for (cat, headers) in by_cat {
            let list: Vec<(MessageId, ThreadHeader)> = headers.into_iter().collect();
            for chunk in list.chunks(MAX_BATCH_ENTRIES) {
                self.write(
                    &mut work,
                    &mut plan,
                    &(cat.clone(), 0),
                    BatchBody::Headers {
                        headers: chunk.iter().cloned().collect(),
                    },
                    ArchiveDelta::default(),
                    &me,
                );
            }
        }
        plan
    }

    /// Signs `body` on this signer's head in `slot`, adds it (and the
    /// authority records the archive lacks) to `delta`, applies it to the
    /// working copy, and adds the delta to the plan.
    fn write(
        &self,
        work: &mut BTreeMap<Slot, ArchiveState>,
        plan: &mut Plan,
        slot: &Slot,
        body: BatchBody,
        mut delta: ArchiveDelta,
        me: &Key,
    ) {
        let params = self.params(slot);
        let state = work.entry(slot.clone()).or_default();
        let Ok(batch) =
            ArchiveBatch::sign(&params, state.head_of(me), self.grant, body, self.signer)
        else {
            return;
        };
        delta.authority = self
            .authority
            .iter()
            .filter(|r| !state.authority.contains_key(&r.id()))
            .cloned()
            .collect();
        delta.batches.push(batch);
        if state.apply_delta(&params, &delta).is_err() {
            return;
        }
        let out = plan.writes.entry(slot.clone()).or_default();
        out.authority.extend(delta.authority);
        out.batches.extend(delta.batches);
        out.members.extend(delta.members);
        out.member_info.extend(delta.member_info);
        out.messages.extend(delta.messages);
    }
}
