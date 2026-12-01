//! Leftovers of phases 2 to 5: folds (an index wider than one record's
//! parents converges again), the per-signer bound (storage in the causal
//! past, application in topological order), paged close frontiers, and the
//! sealed text fields (byte-neutral when empty).

mod util;

use std::collections::BTreeSet;

use ed25519_dalek::SigningKey;
use freetalk_index_core::record::{MAX_FRONTIER_ENTRIES, MAX_PARENTS};
use freetalk_index_core::state::MAX_SIGNER_RECORDS;
use freetalk_index_core::{
    BoardPosts, Bytes, IndexBody, IndexError, IndexRecord, IndexState, ModAction, ModReason, Place,
    Power, Principal, Reason, ReasonCode, RecordId, Sealed, SealedBox,
};
use proptest::prelude::*;
use river_core::room_state::message::MessageId;
use util::Rng as XRng;
use util::*;

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// An index with an admin (2) and `width` concurrent category records by
/// the admin, all on the same parents: `width` heads.
fn wide(width: usize) -> (SigningKey, SigningKey, Peer) {
    let (owner, admin) = (sk(1), sk(2));
    let mut p = Peer::new(&owner);
    p.write(&owner, IndexBody::AdminAdd { key: key(&admin) });
    let base = p.state.heads();
    let recs: Vec<IndexRecord> = (0..width)
        .map(|i| {
            p.sign_on(
                &admin,
                base.clone(),
                IndexBody::category(cat(1000 + i as i64), Some(content(&format!("c{i}")))),
            )
        })
        .collect();
    for c in recs.chunks(200) {
        p.apply(c);
    }
    (owner, admin, p)
}

#[test]
fn a_writer_folds_an_index_wider_than_one_records_parents() {
    let (owner, admin, mut p) = wide(150);
    assert_eq!(p.state.heads().len(), 150);
    // A plain record cannot list every head.
    let body = IndexBody::category(cat(7), Some(content("after")));
    assert!(matches!(
        IndexRecord::sign(&p.owner, p.state.heads(), body.clone(), &admin),
        Err(IndexError::TooManyParents(150))
    ));
    // `write` folds first: 150 heads -> 64 + 64 + 22 -> 3 folds (two of 64,
    // then the rest with the two folds) and the record on top.
    let (written, kept) = p.state.write(&p.owner, body, &admin).unwrap();
    assert!(kept);
    let folds = written
        .iter()
        .filter(|r| matches!(r.body, IndexBody::Fold))
        .count();
    assert_eq!(folds, 2);
    assert!(written.iter().all(|r| r.parents.len() <= MAX_PARENTS));
    assert_eq!(p.state.heads().len(), 1);
    // Folds carry nothing: the view is the same as without them, plus the
    // new category; no fold is ignored.
    let v = p.view();
    assert_eq!(v.categories.len(), 151);
    assert!(v.ignored.is_empty(), "{:?}", v.ignored);
    // The owner folds too, and a second device of the admin folding the
    // same heads writes the same folds.
    let (_, _, q) = wide(150);
    let again = q
        .state
        .sign_next(
            &q.owner,
            IndexBody::category(cat(7), Some(content("after"))),
            &admin,
        )
        .unwrap();
    assert_eq!(again, written);
    let mut o = q.clone();
    assert!(
        o.state
            .write(&o.owner.clone(), IndexBody::category(cat(8), None), &owner)
            .unwrap()
            .1
    );
}

#[test]
fn a_fold_needs_two_parents_and_a_named_signer() {
    let (owner, _admin, p) = wide(3);
    let one: BTreeSet<RecordId> = p.state.heads().into_iter().take(1).collect();
    assert!(matches!(
        IndexRecord::sign(&p.owner, one, IndexBody::Fold, &owner),
        Err(IndexError::Malformed(_))
    ));
    // A key nobody named cannot fold (storage rule, as for any record).
    let stranger = sk(9);
    let f = p.sign_on(&stranger, p.state.heads(), IndexBody::Fold);
    let mut q = p.clone();
    q.apply(std::slice::from_ref(&f));
    assert!(!q.holds(&f));
}

#[test]
fn folds_converge_in_any_delivery_order() {
    // Three admins each see a different part of a wide index and fold it;
    // every delivery order of everything ends in the same bytes and view.
    let (owner, admin, p) = wide(140);
    let admins = [admin, sk(3), sk(4)];
    let mut base = p.clone();
    for a in &admins[1..] {
        base.write(&owner, IndexBody::AdminAdd { key: key(a) });
    }
    let mut all: Vec<IndexRecord> = base.state.records().values().cloned().collect();
    for (n, a) in admins.iter().enumerate() {
        let mut mine = base.clone();
        let (w, kept) = mine
            .state
            .write(
                &base.owner,
                IndexBody::category(cat(50 + n as i64), Some(content("x"))),
                a,
            )
            .unwrap();
        assert!(kept);
        all.extend(w);
    }
    let reference = IndexState::from_records(&base.owner, all.clone()).unwrap();
    let mut rng = XRng(7);
    for _ in 0..8 {
        rng.shuffle(&mut all);
        let mut s = IndexState::default();
        for chunk in all.chunks(1 + rng.below(40)) {
            let _ = s.apply_delta(
                &base.owner,
                &freetalk_index_core::IndexDelta {
                    records: chunk.to_vec(),
                },
            );
        }
        // Records whose parents came later arrive again in a sync round.
        let mut peer = Peer {
            owner: base.owner,
            state: s,
        };
        peer.sync_from(&reference);
        assert_eq!(peer.state.encode(), reference.encode());
        assert_eq!(peer.view(), reference.materialize(&base.owner));
    }
    // After the three concurrent writes, one more write folds them all.
    let mut last = Peer {
        owner: base.owner,
        state: reference,
    };
    last.write(&owner, IndexBody::category(cat(99), None));
    assert_eq!(last.state.heads().len(), 1);
}

#[test]
fn a_signer_past_its_bound_in_the_causal_past_is_not_stored() {
    let (owner, admin) = (sk(1), sk(2));
    let mut p = Peer::new(&owner);
    p.write(&owner, IndexBody::AdminAdd { key: key(&admin) });
    // A chain of folds-free records by the admin, each on the previous.
    let mut parents = p.state.heads();
    let mut chain = Vec::new();
    for i in 0..=MAX_SIGNER_RECORDS {
        let r = p.sign_on(
            &admin,
            parents,
            IndexBody::category(cat(i as i64 % 900), Some(content(&format!("n{i}")))),
        );
        parents = [r.id()].into();
        chain.push(r);
    }
    let mut all: Vec<IndexRecord> = p.state.records().values().cloned().collect();
    all.extend(chain.iter().cloned());
    let s = IndexState::from_records(&p.owner, all).unwrap();
    // AdminAdd is the owner's, so the admin's records: 1024 held, the
    // 1025th (1024 of its own in its causal past) dropped.
    let admins = s
        .records()
        .values()
        .filter(|r| r.signer == key(&admin))
        .count();
    // Category's own cap (1024 in the causal past) agrees here; check the
    // signer bound with another kind interleaved below.
    assert_eq!(admins, MAX_SIGNER_RECORDS);
    assert!(!s.records().contains_key(&chain.last().unwrap().id()));
}

#[test]
fn the_signer_bound_counts_every_kind_of_the_signers_records() {
    let (owner, admin) = (sk(1), sk(2));
    let mut p = Peer::new(&owner);
    p.write(&owner, IndexBody::AdminAdd { key: key(&admin) });
    let mut parents = p.state.heads();
    let mut chain = Vec::new();
    // Alternate kinds so no per-kind cap is reached first.
    for i in 0..=MAX_SIGNER_RECORDS {
        let body = match i % 3 {
            0 => IndexBody::category(cat(i as i64), Some(content("c"))),
            1 => IndexBody::Moderate {
                action: ModAction::Pin {
                    post: cat(i as i64),
                },
                reason: ModReason::default(),
            },
            _ => IndexBody::GroupAdd {
                group: RecordId([i as u8; 32]),
                principal: Principal::Key(key(&sk(3))),
                role: freetalk_index_core::GroupRole::Member,
            },
        };
        let r = p.sign_on(&admin, parents, body);
        parents = [r.id()].into();
        chain.push(r);
    }
    let mut all: Vec<IndexRecord> = p.state.records().values().cloned().collect();
    all.extend(chain.iter().cloned());
    let s = IndexState::from_records(&p.owner, all).unwrap();
    assert_eq!(s.len(), 1 + MAX_SIGNER_RECORDS);
    assert!(!s.records().contains_key(&chain.last().unwrap().id()));
    // The owner is never bound.
    let mut o = Peer {
        owner: p.owner,
        state: s,
    };
    let r = o.write(&owner, IndexBody::category(cat(5000), None));
    assert!(o.holds(&r));
}

#[test]
fn a_wide_signer_is_applied_only_up_to_its_bound() {
    // 1100 concurrent records by one admin: every one is stored (no rule
    // that reads only a record and its ancestry can tell them apart), and
    // the materializer applies the first MAX_SIGNER_RECORDS in topological
    // order; the rest are ignored as `SignerCap`, the same on every peer.
    let width = MAX_SIGNER_RECORDS + 76;
    let (_owner, admin, p) = wide(width);
    let v = p.view();
    let capped: Vec<_> = v
        .ignored
        .values()
        .filter(|r| **r == Reason::SignerCap)
        .collect();
    assert_eq!(capped.len(), 76);
    assert_eq!(v.categories.len(), MAX_SIGNER_RECORDS);
    // Which ones is fixed by (depth, id): the highest ids are capped.
    let mut ids: Vec<RecordId> = p
        .state
        .records()
        .iter()
        .filter(|(_, r)| r.signer == key(&admin))
        .map(|(id, _)| *id)
        .collect();
    ids.sort();
    for id in &ids[MAX_SIGNER_RECORDS..] {
        assert_eq!(v.ignored.get(id), Some(&Reason::SignerCap));
    }
}

fn thread_posts(replies: usize) -> BoardPosts {
    let mut b = BoardPosts::default();
    b.posts.insert(cat(1), Place::Category(None));
    for i in 0..replies {
        b.posts.insert(cat(10_000 + i as i64), Place::Reply(cat(1)));
    }
    b
}

fn closer() -> (SigningKey, SigningKey, Peer) {
    let (owner, moderator) = (sk(1), sk(3));
    let mut p = Peer::new(&owner);
    p.write(
        &owner,
        IndexBody::Grant {
            principal: Principal::Key(key(&moderator)),
            powers: [Power::ClosePosts].into(),
            categories: BTreeSet::new(),
        },
    );
    (owner, moderator, p)
}

#[test]
fn a_thread_with_more_replies_than_one_frontier_closes_with_pages() {
    let (_owner, moderator, mut p) = closer();
    let n = 2 * MAX_FRONTIER_ENTRIES + 500;
    let posts = thread_posts(n);
    let replies: BTreeSet<MessageId> = (0..n).map(|i| cat(10_000 + i as i64)).collect();
    let recs = p
        .state
        .sign_close(
            &p.owner,
            cat(1),
            replies.clone(),
            ModReason::new(ReasonCode::Resolved, ""),
            &moderator,
        )
        .unwrap();
    // Two pages (1024 + 500 past the inline 1024), then the close.
    assert_eq!(recs.len(), 3);
    p.apply(&recs);
    let close = recs.last().unwrap().id();
    let v = p.state.moderate(&p.owner, &posts);
    assert_eq!(v.verdicts.get(&close), Some(&Ok(())));
    assert_eq!(v.closed[&cat(1)], (close, replies));
    // The pages are not moderation records and are not ignored.
    assert!(p.view().ignored.is_empty());
}

#[test]
fn a_close_whose_pages_are_not_its_own_parents_is_ignored() {
    let (owner, moderator, mut p) = closer();
    let posts = thread_posts(3);
    // A page by the owner, named by the moderator's close.
    let page = p.write(
        &owner,
        IndexBody::ReplyPage {
            entries: [cat(10_000)].into(),
        },
    );
    let close = p.write(
        &moderator,
        IndexBody::Moderate {
            action: ModAction::Close {
                post: cat(1),
                frontier: [cat(10_001)].into(),
                pages: [page.id()].into(),
            },
            reason: ModReason::default(),
        },
    );
    let v = p.state.moderate(&p.owner, &posts);
    assert_eq!(v.verdicts.get(&close.id()), Some(&Err(Reason::BadFrontier)));
    // A page by the moderator that is an ancestor but not a parent.
    let own = p.write(
        &moderator,
        IndexBody::ReplyPage {
            entries: [cat(10_000)].into(),
        },
    );
    p.write(&owner, IndexBody::category(cat(77), None));
    let late = p.write(
        &moderator,
        IndexBody::Moderate {
            action: ModAction::Close {
                post: cat(1),
                frontier: BTreeSet::new(),
                pages: [own.id()].into(),
            },
            reason: ModReason::default(),
        },
    );
    let v = p.state.moderate(&p.owner, &posts);
    assert_eq!(v.verdicts.get(&late.id()), Some(&Err(Reason::BadFrontier)));
    assert!(!v.closed.contains_key(&cat(1)));
}

#[test]
fn a_close_counts_at_most_33_frontiers_of_replies() {
    let (_owner, moderator, p) = closer();
    let too_many: BTreeSet<MessageId> = (0..MAX_FRONTIER_ENTRIES * 33 + 1)
        .map(|i| cat(i as i64))
        .collect();
    assert!(p
        .state
        .sign_close(&p.owner, cat(1), too_many, ModReason::default(), &moderator)
        .is_err());
}

fn sealed_box(n: usize) -> SealedBox {
    SealedBox {
        nonce: Bytes(vec![1; 12]),
        ciphertext: Bytes(vec![2; n]),
    }
}

#[test]
fn sealed_fields_are_left_out_when_empty_and_bounded_when_set() {
    // Every earlier golden vector still passes (golden_test.rs); here the
    // new shapes are pinned.
    let owner = sk(1);
    let p = Peer::new(&owner);
    let sealed_reason = ModReason::sealed(
        ReasonCode::Abuse,
        Sealed::Epoch {
            epoch: RecordId([5; 32]),
            sealed: sealed_box(20),
        },
    );
    let r = p.sign_on(
        &owner,
        [RecordId([7; 32])].into(),
        IndexBody::Moderate {
            action: ModAction::Retitle {
                post: cat(9),
                title: String::new(),
                sealed_title: Some(Sealed::Room {
                    version: 3,
                    sealed: sealed_box(24),
                }),
            },
            reason: sealed_reason,
        },
    );
    assert_eq!(hex(&r.encode()), SEALED);
    let back: IndexRecord = ciborium::de::from_reader(r.encode().as_slice()).unwrap();
    assert_eq!(back, r);
    // Over-long sealed text is malformed, decided alone.
    let long = IndexRecord::sign(
        &p.owner,
        BTreeSet::new(),
        IndexBody::Moderate {
            action: ModAction::Retitle {
                post: cat(9),
                title: String::new(),
                sealed_title: Some(Sealed::Room {
                    version: 3,
                    sealed: sealed_box(256 + 17),
                }),
            },
            reason: ModReason::default(),
        },
        &owner,
    );
    assert!(matches!(long, Err(IndexError::Malformed(_))));
}

#[test]
fn fold_reply_page_and_paged_close_golden_vectors() {
    let owner = sk(1);
    let p = Peer::new(&owner);
    let parents: BTreeSet<RecordId> = [RecordId([7; 32]), RecordId([8; 32])].into();
    let fold = p.sign_on(&owner, parents, IndexBody::Fold);
    let page = p.sign_on(
        &owner,
        [RecordId([7; 32])].into(),
        IndexBody::ReplyPage {
            entries: [cat(10), cat(11)].into(),
        },
    );
    let close = p.sign_on(
        &owner,
        [page.id()].into(),
        IndexBody::Moderate {
            action: ModAction::Close {
                post: cat(9),
                frontier: [cat(12)].into(),
                pages: [page.id()].into(),
            },
            reason: ModReason::new(ReasonCode::Resolved, ""),
        },
    );
    for (r, want) in [(&fold, FOLD), (&page, PAGE), (&close, CLOSE)] {
        assert_eq!(hex(&r.encode()), want);
        let back: IndexRecord = ciborium::de::from_reader(r.encode().as_slice()).unwrap();
        assert_eq!(&back, r);
    }
}

const SEALED: &str = "a467706172656e74738158200707070707070707070707070707070707070707070707070707070707070707667369676e657258208a88e3dd7409f195fd52db2d3cba5d72ca6709bf1d94121bf3748801b40f6f5c64626f6479a1684d6f646572617465a266616374696f6ea16752657469746c65a364706f737409657469746c65606c7365616c65645f7469746c65a164526f6f6da26776657273696f6e03667365616c6564a2656e6f6e63654c0101010101010101010101016a63697068657274657874581802020202020202020202020202020202020202020202020266726561736f6ea264636f6465654162757365667365616c6564a16545706f6368a26565706f636858200505050505050505050505050505050505050505050505050505050505050505667365616c6564a2656e6f6e63654c0101010101010101010101016a63697068657274657874540202020202020202020202020202020202020202697369676e61747572655840658b2e13fb98dff6c50801405fc462576f3e429b3dde41a329d11c9cafd5c5419047987eb46ede70de801a963b80e0bf13b7c314059a175eb89ec92261a71f01";
const FOLD: &str = "a467706172656e7473825820070707070707070707070707070707070707070707070707070707070707070758200808080808080808080808080808080808080808080808080808080808080808667369676e657258208a88e3dd7409f195fd52db2d3cba5d72ca6709bf1d94121bf3748801b40f6f5c64626f647964466f6c64697369676e61747572655840d56f08ef3bc6816e155da080350ac42b96c147e6ccfd96f51ba5b2dfc26711109a912d5b5160a67bdeff5ef716ecbae66bb8d86424a313a07031346dba2f810a";
const PAGE: &str = "a467706172656e74738158200707070707070707070707070707070707070707070707070707070707070707667369676e657258208a88e3dd7409f195fd52db2d3cba5d72ca6709bf1d94121bf3748801b40f6f5c64626f6479a1695265706c7950616765a167656e7472696573820a0b697369676e617475726558403508b9718e717e9e74a8cc35eb4e16633eb12ad85f4da87023b55dedc91a4527a9f67b460e939c39eca83039c380d8bff3177db54aec8d03c26cc4ce206d760c";
const CLOSE: &str = "a467706172656e74738158200f9ca36d3bee235cb4be853d313e103163c22805d43371def71883edfeb2eab6667369676e657258208a88e3dd7409f195fd52db2d3cba5d72ca6709bf1d94121bf3748801b40f6f5c64626f6479a1684d6f646572617465a266616374696f6ea165436c6f7365a364706f7374096866726f6e74696572810c6570616765738158200f9ca36d3bee235cb4be853d313e103163c22805d43371def71883edfeb2eab666726561736f6ea164636f6465685265736f6c766564697369676e617475726558400875d94f8ddcb6698ec9d09e181125d7f48c6178cae9e17d33b7ce0b396eca9f569236271be14e1a6109b23ded9c4f7c1fbede6dcbf41a40fa078c424a3ec000";

proptest! {
    #![proptest_config(ProptestConfig::with_cases(24))]

    /// Paged closes and folds by several writers, delivered in any order
    /// and partition, give the same moderation view.
    #[test]
    fn paged_closes_and_folds_are_independent_of_delivery_order(
        width in 60usize..140,
        n in 1usize..3000,
        seed in 1u64..,
    ) {
        let (owner, moderator, mut p) = closer();
        let admin = sk(2);
        p.write(&owner, IndexBody::AdminAdd { key: key(&admin) });
        let base = p.state.heads();
        let wide: Vec<IndexRecord> = (0..width)
            .map(|i| p.sign_on(&admin, base.clone(), IndexBody::category(cat(500 + i as i64), None)))
            .collect();
        p.apply(&wide);
        let posts = thread_posts(n);
        let replies: BTreeSet<MessageId> = (0..n).map(|i| cat(10_000 + i as i64)).collect();
        let mut all: Vec<IndexRecord> = p.state.records().values().cloned().collect();
        let close = p.state.sign_close(&p.owner, cat(1), replies, ModReason::default(), &moderator).unwrap();
        all.extend(close.iter().cloned());
        let fold_by_admin = p.state.sign_next(&p.owner, IndexBody::category(cat(3), None), &admin).unwrap();
        all.extend(fold_by_admin);
        let reference = IndexState::from_records(&p.owner, all.clone()).unwrap();
        let want = reference.moderate(&p.owner, &posts);
        prop_assert!(want.closed.contains_key(&cat(1)));
        let mut rng = XRng(seed);
        rng.shuffle(&mut all);
        let mut s = Peer { owner: p.owner, state: IndexState::default() };
        for chunk in all.chunks(1 + rng.below(60)) {
            s.state.apply_delta(&p.owner, &freetalk_index_core::IndexDelta { records: chunk.to_vec() }).unwrap();
        }
        s.sync_from(&reference);
        prop_assert_eq!(s.state.encode(), reference.encode());
        prop_assert_eq!(s.state.moderate(&p.owner, &posts), want);
    }
}

#[test]
fn the_leftovers_example_shows_folds_a_capped_key_and_a_paged_close() {
    use freetalk_index_core::fixtures::*;
    let mut ex = example_index();
    let big = example_big_thread(20, 1100);
    let rec = add_example_leftovers(&mut ex, &big, MAX_SIGNER_RECORDS + 6);
    let ov = ex.owner.verifying_key();
    assert_eq!(rec.burst.len(), MAX_SIGNER_RECORDS + 6);
    assert_eq!(rec.capped.len(), 6);
    assert!(rec.folds.len() >= 16, "{} folds", rec.folds.len());
    assert_eq!(rec.pages.len(), 1);
    assert_eq!(ex.state.heads(), [rec.close].into());
    // Moderation records are judged with the posts (verdicts below), not
    // in the authority view.
    let mut posts = BoardPosts::default();
    posts
        .posts
        .insert(big.thread.clone(), Place::Category(None));
    for r in big.replies.iter().take(20) {
        posts
            .posts
            .insert(r.clone(), Place::Reply(big.thread.clone()));
    }
    let m = ex.state.moderate(&ov, &posts);
    assert_eq!(m.closed[&big.thread], (rec.close, big.replies.clone()));
    for id in rec.burst.iter().filter(|id| !rec.capped.contains(id)) {
        assert_eq!(m.verdicts.get(id), Some(&Ok(())));
    }
    for id in &rec.capped {
        assert_eq!(m.verdicts.get(id), Some(&Err(Reason::SignerCap)));
    }
    // A cheap one (no cap reached) folds too.
    let mut small = example_index();
    let r = add_example_leftovers(&mut small, &big, 70);
    assert!(r.capped.is_empty());
    assert!(!r.folds.is_empty());
}

#[test]
fn a_sealed_notice_and_a_sealed_title_take_effect_with_empty_text() {
    let (owner, _moderator, mut p) = closer();
    let mut posts = thread_posts(1);
    posts.categories.insert(cat(500), None);
    let room = Sealed::Room {
        version: 1,
        sealed: sealed_box(30),
    };
    let notice = p.write(
        &owner,
        IndexBody::Moderate {
            action: ModAction::Notice {
                post: cat(77),
                category: Some(cat(500)),
                text: String::new(),
                sealed_text: Some(room.clone()),
            },
            reason: ModReason::default(),
        },
    );
    let retitle = p.write(
        &owner,
        IndexBody::Moderate {
            action: ModAction::Retitle {
                post: cat(1),
                title: String::new(),
                sealed_title: Some(room),
            },
            reason: ModReason::sealed(
                ReasonCode::Abuse,
                Sealed::Epoch {
                    epoch: RecordId([3; 32]),
                    sealed: sealed_box(40),
                },
            ),
        },
    );
    let v = p.state.moderate(&p.owner, &posts);
    assert_eq!(v.notices[&cat(77)].0, notice.id());
    assert_eq!(v.titles[&cat(1)].0, retitle.id());
    // A plain notice with neither text withdraws it.
    p.write(
        &owner,
        IndexBody::Moderate {
            action: ModAction::Notice {
                post: cat(77),
                category: Some(cat(500)),
                text: String::new(),
                sealed_text: None,
            },
            reason: ModReason::default(),
        },
    );
    assert!(!p
        .state
        .moderate(&p.owner, &posts)
        .notices
        .contains_key(&cat(77)));
}

#[test]
fn subcategory_coverage_is_the_tree_at_the_records_position() {
    // A (100) and S (101). The room files S at the top level; an owner's
    // index record later moves S under A. A moderator scoped to A hides a
    // post in S before the move (ignored: S was not under A there) and
    // after it (takes effect). Then the owner moves S back out: the later
    // hide still stands, judged where it was written.
    let (owner, moderator) = (sk(1), sk(3));
    let mut p = Peer::new(&owner);
    p.write(
        &owner,
        IndexBody::Grant {
            principal: Principal::Key(key(&moderator)),
            powers: [Power::HidePosts].into(),
            categories: [cat(100)].into(),
        },
    );
    let mut posts = BoardPosts::default();
    posts.categories.insert(cat(100), None);
    posts.categories.insert(cat(101), None);
    posts.room_categories = posts.categories.clone();
    posts.posts.insert(cat(1), Place::Category(Some(cat(101))));
    posts.posts.insert(cat(2), Place::Category(Some(cat(101))));
    let hide = |p: &mut Peer, post: i64| {
        p.write(
            &moderator,
            IndexBody::Moderate {
                action: ModAction::Hide { post: cat(post) },
                reason: ModReason::default(),
            },
        )
        .id()
    };
    let early = hide(&mut p, 1);
    let mut under_a = content("S");
    under_a.parent_category_id = Some(cat(100));
    p.write(&owner, IndexBody::category(cat(101), Some(under_a)));
    let late = hide(&mut p, 2);
    p.write(&owner, IndexBody::category(cat(101), Some(content("S"))));
    // The reader's current tree has S at the top level again.
    let v = p.state.moderate(&p.owner, &posts);
    assert_eq!(
        v.verdicts.get(&early),
        Some(&Err(Reason::MissingPower(Power::HidePosts)))
    );
    assert_eq!(v.verdicts.get(&late), Some(&Ok(())));
    assert!(v.hidden.contains_key(&cat(2)) && !v.hidden.contains_key(&cat(1)));
}
