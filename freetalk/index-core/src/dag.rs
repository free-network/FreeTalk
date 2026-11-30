//! The record DAG over a set of records: topological order, completeness and
//! ancestor sets.

use std::collections::BTreeMap;

use crate::record::{IndexRecord, RecordId};

/// A fixed-size bit set over record indices.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Bits(Vec<u64>);

impl Bits {
    pub fn new(n: usize) -> Self {
        Bits(vec![0; n.div_ceil(64)])
    }
    pub fn set(&mut self, i: usize) {
        self.0[i / 64] |= 1 << (i % 64);
    }
    pub fn get(&self, i: usize) -> bool {
        self.0[i / 64] & (1 << (i % 64)) != 0
    }
    pub fn or(&mut self, other: &Bits) {
        for (a, b) in self.0.iter_mut().zip(&other.0) {
            *a |= b;
        }
    }
    pub fn intersects(&self, other: &Bits) -> bool {
        self.0.iter().zip(&other.0).any(|(a, b)| a & b != 0)
    }
    pub fn count_and(&self, other: &Bits) -> usize {
        self.0
            .iter()
            .zip(&other.0)
            .map(|(a, b)| (a & b).count_ones() as usize)
            .sum()
    }
}

pub(crate) struct Dag<'a> {
    pub ids: Vec<RecordId>,
    pub recs: Vec<&'a IndexRecord>,
    pub index: BTreeMap<RecordId, usize>,
    /// Parents present in the set.
    pub parents: Vec<Vec<usize>>,
    /// Every ancestor is present.
    pub complete: Vec<bool>,
    /// Topological: by (depth over present parents, id).
    pub order: Vec<usize>,
    /// Strict ancestors present in the set.
    pub anc: Vec<Bits>,
}

impl<'a> Dag<'a> {
    pub fn new(records: &'a BTreeMap<RecordId, IndexRecord>) -> Self {
        let n = records.len();
        let ids: Vec<RecordId> = records.keys().copied().collect();
        let recs: Vec<&IndexRecord> = records.values().collect();
        let index: BTreeMap<RecordId, usize> =
            ids.iter().enumerate().map(|(i, id)| (*id, i)).collect();
        let mut parents = vec![Vec::new(); n];
        let mut missing = vec![false; n];
        let mut children = vec![Vec::new(); n];
        for (i, r) in recs.iter().enumerate() {
            for p in &r.parents {
                match index.get(p) {
                    Some(&j) => {
                        parents[i].push(j);
                        children[j].push(i);
                    }
                    None => missing[i] = true,
                }
            }
        }
        // Kahn over present edges; ids are hashes, so there are no cycles.
        let mut waiting: Vec<usize> = parents.iter().map(Vec::len).collect();
        let mut depth = vec![0u32; n];
        let mut ready: Vec<usize> = (0..n).filter(|&i| waiting[i] == 0).collect();
        let mut complete = vec![true; n];
        let mut seen = Vec::with_capacity(n);
        while let Some(i) = ready.pop() {
            seen.push(i);
            complete[i] = !missing[i] && parents[i].iter().all(|&p| complete[p]);
            for &c in &children[i] {
                depth[c] = depth[c].max(depth[i] + 1);
                waiting[c] -= 1;
                if waiting[c] == 0 {
                    ready.push(c);
                }
            }
        }
        debug_assert_eq!(seen.len(), n, "a record DAG has no cycles");
        let mut order: Vec<usize> = (0..n).collect();
        order.sort_by_key(|&i| (depth[i], ids[i]));
        let mut anc = vec![Bits::new(n); n];
        for &i in &order {
            let mut a = Bits::new(n);
            for &p in &parents[i] {
                a.or(&anc[p]);
                a.set(p);
            }
            anc[i] = a;
        }
        Dag {
            ids,
            recs,
            index,
            parents,
            complete,
            order,
            anc,
        }
    }

    pub fn len(&self) -> usize {
        self.ids.len()
    }

    /// `a` is a strict ancestor of `b`.
    pub fn before(&self, a: usize, b: usize) -> bool {
        self.anc[b].get(a)
    }

    /// `x` is at or below one of `heads`.
    pub fn closure(&self, heads: impl IntoIterator<Item = usize>) -> Bits {
        let mut c = Bits::new(self.len());
        for h in heads {
            c.or(&self.anc[h]);
            c.set(h);
        }
        c
    }
}
