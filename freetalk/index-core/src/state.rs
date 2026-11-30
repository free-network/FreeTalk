//! The index state: a set of signed records, and how sets merge.
//!
//! # Storage
//!
//! The state is a set of records keyed by [`RecordId`]. A record is held when
//! it is well formed and validly signed (`IndexRecord::check`, the only
//! `Err`), and:
//!
//! - it is signed by the board owner. An owner record whose ancestry is not
//!   all held is **pending**: stored, listed in the summary, and not applied
//!   until its ancestors arrive; or
//! - every ancestor is held and complete, its signer is named as a key by a
//!   group or grant record (`AdminAdd`, `GroupCreate`, `GroupAdd`, `Grant`) in
//!   its causal past, and its causal past holds fewer than
//!   [`Kind::cap`] records of its kind.
//!
//! Anything else is skipped on arrival and dropped where held, by this one
//! rule. Every condition reads only the record and its ancestors, which its
//! id fixes, so the rule cannot depend on arrival order. A non-owner record
//! whose parents are missing would be unauthorized data (AGENTS.md: include
//! the authorization data in the delta), so it is not held; `delta` sends
//! ancestors first, so a peer receives it again with them.
//!
//! Because the rule depends only on ancestry, the union of two held states
//! is already a held state: merge is set union, and commutativity,
//! associativity and idempotence follow.
//!
//! Whether a held record's signer had the authority its body needs is NOT a
//! storage question: that depends on concurrent revocations, so the record is
//! stored and the materializer (`materialize.rs`) ignores it with a reason.

use std::collections::{BTreeMap, BTreeSet};

use ed25519_dalek::VerifyingKey;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::dag::{Bits, Dag};
use crate::record::{IndexRecord, Key, Kind, RecordId};
use crate::IndexError;

/// Work bound: records one state may hold. Reached only if a signer with
/// standing writes many concurrent records; see "Phase 0 decisions".
pub const MAX_RECORDS: usize = 4096;
/// Work bound: records one delta may carry. `delta` trims to it.
pub const MAX_DELTA_RECORDS: usize = 256;

#[derive(Clone, Default, PartialEq, Debug)]
pub struct IndexState {
    records: BTreeMap<RecordId, IndexRecord>,
}

/// Encoded as the records in id order; ids are recomputed on decode.
impl Serialize for IndexState {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_seq(self.records.values())
    }
}

impl<'de> Deserialize<'de> for IndexState {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let records = <Vec<IndexRecord>>::deserialize(d)?;
        Ok(IndexState {
            records: records.into_iter().map(|r| (r.id(), r)).collect(),
        })
    }
}

/// Heads of the complete part and the pending records. A sender sends what
/// is not at or below a head and not pending (`IndexState::delta`).
#[derive(Clone, Default, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct IndexSummary {
    pub heads: BTreeSet<RecordId>,
    pub pending: BTreeSet<RecordId>,
}

/// Records in topological order, ancestors first.
#[derive(Clone, Default, PartialEq, Debug, Serialize, Deserialize)]
pub struct IndexDelta {
    pub records: Vec<IndexRecord>,
}

impl IndexState {
    pub fn records(&self) -> &BTreeMap<RecordId, IndexRecord> {
        &self.records
    }

    pub fn len(&self) -> usize {
        self.records.len()
    }

    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        ciborium::ser::into_writer(self, &mut out).expect("CBOR encoding into a Vec cannot fail");
        out
    }

    /// Checks every record and keeps what the storage rule keeps.
    pub fn from_records(
        board_owner: &VerifyingKey,
        records: impl IntoIterator<Item = IndexRecord>,
    ) -> Result<Self, IndexError> {
        let mut s = IndexState::default();
        s.add(board_owner, records)?;
        Ok(s)
    }

    /// Decodes a whole state and requires it to be canonical: every record
    /// valid, nothing the storage rule drops, within [`MAX_RECORDS`], and
    /// encoded exactly as `encode` would.
    pub fn validate(board_owner: &VerifyingKey, bytes: &[u8]) -> Result<Self, IndexError> {
        let s: IndexState =
            ciborium::de::from_reader(bytes).map_err(|e| IndexError::Decode(e.to_string()))?;
        if s.records.len() > MAX_RECORDS {
            return Err(IndexError::WorkBound(format!(
                "{} records, at most {MAX_RECORDS}",
                s.records.len()
            )));
        }
        for r in s.records.values() {
            r.check(board_owner)?;
        }
        if s.normalized(board_owner).records.len() != s.records.len() {
            return Err(IndexError::NotCanonical(
                "holds records the storage rule drops".into(),
            ));
        }
        if s.encode() != bytes {
            return Err(IndexError::NotCanonical("not canonically encoded".into()));
        }
        Ok(s)
    }

    /// Whole-state merge: set union. Only records new to this state are
    /// checked.
    pub fn merge(
        &mut self,
        board_owner: &VerifyingKey,
        other: &IndexState,
    ) -> Result<(), IndexError> {
        if other.records.len() > MAX_RECORDS {
            return Err(IndexError::WorkBound("incoming state too large".into()));
        }
        self.add(board_owner, other.records.values().cloned())
    }

    pub fn apply_delta(
        &mut self,
        board_owner: &VerifyingKey,
        delta: &IndexDelta,
    ) -> Result<(), IndexError> {
        if delta.records.len() > MAX_DELTA_RECORDS {
            return Err(IndexError::WorkBound(format!(
                "delta of {} records, at most {MAX_DELTA_RECORDS}",
                delta.records.len()
            )));
        }
        self.add(board_owner, delta.records.iter().cloned())
    }

    fn add(
        &mut self,
        board_owner: &VerifyingKey,
        records: impl IntoIterator<Item = IndexRecord>,
    ) -> Result<(), IndexError> {
        let mut grown = self.records.clone();
        for r in records {
            let id = r.id();
            if grown.contains_key(&id) {
                continue;
            }
            r.check(board_owner)?;
            grown.insert(id, r);
        }
        let next = IndexState { records: grown }.normalized(board_owner);
        if next.records.len() > MAX_RECORDS {
            return Err(IndexError::WorkBound(format!(
                "merge would hold {} records, at most {MAX_RECORDS}",
                next.records.len()
            )));
        }
        *self = next;
        Ok(())
    }

    /// Applies the storage rule (module docs). One pass in topological order
    /// suffices: a record's verdict depends only on its ancestors.
    fn normalized(&self, board_owner: &VerifyingKey) -> IndexState {
        let owner = Key(*board_owner);
        let dag = Dag::new(&self.records);
        let n = dag.len();
        let mut named: BTreeMap<Key, Bits> = BTreeMap::new();
        let mut by_kind: BTreeMap<Kind, Bits> = BTreeMap::new();
        for (i, r) in dag.recs.iter().enumerate() {
            for k in r.body.named_keys() {
                named.entry(k).or_insert_with(|| Bits::new(n)).set(i);
            }
            by_kind
                .entry(r.body.kind())
                .or_insert_with(|| Bits::new(n))
                .set(i);
        }
        // `ok`: held, and every ancestor held and complete.
        let mut keep = vec![false; n];
        let mut ok = vec![false; n];
        for &i in &dag.order {
            let r = dag.recs[i];
            let parents_ok =
                r.parents.len() == dag.parents[i].len() && dag.parents[i].iter().all(|&p| ok[p]);
            if r.signer == owner {
                keep[i] = true;
                ok[i] = parents_ok;
                continue;
            }
            let kind = r.body.kind();
            keep[i] = parents_ok
                && named
                    .get(&r.signer)
                    .is_some_and(|b| b.intersects(&dag.anc[i]))
                && by_kind[&kind].count_and(&dag.anc[i]) < kind.cap();
            ok[i] = keep[i];
        }
        IndexState {
            records: (0..n)
                .filter(|&i| keep[i])
                .map(|i| (dag.ids[i], dag.recs[i].clone()))
                .collect(),
        }
    }

    /// Records no other complete record names as a parent. A writer lists
    /// these as its next record's parents.
    pub fn heads(&self) -> BTreeSet<RecordId> {
        self.summarize().heads
    }

    pub fn summarize(&self) -> IndexSummary {
        let dag = Dag::new(&self.records);
        let mut cited = vec![false; dag.len()];
        for i in 0..dag.len() {
            if dag.complete[i] {
                for &p in &dag.parents[i] {
                    cited[p] = true;
                }
            }
        }
        let mut s = IndexSummary::default();
        for i in 0..dag.len() {
            if !dag.complete[i] {
                s.pending.insert(dag.ids[i]);
            } else if !cited[i] {
                s.heads.insert(dag.ids[i]);
            }
        }
        s
    }

    /// What a peer with `summary` lacks, ancestors first, trimmed to
    /// [`MAX_DELTA_RECORDS`]. A prefix of a topological order, so every
    /// record it carries arrives with its ancestors (or after them).
    pub fn delta(&self, summary: &IndexSummary) -> Option<IndexDelta> {
        let dag = Dag::new(&self.records);
        let covered = dag.closure(
            summary
                .heads
                .iter()
                .filter_map(|h| dag.index.get(h).copied()),
        );
        let records: Vec<IndexRecord> = dag
            .order
            .iter()
            .filter(|&&i| !covered.get(i) && !summary.pending.contains(&dag.ids[i]))
            .take(MAX_DELTA_RECORDS)
            .map(|&i| dag.recs[i].clone())
            .collect();
        (!records.is_empty()).then_some(IndexDelta { records })
    }

    /// Heads of `key`'s own records: the frontier a revoker of `key` writes.
    pub fn heads_by(&self, keys: &BTreeSet<Key>) -> BTreeSet<RecordId> {
        let dag = Dag::new(&self.records);
        let theirs: Vec<usize> = (0..dag.len())
            .filter(|&i| keys.contains(&dag.recs[i].signer))
            .collect();
        theirs
            .iter()
            .filter(|&&i| !theirs.iter().any(|&j| dag.before(i, j)))
            .map(|&i| dag.ids[i])
            .collect()
    }
}
