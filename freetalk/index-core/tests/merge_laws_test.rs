//! Merge laws and order independence on random histories.
//!
//! A history is written by three replicas that sign as random keys (owner,
//! four others) on their own heads, with random syncs between them, so it has
//! forks, concurrent revocations, backdating and records the storage rule
//! drops. Every record a replica kept is part of the history.

mod util;

use std::collections::BTreeSet;

use ed25519_dalek::SigningKey;
use freetalk_index_core::{
    Frontier, GroupRole, IndexBody, IndexDelta, IndexRecord, IndexState, Key, Power, Principal,
    RecordId,
};
use proptest::prelude::*;
use util::Rng as XRng;
use util::*;

fn signer(a: u8) -> SigningKey {
    sk(1 + a % 5)
}

fn other(b: u8) -> SigningKey {
    sk(2 + b % 4)
}

fn frontier(p: &Peer, k: Key) -> Frontier {
    Frontier {
        entries: p.state.heads_by(&[k].into()),
        pages: BTreeSet::new(),
    }
}

fn pick(p: &Peer, b: u8, f: impl Fn(&IndexBody) -> bool) -> Option<RecordId> {
    let ids: Vec<RecordId> = p
        .state
        .records()
        .iter()
        .filter(|(_, r)| f(&r.body))
        .map(|(id, _)| *id)
        .collect();
    (!ids.is_empty()).then(|| ids[b as usize % ids.len()])
}

fn principal(p: &Peer, b: u8) -> Principal {
    if b.is_multiple_of(3) {
        if let Some(g) = pick(p, b / 3, |b| matches!(b, IndexBody::GroupCreate { .. })) {
            return Principal::Group(g);
        }
    }
    Principal::Key(key(&other(b)))
}

/// Runs `ops` and returns every record some replica kept.
fn history(ops: &[(u8, u8, u8, u8)]) -> (SigningKey, Vec<IndexRecord>) {
    let owner = sk(1);
    let mut peers = vec![Peer::new(&owner); 3];
    let mut all = Vec::new();
    for &(r, op, a, b) in ops {
        let r = r as usize % 3;
        if op % 10 == 9 {
            let from = peers[a as usize % 3].state.clone();
            peers[r].sync_from(&from);
            continue;
        }
        let p = &peers[r];
        let body = match op % 10 {
            0 => IndexBody::AdminAdd {
                key: key(&other(b)),
            },
            1 => IndexBody::AdminRemove {
                key: key(&other(b)),
                frontier: frontier(p, key(&other(b))),
            },
            2 => IndexBody::GroupCreate {
                name: format!("g{b}"),
                owners: [Principal::Key(key(&other(b)))].into(),
                members: [principal(p, b / 4)].into(),
            },
            3 | 4 => {
                let Some(g) = pick(p, b, |b| matches!(b, IndexBody::GroupCreate { .. })) else {
                    continue;
                };
                let principal = principal(p, b / 2);
                let role = if b.is_multiple_of(5) {
                    GroupRole::Owner
                } else {
                    GroupRole::Member
                };
                if op % 10 == 3 {
                    IndexBody::GroupAdd {
                        group: g,
                        principal,
                        role,
                    }
                } else {
                    let f = match principal {
                        Principal::Key(k) => frontier(p, k),
                        Principal::Group(_) => Frontier::default(),
                    };
                    IndexBody::GroupRemove {
                        group: g,
                        principal,
                        role,
                        frontier: f,
                    }
                }
            }
            5 => IndexBody::Grant {
                principal: principal(p, b),
                powers: [Power::ManageCategories].into(),
                categories: if b.is_multiple_of(2) {
                    BTreeSet::new()
                } else {
                    [cat((b / 2 % 3) as i64)].into()
                },
            },
            6 => {
                let Some(g) = pick(p, b, |b| matches!(b, IndexBody::Grant { .. })) else {
                    continue;
                };
                IndexBody::GrantRevoke {
                    grant: g,
                    frontier: frontier(p, key(&other(b))),
                }
            }
            _ => IndexBody::Category {
                category: cat((b % 3) as i64),
                content: (!b.is_multiple_of(7)).then(|| content(&format!("c{b}"))),
                layout: None,
                sealed: None,
            },
        };
        let heads = if a % 11 == 10 {
            // Backdate: write on a random older record instead of the heads.
            match pick(p, b, |_| true) {
                Some(id) => [id].into(),
                None => BTreeSet::new(),
            }
        } else {
            p.state.heads()
        };
        // Leftovers: a writer holding more heads than one record lists
        // folds them first.
        let recs = if heads.len() > 64 {
            p.state.sign_next(&p.owner, body, &signer(a)).unwrap()
        } else {
            vec![p.sign_on(&signer(a), heads, body)]
        };
        peers[r].apply(&recs);
        for rec in recs {
            if peers[r].holds(&rec) && !all.contains(&rec) {
                all.push(rec);
            }
        }
    }
    (owner, all)
}

fn ops() -> impl Strategy<Value = Vec<(u8, u8, u8, u8)>> {
    prop::collection::vec(any::<(u8, u8, u8, u8)>(), 1..120)
}

/// An ancestor-closed random subset, as a held state.
fn subset(owner: &SigningKey, all: &[IndexRecord], rng: &mut XRng) -> IndexState {
    let keep: Vec<IndexRecord> = all.iter().filter(|_| rng.below(3) != 0).cloned().collect();
    IndexState::from_records(&owner.verifying_key(), keep).unwrap()
}

fn merged(owner: &SigningKey, a: &IndexState, b: &IndexState) -> IndexState {
    let mut m = a.clone();
    m.merge(&owner.verifying_key(), b).unwrap();
    m
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn merge_laws(ops in ops(), seed in 1u64..) {
        let (owner, all) = history(&ops);
        let ov = owner.verifying_key();
        let mut rng = XRng(seed);
        let (a, b, c) = (subset(&owner, &all, &mut rng), subset(&owner, &all, &mut rng), subset(&owner, &all, &mut rng));
        for s in [&a, &b, &c] {
            prop_assert_eq!(&IndexState::validate(&ov, &s.encode()).unwrap(), s);
        }
        // Commutativity, associativity, idempotence.
        prop_assert_eq!(merged(&owner, &a, &b).encode(), merged(&owner, &b, &a).encode());
        prop_assert_eq!(
            merged(&owner, &merged(&owner, &a, &b), &c).encode(),
            merged(&owner, &a, &merged(&owner, &b, &c)).encode()
        );
        prop_assert_eq!(merged(&owner, &a, &a).encode(), a.encode());
        let ab = merged(&owner, &a, &b);
        prop_assert_eq!(&IndexState::validate(&ov, &ab.encode()).unwrap(), &ab);
        // Delta idempotence.
        if let Some(d) = a.delta(&b.summarize()) {
            let mut once = b.clone();
            once.apply_delta(&ov, &d).unwrap();
            let mut twice = once.clone();
            twice.apply_delta(&ov, &d).unwrap();
            prop_assert_eq!(once.encode(), twice.encode());
        }
        // Summaries of equal states are byte-identical.
        let mut s1 = Vec::new();
        ciborium::ser::into_writer(&merged(&owner, &a, &b).summarize(), &mut s1).unwrap();
        let mut s2 = Vec::new();
        ciborium::ser::into_writer(&merged(&owner, &b, &a).summarize(), &mut s2).unwrap();
        prop_assert_eq!(s1, s2);
    }

    #[test]
    fn any_delivery_order_ends_in_the_same_state_and_view(ops in ops(), seed in 1u64..) {
        let (owner, all) = history(&ops);
        let ov = owner.verifying_key();
        let full = IndexState::from_records(&ov, all.clone()).unwrap();
        prop_assert_eq!(full.len(), all.len(), "every kept record is kept again");
        let view = full.materialize(&ov);
        let mut rng = XRng(seed);

        // Random order, random partitions, each record its own delta: records
        // whose ancestry has not arrived are skipped there.
        let mut shuffled = all.clone();
        rng.shuffle(&mut shuffled);
        let parts = 1 + rng.below(4);
        let mut peers = vec![Peer::new(&owner); parts];
        for r in &shuffled {
            let i = rng.below(parts);
            peers[i].apply(std::slice::from_ref(r));
        }
        for p in &peers {
            prop_assert_eq!(&IndexState::validate(&ov, &p.state.encode()).unwrap(), &p.state);
        }
        // Merge the partitions in a random order, then sync with the full
        // set as the network would (summary, delta, repeat).
        rng.shuffle(&mut peers);
        let mut acc = peers.pop().unwrap();
        for p in &peers {
            acc.state.merge(&ov, &p.state).unwrap();
        }
        acc.sync_from(&full);
        prop_assert_eq!(acc.state.encode(), full.encode());
        prop_assert_eq!(acc.view(), view.clone());

        // Re-delivering everything in another random order until nothing
        // changes reaches the same state, record by record.
        let mut p = Peer::new(&owner);
        rng.shuffle(&mut shuffled);
        loop {
            let before = p.state.len();
            for r in &shuffled {
                p.apply(std::slice::from_ref(r));
            }
            if p.state.len() == before {
                break;
            }
        }
        prop_assert_eq!(p.state.encode(), full.encode());
        prop_assert_eq!(p.view(), view);
    }

    #[test]
    fn owner_records_are_held_in_any_order(ops in ops(), seed in 1u64..) {
        let (owner, all) = history(&ops);
        let ov = owner.verifying_key();
        let ours: Vec<IndexRecord> = all.into_iter().filter(|r| r.signer == key(&owner)).collect();
        let full = IndexState::from_records(&ov, ours.clone()).unwrap();
        let mut shuffled = ours;
        XRng(seed).shuffle(&mut shuffled);
        let mut p = Peer::new(&owner);
        for r in &shuffled {
            p.apply(std::slice::from_ref(r));
        }
        prop_assert_eq!(p.state.encode(), full.encode());
        prop_assert_eq!(p.view(), full.materialize(&ov));
    }
}

#[test]
fn a_delta_never_exceeds_the_work_bound_and_sync_completes() {
    let owner = sk(1);
    let mut p = Peer::new(&owner);
    for i in 0..(freetalk_index_core::MAX_DELTA_RECORDS as i64 + 40) {
        p.write(
            &owner,
            IndexBody::Category {
                category: cat(i),
                content: Some(content("x")),
                layout: None,
                sealed: None,
            },
        );
    }
    let d = p.state.delta(&Default::default()).unwrap();
    assert_eq!(d.records.len(), freetalk_index_core::MAX_DELTA_RECORDS);
    let mut q = Peer::new(&owner);
    q.state
        .apply_delta(&p.owner, &IndexDelta { records: d.records })
        .unwrap();
    q.sync_from(&p.state);
    assert_eq!(q.state, p.state);
}
