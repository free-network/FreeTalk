//! An archive's state, and how states merge.
//!
//! # What is held
//!
//! The state holds five sets: owner-signed board index records (archivist
//! grants and revocations, and the `CategoryRoom` records that name a
//! restricted category's room owner), archivist batches, member records,
//! member infos and River messages. Arrival only adds candidates; one
//! normalization ([`ArchiveState::normalize`]) then decides what is held,
//! from the candidate set alone:
//!
//! 1. **Authority.** Index records signed by the board owner whose kind an
//!    archive reads. Anyone else's are skipped.
//! 2. **Batches.** A batch is *authorized* when its signer is the board
//!    owner without a grant, or holds the held, owner-signed
//!    `ArchivistGrant` the batch names. It *chains* when its `prev` is an
//!    authorized batch by the same signer (or `None`); a batch whose `prev`
//!    is missing waits (is not held) until it arrives with it. If an owner
//!    revocation of its grant is held, the batch counts only when it is at
//!    or below one of the revocations' frontier heads for this archive. The
//!    rest are admitted greedily in `(chain depth, id)` order while the caps
//!    allow ([`crate::MAX_BATCHES`], segment message and byte caps, header
//!    and tombstone caps), and only after their `prev`.
//! 3. **Members.** A member record is held when an admitted message batch
//!    lists its id and digest (of several, the lowest digest), so nobody can
//!    displace a member the archivist saw.
//! 4. **Messages.** A message is held when an admitted batch lists its id
//!    with its digest and length, no admitted tombstone names it, its
//!    `room_owner` is the board owner or a held `CategoryRoom` owner of this
//!    category, and its signature verifies against its author's key: the
//!    room owner's, or a held member whose invite chain verifies back to
//!    that room owner. Then only the members on held messages' chains stay.
//! 5. **Member infos.** For held members and room owners, the record with
//!    the highest `(version, signature digest)` that the member's or the
//!    room owner's key verifies.
//!
//! Every step reads only the candidate set, so merge is commutative,
//! associative and idempotent, and peers that saw records in different
//! orders hold the same state. A record is an `Err` only for what it decides
//! alone: a malformed or badly signed batch or owner record, or an
//! undecodable state. Everything else is skipped and reported
//! ([`Ignored`]).

use std::collections::{BTreeMap, BTreeSet};

use ed25519_dalek::VerifyingKey;
use freetalk_index_core::{IndexBody, IndexRecord, Key, RecordId};
use river_core::room_state::member::{AuthorizedMember, MemberId};
use river_core::room_state::member_info::AuthorizedMemberInfo;
use river_core::room_state::message::{AuthorizedMessageV1, MessageId};
use serde::{Deserialize, Serialize};

use crate::batch::{ArchiveBatch, BatchBody, BatchId, Digest, Entry, ThreadHeader};
use crate::{
    digest_of, ArchiveError, ArchiveParamsV1, MAX_AUTHORITY, MAX_BATCHES, MAX_DELTA_MESSAGES,
    MAX_HEADERS, MAX_MEMBERS, MAX_SEGMENT_BYTES, MAX_SEGMENT_MESSAGES, MAX_TOMBSTONES,
};

/// An archive's state. Encoded with every map in key order, so a state has
/// one encoding; `validate` requires it.
#[derive(Clone, Default, PartialEq, Debug, Serialize, Deserialize)]
pub struct ArchiveState {
    pub authority: BTreeMap<RecordId, IndexRecord>,
    pub batches: BTreeMap<BatchId, ArchiveBatch>,
    pub members: BTreeMap<MemberId, AuthorizedMember>,
    pub member_info: BTreeMap<MemberId, AuthorizedMemberInfo>,
    pub messages: BTreeMap<MessageId, AuthorizedMessageV1>,
}

/// What a peer holds, for `delta`. Ids for the sets, the rank for member
/// infos (`merge-laws.md`: a ranked record carries its digest).
#[derive(Clone, Default, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct ArchiveSummary {
    pub authority: BTreeSet<RecordId>,
    pub batches: BTreeSet<BatchId>,
    pub members: BTreeSet<MemberId>,
    pub member_info: BTreeMap<MemberId, (u32, Digest)>,
    pub messages: BTreeSet<MessageId>,
}

/// Records a peer lacks.
#[derive(Clone, Default, PartialEq, Debug, Serialize, Deserialize)]
pub struct ArchiveDelta {
    pub authority: Vec<IndexRecord>,
    pub batches: Vec<ArchiveBatch>,
    pub members: Vec<AuthorizedMember>,
    pub member_info: Vec<AuthorizedMemberInfo>,
    pub messages: Vec<AuthorizedMessageV1>,
}

impl ArchiveDelta {
    pub fn is_empty(&self) -> bool {
        self.authority.is_empty()
            && self.batches.is_empty()
            && self.members.is_empty()
            && self.member_info.is_empty()
            && self.messages.is_empty()
    }
}

/// Why a candidate is not held. Kept for the UI (the admin view lists
/// ignored batches), never stored.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Ignored {
    /// Not the owner, and no held owner grant for this signer.
    NotAuthorized,
    /// Its grant is revoked and it is not at or below the frontier.
    Revoked,
    /// Its `prev` has not arrived (or is not admitted).
    Waiting,
    /// Over a cap.
    OverCap,
}

/// What one archivist wrote here.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct ArchivistStats {
    pub batches: usize,
    /// Its chain heads (several if its chain forked).
    pub heads: BTreeSet<BatchId>,
}

/// What a reader needs from an archive.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct ArchiveView {
    /// Category index: the winning header per thread root.
    pub headers: BTreeMap<MessageId, ThreadHeader>,
    /// Segments: ids whose bodies a tombstone dropped.
    pub tombstones: BTreeSet<MessageId>,
    /// Segments: the next segment a seal names (the highest).
    pub sealed: Option<u32>,
    /// Message bytes and count the admitted batches use.
    pub used_messages: usize,
    pub used_bytes: u64,
    pub archivists: BTreeMap<Key, ArchivistStats>,
}

/// Candidates of one normalization.
#[derive(Default)]
struct Candidates {
    authority: BTreeMap<RecordId, IndexRecord>,
    batches: BTreeMap<BatchId, ArchiveBatch>,
    members: BTreeMap<MemberId, BTreeMap<Digest, AuthorizedMember>>,
    member_info: BTreeMap<MemberId, Vec<AuthorizedMemberInfo>>,
    messages: BTreeMap<MessageId, BTreeMap<Digest, AuthorizedMessageV1>>,
}

impl Candidates {
    fn of(s: &ArchiveState) -> Self {
        let mut c = Candidates {
            authority: s.authority.clone(),
            batches: s.batches.clone(),
            ..Default::default()
        };
        for m in s.members.values() {
            c.add_member(m.clone());
        }
        for i in s.member_info.values() {
            c.member_info
                .entry(i.member_info.member_id)
                .or_default()
                .push(i.clone());
        }
        for m in s.messages.values() {
            c.add_message(m.clone());
        }
        c
    }

    fn add_member(&mut self, m: AuthorizedMember) {
        self.members
            .entry(m.member.id())
            .or_default()
            .insert(digest_of(&m), m);
    }

    fn add_message(&mut self, m: AuthorizedMessageV1) {
        self.messages
            .entry(m.id())
            .or_default()
            .insert(digest_of(&m), m);
    }
}

/// Whether an archive reads index record `r` (signer and kind).
fn wanted_authority(params: &ArchiveParamsV1, r: &IndexRecord) -> bool {
    r.signer.0 == params.board_owner
        && match &r.body {
            IndexBody::ArchivistGrant { .. } | IndexBody::ArchivistRevoke { .. } => true,
            IndexBody::CategoryRoom { category, .. } => Some(category) == params.category.as_ref(),
            _ => false,
        }
}

fn sig_digest(info: &AuthorizedMemberInfo) -> Digest {
    Digest::of_bytes(&info.signature.to_bytes())
}

impl ArchiveState {
    pub fn encode(&self) -> Vec<u8> {
        crate::encode(self)
    }

    pub fn is_empty(&self) -> bool {
        self.authority.is_empty()
            && self.batches.is_empty()
            && self.members.is_empty()
            && self.member_info.is_empty()
            && self.messages.is_empty()
    }

    /// Checks every record that decides alone and normalizes.
    pub fn from_delta(
        params: &ArchiveParamsV1,
        delta: &ArchiveDelta,
    ) -> Result<(Self, BTreeMap<BatchId, Ignored>), ArchiveError> {
        let mut s = ArchiveState::default();
        let ignored = s.add(params, delta, false)?;
        Ok((s, ignored))
    }

    /// Decodes a whole state and requires it canonical: every record valid,
    /// nothing normalization drops, within the work bounds, and encoded as
    /// `encode` would. Every signature is checked.
    pub fn validate(params: &ArchiveParamsV1, bytes: &[u8]) -> Result<Self, ArchiveError> {
        let s: ArchiveState =
            ciborium::de::from_reader(bytes).map_err(|e| ArchiveError::Decode(e.to_string()))?;
        s.within_bounds()?;
        for r in s.authority.values() {
            if !wanted_authority(params, r) {
                return Err(ArchiveError::NotCanonical(
                    "holds an index record an archive does not read".into(),
                ));
            }
            r.check(&params.board_owner)
                .map_err(|e| ArchiveError::BadSignature(e.to_string()))?;
        }
        for b in s.batches.values() {
            b.check(params)?;
        }
        let (normal, _) = Self::normalize(params, Candidates::of(&s), &ArchiveState::default());
        if normal != s {
            return Err(ArchiveError::NotCanonical(
                "holds records normalization drops".into(),
            ));
        }
        if s.encode() != bytes {
            return Err(ArchiveError::NotCanonical("not canonically encoded".into()));
        }
        Ok(s)
    }

    fn within_bounds(&self) -> Result<(), ArchiveError> {
        let over = |what: &str, n: usize, max: usize| {
            if n > max {
                Err(ArchiveError::WorkBound(format!(
                    "{n} {what}, at most {max}"
                )))
            } else {
                Ok(())
            }
        };
        over("authority records", self.authority.len(), MAX_AUTHORITY)?;
        over("batches", self.batches.len(), MAX_BATCHES * 2)?;
        over("members", self.members.len(), MAX_MEMBERS)?;
        over("member infos", self.member_info.len(), MAX_MEMBERS)?;
        over("messages", self.messages.len(), MAX_SEGMENT_MESSAGES)
    }

    /// Whole-state merge.
    pub fn merge(
        &mut self,
        params: &ArchiveParamsV1,
        other: &ArchiveState,
    ) -> Result<BTreeMap<BatchId, Ignored>, ArchiveError> {
        other.within_bounds()?;
        self.add(params, &other.as_delta(), true)
    }

    pub fn apply_delta(
        &mut self,
        params: &ArchiveParamsV1,
        delta: &ArchiveDelta,
    ) -> Result<BTreeMap<BatchId, Ignored>, ArchiveError> {
        if delta.messages.len() > MAX_DELTA_MESSAGES.max(MAX_SEGMENT_MESSAGES)
            || delta.batches.len() > MAX_BATCHES * 2
            || delta.members.len() > MAX_MEMBERS
            || delta.member_info.len() > MAX_MEMBERS
            || delta.authority.len() > MAX_AUTHORITY
        {
            return Err(ArchiveError::WorkBound("delta too large".into()));
        }
        self.add(params, delta, true)
    }

    /// Everything this state holds, as a delta.
    pub fn as_delta(&self) -> ArchiveDelta {
        ArchiveDelta {
            authority: self.authority.values().cloned().collect(),
            batches: self.batches.values().cloned().collect(),
            members: self.members.values().cloned().collect(),
            member_info: self.member_info.values().cloned().collect(),
            messages: self.messages.values().cloned().collect(),
        }
    }

    /// Adds `delta`'s records as candidates and normalizes. `trust_held`:
    /// what this state already holds was verified (it is a held state), so
    /// only new records' signatures are checked.
    fn add(
        &mut self,
        params: &ArchiveParamsV1,
        delta: &ArchiveDelta,
        trust_held: bool,
    ) -> Result<BTreeMap<BatchId, Ignored>, ArchiveError> {
        let mut c = Candidates::of(self);
        for r in &delta.authority {
            let id = r.id();
            if c.authority.contains_key(&id) {
                continue;
            }
            if r.signer.0 != params.board_owner {
                continue; // validly signed or not, an archive reads only the owner's
            }
            r.check(&params.board_owner)
                .map_err(|e| ArchiveError::BadSignature(e.to_string()))?;
            if wanted_authority(params, r) {
                c.authority.insert(id, r.clone());
            }
        }
        if c.authority.len() > MAX_AUTHORITY {
            return Err(ArchiveError::WorkBound("too many authority records".into()));
        }
        for b in &delta.batches {
            let id = b.id();
            if c.batches.contains_key(&id) {
                continue;
            }
            b.check(params)?;
            c.batches.insert(id, b.clone());
        }
        for m in &delta.members {
            c.add_member(m.clone());
        }
        for i in &delta.member_info {
            c.member_info
                .entry(i.member_info.member_id)
                .or_default()
                .push(i.clone());
        }
        for m in &delta.messages {
            c.add_message(m.clone());
        }
        let empty = ArchiveState::default();
        let trusted = if trust_held { &*self } else { &empty };
        let (next, ignored) = Self::normalize(params, c, trusted);
        *self = next;
        Ok(ignored)
    }

    /// The module's rule. `trusted`: records held before (their
    /// signatures were checked), compared by value.
    fn normalize(
        params: &ArchiveParamsV1,
        c: Candidates,
        trusted: &ArchiveState,
    ) -> (ArchiveState, BTreeMap<BatchId, Ignored>) {
        let mut ignored = BTreeMap::new();
        // 1. Authority.
        let authority: BTreeMap<RecordId, IndexRecord> = c
            .authority
            .into_iter()
            .filter(|(_, r)| wanted_authority(params, r))
            .collect();
        let mut grants: BTreeMap<RecordId, Key> = BTreeMap::new();
        let mut revoked: BTreeMap<RecordId, BTreeSet<BatchId>> = BTreeMap::new();
        let mut room_owners: BTreeMap<MemberId, VerifyingKey> = BTreeMap::new();
        room_owners.insert(MemberId::from(&params.board_owner), params.board_owner);
        for (id, r) in &authority {
            match &r.body {
                IndexBody::ArchivistGrant { key } => {
                    grants.insert(*id, *key);
                }
                IndexBody::ArchivistRevoke { grant, frontier } => {
                    revoked.entry(*grant).or_default().extend(
                        frontier
                            .iter()
                            .filter(|h| {
                                h.category == params.category && h.segment == params.segment
                            })
                            .map(|h| h.batch),
                    );
                }
                IndexBody::CategoryRoom { room_owner_vk, .. } => {
                    room_owners.insert(MemberId::from(&room_owner_vk.0), room_owner_vk.0);
                }
                _ => {}
            }
        }
        // 2. Batches: authorized and chained, with their depth.
        let batches = c.batches;
        let mut depth: BTreeMap<BatchId, usize> = BTreeMap::new();
        fn chain_depth(
            id: &BatchId,
            batches: &BTreeMap<BatchId, ArchiveBatch>,
            authorized: &dyn Fn(&ArchiveBatch) -> bool,
            memo: &mut BTreeMap<BatchId, Option<usize>>,
        ) -> Option<usize> {
            // Walk down the chain to a memoized batch or a root, then fill in
            // the depths on the way back.
            let mut path: Vec<BatchId> = Vec::new();
            let mut cur = *id;
            let base: Option<usize> = loop {
                let Some(b) = batches.get(&cur) else {
                    break None;
                };
                if let Some(last) = path.last() {
                    if batches[last].signer != b.signer {
                        break None;
                    }
                }
                if let Some(d) = memo.get(&cur) {
                    break *d;
                }
                if !authorized(b) || path.contains(&cur) {
                    break None;
                }
                path.push(cur);
                match b.prev {
                    None => break Some(0),
                    Some(p) => cur = p,
                }
            };
            let mut d = base;
            for p in path.iter().rev() {
                d = d.map(|x| x + 1);
                memo.insert(*p, d);
            }
            memo.get(id).copied().flatten()
        }
        let authorized = |b: &ArchiveBatch| match b.grant {
            None => b.signer.0 == params.board_owner,
            Some(g) => grants.get(&g) == Some(&b.signer),
        };
        let mut memo: BTreeMap<BatchId, Option<usize>> = BTreeMap::new();
        for id in batches.keys() {
            match chain_depth(id, &batches, &authorized, &mut memo) {
                Some(d) => {
                    depth.insert(*id, d);
                }
                None => {
                    let b = &batches[id];
                    ignored.insert(
                        *id,
                        if authorized(b) {
                            Ignored::Waiting
                        } else {
                            Ignored::NotAuthorized
                        },
                    );
                }
            }
        }
        // Revocation frontiers: a revoked grant's batch counts only at or
        // below a frontier head.
        let mut covered: BTreeSet<BatchId> = BTreeSet::new();
        for heads in revoked.values() {
            for h in heads {
                let mut cur = Some(*h);
                while let Some(id) = cur {
                    if !depth.contains_key(&id) || !covered.insert(id) {
                        break;
                    }
                    cur = batches[&id].prev;
                }
            }
        }
        let mut order: Vec<(usize, BatchId)> = depth
            .iter()
            .filter(|(id, _)| {
                let b = &batches[*id];
                let ok = b
                    .grant
                    .is_none_or(|g| !revoked.contains_key(&g) || covered.contains(id));
                if !ok {
                    ignored.insert(**id, Ignored::Revoked);
                }
                ok
            })
            .map(|(id, d)| (*d, *id))
            .collect();
        order.sort();
        let mut admitted: BTreeMap<BatchId, ArchiveBatch> = BTreeMap::new();
        let (mut n_msgs, mut n_bytes, mut n_headers, mut n_tombs) = (0usize, 0u64, 0usize, 0usize);
        for (_, id) in order {
            let b = &batches[&id];
            let prev_ok = b.prev.is_none_or(|p| admitted.contains_key(&p));
            let fits = admitted.len() < MAX_BATCHES
                && match &b.body {
                    BatchBody::Messages { messages, .. } => {
                        n_msgs + messages.len() <= MAX_SEGMENT_MESSAGES
                            && n_bytes + b.body.bytes() <= MAX_SEGMENT_BYTES
                    }
                    BatchBody::Headers { headers } => n_headers + headers.len() <= MAX_HEADERS,
                    BatchBody::Tombstones { messages, .. } => {
                        n_tombs + messages.len() <= MAX_TOMBSTONES
                    }
                    BatchBody::Seal { .. } => true,
                };
            if !prev_ok {
                ignored.insert(id, Ignored::Waiting);
                continue;
            }
            if !fits {
                ignored.insert(id, Ignored::OverCap);
                continue;
            }
            match &b.body {
                BatchBody::Messages { messages, .. } => {
                    n_msgs += messages.len();
                    n_bytes += b.body.bytes();
                }
                BatchBody::Headers { headers } => n_headers += headers.len(),
                BatchBody::Tombstones { messages, .. } => n_tombs += messages.len(),
                BatchBody::Seal { .. } => {}
            }
            admitted.insert(id, b.clone());
        }
        // 3. What the admitted batches list.
        let mut listed: BTreeMap<MessageId, BTreeSet<Entry>> = BTreeMap::new();
        let mut listed_members: BTreeMap<MemberId, BTreeSet<Digest>> = BTreeMap::new();
        let mut tombstoned: BTreeSet<MessageId> = BTreeSet::new();
        for b in admitted.values() {
            match &b.body {
                BatchBody::Messages { messages, members } => {
                    for (id, e) in messages {
                        listed.entry(id.clone()).or_default().insert(*e);
                    }
                    for (id, d) in members {
                        listed_members.entry(*id).or_default().insert(*d);
                    }
                }
                BatchBody::Tombstones { messages, .. } => {
                    tombstoned.extend(messages.iter().cloned())
                }
                _ => {}
            }
        }
        let mut members: BTreeMap<MemberId, AuthorizedMember> = BTreeMap::new();
        for (id, cands) in c.members {
            let Some(ok) = listed_members.get(&id) else {
                continue;
            };
            if let Some((_, m)) = cands.into_iter().find(|(d, _)| ok.contains(d)) {
                members.insert(id, m);
            }
        }
        // Invite chains: the room owner each member's chain verifies back to.
        let mut root_of: BTreeMap<MemberId, Option<MemberId>> = BTreeMap::new();
        fn chain_root(
            id: MemberId,
            members: &BTreeMap<MemberId, AuthorizedMember>,
            room_owners: &BTreeMap<MemberId, VerifyingKey>,
            trusted: &ArchiveState,
            memo: &mut BTreeMap<MemberId, Option<MemberId>>,
        ) -> Option<MemberId> {
            let mut path: Vec<MemberId> = Vec::new();
            let mut cur = id;
            let result = loop {
                if let Some(r) = memo.get(&cur) {
                    break *r;
                }
                let Some(m) = members.get(&cur) else {
                    break None;
                };
                if path.contains(&cur)
                    || m.member.invited_by == cur
                    || room_owners.contains_key(&cur)
                {
                    break None;
                }
                let inviter = m.member.invited_by;
                let inviter_vk = match room_owners.get(&inviter) {
                    Some(vk) => *vk,
                    None => match members.get(&inviter) {
                        Some(i) => i.member.member_vk,
                        None => break None,
                    },
                };
                let trusted_link = trusted.members.get(&cur) == Some(m);
                if !trusted_link && m.verify_signature(&inviter_vk).is_err() {
                    break None;
                }
                path.push(cur);
                if room_owners.contains_key(&inviter) {
                    break Some(inviter);
                }
                cur = inviter;
            };
            for p in path {
                memo.insert(p, result);
            }
            memo.insert(id, result);
            result
        }
        // 4. Messages.
        let mut messages: BTreeMap<MessageId, AuthorizedMessageV1> = BTreeMap::new();
        for (id, cands) in c.messages {
            if tombstoned.contains(&id) {
                continue;
            }
            let Some(entries) = listed.get(&id) else {
                continue;
            };
            for (d, m) in cands {
                let len = crate::encode(&m).len() as u32;
                if !entries.contains(&Entry { digest: d, len }) {
                    continue;
                }
                let msg = &m.message;
                let Some(owner_vk) = room_owners.get(&msg.room_owner) else {
                    continue;
                };
                let author_vk = if msg.author == msg.room_owner {
                    *owner_vk
                } else {
                    if chain_root(msg.author, &members, &room_owners, trusted, &mut root_of)
                        != Some(msg.room_owner)
                    {
                        continue;
                    }
                    members[&msg.author].member.member_vk
                };
                let trusted_msg = trusted.messages.get(&id) == Some(&m);
                if trusted_msg || m.validate(&author_vk).is_ok() {
                    messages.insert(id.clone(), m);
                    break;
                }
            }
        }
        // Only the members held messages' chains need.
        let mut needed: BTreeSet<MemberId> = BTreeSet::new();
        for m in messages.values() {
            let mut cur = m.message.author;
            while let Some(mm) = members.get(&cur) {
                if !needed.insert(cur) {
                    break;
                }
                cur = mm.member.invited_by;
            }
        }
        members.retain(|id, _| needed.contains(id));
        // 5. Member infos.
        let mut member_info: BTreeMap<MemberId, AuthorizedMemberInfo> = BTreeMap::new();
        for (id, cands) in c.member_info {
            let key = match (members.get(&id), room_owners.get(&id)) {
                (Some(m), _) => m.member.member_vk,
                (None, Some(vk)) => *vk,
                _ => continue,
            };
            let root_vk = members
                .get(&id)
                .and_then(|_| root_of.get(&id).copied().flatten())
                .and_then(|r| room_owners.get(&r).copied());
            let best = cands
                .into_iter()
                .filter(|i| i.member_info.member_id == id)
                .filter(|i| {
                    trusted.member_info.get(&id) == Some(i)
                        || i.verify_signature_with_key(&key).is_ok()
                        || root_vk.is_some_and(|vk| i.verify_signature_with_key(&vk).is_ok())
                })
                .max_by_key(|i| (i.member_info.version, sig_digest(i)));
            if let Some(b) = best {
                member_info.insert(id, b);
            }
        }
        (
            ArchiveState {
                authority,
                batches: admitted,
                members,
                member_info,
                messages,
            },
            ignored,
        )
    }

    pub fn summarize(&self) -> ArchiveSummary {
        ArchiveSummary {
            authority: self.authority.keys().copied().collect(),
            batches: self.batches.keys().copied().collect(),
            members: self.members.keys().copied().collect(),
            member_info: self
                .member_info
                .iter()
                .map(|(id, i)| (*id, (i.member_info.version, sig_digest(i))))
                .collect(),
            messages: self.messages.keys().cloned().collect(),
        }
    }

    /// What a peer holding `summary` lacks. Every missing batch (they are
    /// capped), then at most [`MAX_DELTA_MESSAGES`] messages in id order with
    /// the members their chains need.
    pub fn delta(&self, summary: &ArchiveSummary) -> Option<ArchiveDelta> {
        let mut d = ArchiveDelta {
            authority: self
                .authority
                .iter()
                .filter(|(id, _)| !summary.authority.contains(id))
                .map(|(_, r)| r.clone())
                .collect(),
            batches: self
                .batches
                .iter()
                .filter(|(id, _)| !summary.batches.contains(id))
                .map(|(_, b)| b.clone())
                .collect(),
            ..Default::default()
        };
        let mut want_members: BTreeSet<MemberId> = BTreeSet::new();
        for (id, m) in &self.messages {
            if summary.messages.contains(id) {
                continue;
            }
            if d.messages.len() >= MAX_DELTA_MESSAGES {
                break;
            }
            let mut cur = m.message.author;
            while let Some(mm) = self.members.get(&cur) {
                if !want_members.insert(cur) {
                    break;
                }
                cur = mm.member.invited_by;
            }
            d.messages.push(m.clone());
        }
        d.members = want_members
            .iter()
            .filter(|id| !summary.members.contains(id))
            .filter_map(|id| self.members.get(id).cloned())
            .collect();
        d.member_info = self
            .member_info
            .iter()
            .filter(|(id, i)| {
                summary
                    .member_info
                    .get(id)
                    .is_none_or(|r| *r < (i.member_info.version, sig_digest(i)))
            })
            .map(|(_, i)| i.clone())
            .collect();
        (!d.is_empty()).then_some(d)
    }

    /// The archive as a reader sees it.
    pub fn view(&self) -> ArchiveView {
        let mut v = ArchiveView::default();
        let mut best: BTreeMap<MessageId, (u32, Digest)> = BTreeMap::new();
        for (id, b) in &self.batches {
            let st = v.archivists.entry(b.signer).or_default();
            st.batches += 1;
            if !self
                .batches
                .values()
                .any(|o| o.signer == b.signer && o.prev == Some(*id))
            {
                st.heads.insert(*id);
            }
            match &b.body {
                BatchBody::Headers { headers } => {
                    for (root, h) in headers {
                        let rank = (h.version, digest_of(h));
                        if best.get(root).is_none_or(|r| *r < rank) {
                            best.insert(root.clone(), rank);
                            v.headers.insert(root.clone(), h.clone());
                        }
                    }
                }
                BatchBody::Tombstones { messages, .. } => {
                    v.tombstones.extend(messages.iter().cloned())
                }
                BatchBody::Seal { next } => v.sealed = v.sealed.max(Some(*next)),
                BatchBody::Messages { messages, .. } => {
                    v.used_messages += messages.len();
                    v.used_bytes += b.body.bytes();
                }
            }
        }
        v
    }

    /// The head of `signer`'s chain here, to write its next batch on: of
    /// several (a fork), the deepest, then the highest id.
    pub fn head_of(&self, signer: &Key) -> Option<BatchId> {
        let mine: Vec<(&BatchId, &ArchiveBatch)> = self
            .batches
            .iter()
            .filter(|(_, b)| b.signer == *signer)
            .collect();
        let depth = |id: &BatchId| {
            let mut d = 0;
            let mut cur = Some(*id);
            while let Some(c) = cur {
                d += 1;
                cur = self.batches.get(&c).and_then(|b| b.prev);
            }
            d
        };
        mine.iter()
            .filter(|(id, _)| !mine.iter().any(|(_, o)| o.prev == Some(**id)))
            .map(|(id, _)| (depth(id), **id))
            .max()
            .map(|(_, id)| id)
    }

    /// The message ids admitted batches list (held or not yet arrived).
    pub fn listed(&self) -> BTreeSet<MessageId> {
        self.batches
            .values()
            .flat_map(|b| match &b.body {
                BatchBody::Messages { messages, .. } => messages.keys().cloned().collect(),
                _ => Vec::new(),
            })
            .collect()
    }
}
