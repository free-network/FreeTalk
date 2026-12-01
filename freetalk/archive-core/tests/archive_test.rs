//! The archive's rules: what is held (authorization, listing, tombstones,
//! revocation frontiers, caps), merge laws and order independence, the
//! archivist's planner (idempotent, rollover, revived threads, purges),
//! and the wire format's golden vectors.

use std::collections::{BTreeMap, BTreeSet};

use ed25519_dalek::SigningKey;
use freenet_scaffold::util::FastHash;
use freetalk_archive_core::archivist::{Archivist, Limits, Slot};
use freetalk_archive_core::fixtures::*;
use freetalk_archive_core::{
    digest_of, ArchiveBatch, ArchiveDelta, ArchiveParamsV1, ArchiveState, ArchiveSummary,
    BatchBody, Digest, Entry, Ignored,
};
use freetalk_index_core::{ArchiveHead, IndexRecord};
use proptest::prelude::*;
use river_core::room_state::member::MemberId;
use river_core::room_state::message::{AuthorizedMessageV1, MessageId, RoomMessageBody};
use river_core::ChatRoomStateV1;

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn cat(n: i64) -> MessageId {
    MessageId(FastHash(n))
}

struct World {
    board: Board,
    alice: SigningKey,
    bob: SigningKey,
    category: MessageId,
}

fn world() -> World {
    let mut board = Board::new(sk(1));
    let (alice, bob) = (sk(2), sk(3));
    let owner = board.owner.clone();
    board.invite(&owner, alice.clone());
    board.invite(&alice, bob.clone());
    World {
        board,
        alice,
        bob,
        category: cat(100),
    }
}

/// A room holding `threads` threads of `replies` replies each, in the world's
/// category, with a small message cap.
fn room(w: &World, threads: usize, replies: usize, cap: usize) -> ChatRoomStateV1 {
    let mut r = ChatRoomStateV1::default();
    r.configuration.configuration.max_recent_messages = cap;
    r.members.members = w.board.members.iter().map(|(_, m)| m.clone()).collect();
    r.member_info.member_info = vec![
        w.board.member_info(&w.alice, "Alice"),
        w.board.member_info(&w.bob, "Bob"),
    ];
    let mut t = 1_000;
    for i in 0..threads {
        t += 10;
        let root = w.board.sign(
            &w.alice,
            t,
            post(&format!("Thread {i}"), "first post", &w.category),
        );
        let root_id = root.id();
        r.recent_messages.messages.push(root);
        for j in 0..replies {
            t += 1;
            r.recent_messages.messages.push(w.board.sign(
                &w.bob,
                t,
                post("", &format!("reply {j}"), &root_id),
            ));
        }
    }
    r.recent_messages.messages.sort_by_key(|m| m.order_key());
    r
}

fn owner_archivist(w: &World) -> Archivist<'_> {
    Archivist {
        board_owner: w.board.owner.verifying_key(),
        room_owner: w.board.owner.verifying_key(),
        fixed_category: None,
        signer: &w.board.owner,
        grant: None,
        authority: Vec::new(),
        categories: [w.category.clone()].into(),
        limits: Limits::default(),
    }
}

fn apply_plan(
    w: &World,
    held: &mut BTreeMap<Slot, ArchiveState>,
    plan: &freetalk_archive_core::archivist::Plan,
) {
    for (slot, d) in &plan.writes {
        let p = ArchiveParamsV1::new(w.board.owner.verifying_key(), slot.0.clone(), slot.1);
        held.entry(slot.clone())
            .or_default()
            .apply_delta(&p, d)
            .expect("the plan applies");
    }
}

fn params(w: &World, seg: u32) -> ArchiveParamsV1 {
    ArchiveParamsV1::new(w.board.owner.verifying_key(), Some(w.category.clone()), seg)
}

#[test]
fn the_archivist_copies_threads_and_is_idempotent() {
    let w = world();
    let r = room(&w, 3, 2, 10);
    let a = owner_archivist(&w);
    let mut held = BTreeMap::new();
    let plan = a.plan(&r, &held, &PublicReader, &BTreeSet::new(), false);
    // 9 messages >= 80% of 10: the oldest 9 - 6 = 3 are in danger, which
    // are thread 0's three messages.
    assert_eq!(plan.threads.len(), 1, "{plan:?}");
    assert_eq!(plan.messages, 3);
    apply_plan(&w, &mut held, &plan);
    let seg1 = &held[&(Some(w.category.clone()), 1)];
    assert_eq!(seg1.messages.len(), 3);
    assert_eq!(seg1.members.len(), 2, "bob's chain: bob and alice");
    assert_eq!(seg1.member_info.len(), 2);
    let index = held[&(Some(w.category.clone()), 0)].view();
    let h = index.headers.values().next().unwrap();
    assert_eq!(h.replies, 2);
    assert_eq!(h.segments, [1].into());
    // Again: nothing to do.
    assert!(a
        .plan(&r, &held, &PublicReader, &BTreeSet::new(), false)
        .is_empty());
    // Forced: the other two threads.
    let plan = a.plan(&r, &held, &PublicReader, &BTreeSet::new(), true);
    assert_eq!(plan.threads.len(), 2);
    apply_plan(&w, &mut held, &plan);
    assert!(a
        .plan(&r, &held, &PublicReader, &BTreeSet::new(), true)
        .is_empty());
    // Every state the planner made is canonical.
    for (slot, s) in &held {
        let p = ArchiveParamsV1::new(w.board.owner.verifying_key(), slot.0.clone(), slot.1);
        ArchiveState::validate(&p, &s.encode()).expect("canonical");
    }
}

#[test]
fn a_full_segment_is_sealed_and_the_next_one_used() {
    let w = world();
    let r = room(&w, 4, 3, 100);
    let mut a = owner_archivist(&w);
    a.limits.segment_messages = 6;
    let mut held = BTreeMap::new();
    let plan = a.plan(&r, &held, &PublicReader, &BTreeSet::new(), true);
    apply_plan(&w, &mut held, &plan);
    assert!(plan.sealed >= 2, "{plan:?}");
    let s1 = held[&(Some(w.category.clone()), 1)].view();
    assert_eq!(s1.sealed, Some(2));
    assert_eq!(s1.used_messages, 6);
    let total: usize = held
        .iter()
        .filter(|((_, s), _)| *s > 0)
        .map(|(_, a)| a.messages.len())
        .sum();
    assert_eq!(total, 16);
    // A revived thread: a new reply lands in the newest segment.
    let mut r2 = r.clone();
    let root = r2
        .recent_messages
        .messages
        .iter()
        .find(|m| PublicReader.title_text(m) == "Thread 0")
        .unwrap()
        .id();
    r2.recent_messages
        .messages
        .push(w.board.sign(&w.bob, 9_000, post("", "late reply", &root)));
    let plan = a.plan(&r2, &held, &PublicReader, &BTreeSet::new(), true);
    assert_eq!(plan.messages, 1);
    apply_plan(&w, &mut held, &plan);
    let h = held[&(Some(w.category.clone()), 0)].view().headers[&root].clone();
    assert!(h.segments.len() >= 2, "the header lists the extra segment");
    assert_eq!(h.replies, 4);
}

trait TitleText {
    fn title_text(&self, m: &AuthorizedMessageV1) -> String;
}
impl TitleText for PublicReader {
    fn title_text(&self, m: &AuthorizedMessageV1) -> String {
        use freetalk_archive_core::archivist::Reader;
        match self.title(m, None) {
            river_core::room_state::privacy::SealedBytes::Public { value } => {
                String::from_utf8(value).unwrap()
            }
            _ => String::new(),
        }
    }
}

#[test]
fn a_purge_tombstones_the_body_and_removes_the_header() {
    let w = world();
    let r = room(&w, 2, 1, 100);
    let a = owner_archivist(&w);
    let mut held = BTreeMap::new();
    let plan = a.plan(&r, &held, &PublicReader, &BTreeSet::new(), true);
    apply_plan(&w, &mut held, &plan);
    let root = r.recent_messages.messages[0].id();
    let purged: BTreeSet<MessageId> = [root.clone()].into();
    let plan = a.plan(&r, &held, &PublicReader, &purged, false);
    assert_eq!(plan.tombstones, 1);
    apply_plan(&w, &mut held, &plan);
    let s1 = &held[&(Some(w.category.clone()), 1)];
    assert!(!s1.messages.contains_key(&root));
    assert!(s1.view().tombstones.contains(&root));
    assert!(held[&(Some(w.category.clone()), 0)].view().headers[&root].removed);
    assert!(a.plan(&r, &held, &PublicReader, &purged, false).is_empty());
    // The tombstoned message cannot come back.
    let mut s = s1.clone();
    s.apply_delta(
        &params(&w, 1),
        &ArchiveDelta {
            messages: vec![r.recent_messages.messages[0].clone()],
            ..Default::default()
        },
    )
    .unwrap();
    assert!(!s.messages.contains_key(&root));
}

/// A message no admitted batch lists (a backdated post by a member, an
/// edited copy) is never held, whoever pushes it.
#[test]
fn unlisted_or_altered_messages_are_not_held() {
    let w = world();
    let r = room(&w, 1, 1, 100);
    let a = owner_archivist(&w);
    let mut held = BTreeMap::new();
    let plan = a.plan(&r, &held, &PublicReader, &BTreeSet::new(), true);
    apply_plan(&w, &mut held, &plan);
    let p = params(&w, 1);
    let mut s = held[&(Some(w.category.clone()), 1)].clone();
    let before = s.clone();
    let backdated = w
        .board
        .sign(&w.bob, 5, post("", "I was here first", &cat(100)));
    s.apply_delta(
        &p,
        &ArchiveDelta {
            messages: vec![backdated],
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(s, before);
    // A batch by a key with no grant: held nowhere, reported.
    let rogue = ArchiveBatch::sign(&p, None, None, BatchBody::Seal { next: 9 }, &w.bob).unwrap();
    let ignored = s
        .apply_delta(
            &p,
            &ArchiveDelta {
                batches: vec![rogue.clone()],
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(ignored.get(&rogue.id()), Some(&Ignored::NotAuthorized));
    assert_eq!(s, before);
    // A forged batch signature is an error.
    let mut forged = rogue;
    forged.signature.0[0] ^= 1;
    assert!(s
        .apply_delta(
            &p,
            &ArchiveDelta {
                batches: vec![forged],
                ..Default::default()
            },
        )
        .is_err());
    // A batch for another segment's shape (headers in a segment) is malformed.
    assert!(ArchiveBatch::sign(
        &p,
        None,
        None,
        BatchBody::Headers {
            headers: BTreeMap::new()
        },
        &w.board.owner
    )
    .is_err());
}

/// A granted archivist writes; after the owner revokes the grant, its batches
/// at or below the frontier still count and later ones are ignored, in any
/// order.
#[test]
fn a_revoked_archivists_later_batches_are_ignored() {
    let w = world();
    let g = grant(&w.board.owner, &w.alice);
    let mut a = owner_archivist(&w);
    a.signer = &w.alice;
    a.grant = Some(g.id());
    a.authority = vec![g.clone()];
    let r1 = room(&w, 1, 1, 100);
    let mut held = BTreeMap::new();
    let plan = a.plan(&r1, &held, &PublicReader, &BTreeSet::new(), true);
    apply_plan(&w, &mut held, &plan);
    let slot = (Some(w.category.clone()), 1);
    let head = held[&slot]
        .head_of(&freetalk_index_core::Key(w.alice.verifying_key()))
        .unwrap();
    // The owner revokes with that head as the frontier.
    let rv = revoke(
        &w.board.owner,
        g.id(),
        [ArchiveHead {
            category: Some(w.category.clone()),
            segment: 1,
            batch: head,
        }]
        .into(),
    );
    // Meanwhile alice archives another thread (not seen by the owner).
    let mut r2 = r1.clone();
    let extra = room(&w, 2, 1, 100);
    r2.recent_messages
        .messages
        .extend(extra.recent_messages.messages.iter().skip(2).cloned());
    let later = a.plan(&r2, &held, &PublicReader, &BTreeSet::new(), true);
    assert!(later.messages > 0);
    let mut s = held[&slot].clone();
    let p = params(&w, 1);
    s.apply_delta(&p, &later.writes[&slot]).unwrap();
    let n_before = s.messages.len();
    let ignored = s
        .apply_delta(
            &p,
            &ArchiveDelta {
                authority: vec![rv.clone()],
                ..Default::default()
            },
        )
        .unwrap();
    assert!(ignored.values().any(|i| *i == Ignored::Revoked));
    assert_eq!(s.messages.len(), 2, "the first thread stays");
    assert!(n_before > 2);
    // The other order: revocation first, then the later batch.
    let mut t = held[&slot].clone();
    t.apply_delta(
        &p,
        &ArchiveDelta {
            authority: vec![rv],
            ..Default::default()
        },
    )
    .unwrap();
    t.apply_delta(&p, &later.writes[&slot]).unwrap();
    assert_eq!(t, s);
}

/// A member record that no batch lists cannot displace the listed one.
#[test]
fn an_unlisted_member_record_cannot_displace_a_listed_one() {
    let w = world();
    let r = room(&w, 1, 1, 100);
    let a = owner_archivist(&w);
    let mut held = BTreeMap::new();
    let plan = a.plan(&r, &held, &PublicReader, &BTreeSet::new(), true);
    apply_plan(&w, &mut held, &plan);
    let mut s = held[&(Some(w.category.clone()), 1)].clone();
    let before = s.clone();
    // Alice "re-invites" bob's id under the same key: a different record.
    let other = river_core::room_state::member::AuthorizedMember::new(
        river_core::room_state::member::Member {
            owner_member_id: w.board.owner_id(),
            invited_by: MemberId::from(&w.board.owner.verifying_key()),
            member_vk: w.bob.verifying_key(),
        },
        &w.board.owner,
    );
    s.apply_delta(
        &params(&w, 1),
        &ArchiveDelta {
            members: vec![other],
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(s, before);
}

#[test]
fn validate_refuses_non_canonical_states() {
    let w = world();
    let r = room(&w, 1, 1, 100);
    let a = owner_archivist(&w);
    let mut held = BTreeMap::new();
    let plan = a.plan(&r, &held, &PublicReader, &BTreeSet::new(), true);
    apply_plan(&w, &mut held, &plan);
    let p = params(&w, 1);
    let s = held[&(Some(w.category.clone()), 1)].clone();
    ArchiveState::validate(&p, &s.encode()).unwrap();
    // Wrong parameters: another segment or another owner.
    assert!(ArchiveState::validate(&params(&w, 2), &s.encode()).is_err());
    let other = ArchiveParamsV1::new(sk(9).verifying_key(), Some(w.category.clone()), 1);
    assert!(ArchiveState::validate(&other, &s.encode()).is_err());
    // A message nothing lists.
    let mut bad = s.clone();
    let m = w.board.sign(&w.alice, 3, post("", "x", &cat(100)));
    bad.messages.insert(m.id(), m);
    assert!(ArchiveState::validate(&p, &bad.encode()).is_err());
    // A member nothing needs.
    let mut bad = s.clone();
    let (k, m) = w.board.members[0].clone();
    let _ = k;
    bad.members.clear();
    bad.members.insert(m.member.id(), m);
    assert!(ArchiveState::validate(&p, &bad.encode()).is_err());
    // An empty state is valid.
    ArchiveState::validate(&p, &ArchiveState::default().encode()).unwrap();
}

#[test]
fn caps_admit_batches_in_chain_order() {
    let w = world();
    let p = params(&w, 1);
    // Owner batches listing one message each until the message cap.
    let mut s = ArchiveState::default();
    let mut prev = None;
    let mut batches = Vec::new();
    for i in 0..(freetalk_archive_core::MAX_BATCHES + 3) {
        let b = ArchiveBatch::sign(
            &p,
            prev,
            None,
            BatchBody::Messages {
                messages: [(
                    cat(i as i64),
                    Entry {
                        digest: Digest([0; 16]),
                        len: 10,
                    },
                )]
                .into(),
                members: BTreeMap::new(),
            },
            &w.board.owner,
        )
        .unwrap();
        prev = Some(b.id());
        batches.push(b);
    }
    let first_over = batches[freetalk_archive_core::MAX_BATCHES].id();
    let last = batches.last().unwrap().id();
    let ignored = s
        .merge(
            &p,
            &ArchiveState {
                batches: batches.iter().map(|b| (b.id(), b.clone())).collect(),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(s.batches.len(), freetalk_archive_core::MAX_BATCHES);
    assert_eq!(ignored.get(&first_over), Some(&Ignored::OverCap));
    assert_eq!(
        ignored.get(&last),
        Some(&Ignored::Waiting),
        "after one over the cap"
    );
}

/// Two archivists, a revocation, a purge and messages, delivered to a
/// replica in random orders and partitions (deltas and whole states), end
/// in the same bytes; merge is commutative and idempotent.
fn scenario() -> (World, Vec<ArchiveDelta>) {
    let w = world();
    let g = grant(&w.board.owner, &w.alice);
    let mut deltas = Vec::new();
    let r = room(&w, 3, 2, 100);
    let mut held = BTreeMap::new();
    let owner = owner_archivist(&w);
    let plan = owner.plan(
        &room(&w, 1, 2, 100),
        &held,
        &PublicReader,
        &BTreeSet::new(),
        true,
    );
    apply_plan(&w, &mut held, &plan);
    deltas.extend(plan.writes.into_values());
    let mut alice = owner_archivist(&w);
    alice.signer = &w.alice;
    alice.grant = Some(g.id());
    alice.authority = vec![g.clone()];
    let plan = alice.plan(&r, &held, &PublicReader, &BTreeSet::new(), true);
    apply_plan(&w, &mut held, &plan);
    deltas.extend(plan.writes.into_values());
    let purged: BTreeSet<MessageId> = [r.recent_messages.messages[1].id()].into();
    let plan = owner.plan(&r, &held, &PublicReader, &purged, false);
    deltas.extend(plan.writes.into_values());
    deltas.push(ArchiveDelta {
        authority: vec![revoke(&w.board.owner, g.id(), BTreeSet::new())],
        ..Default::default()
    });
    (w, deltas)
}

fn split(d: &ArchiveDelta) -> Vec<ArchiveDelta> {
    let mut out = Vec::new();
    for r in &d.authority {
        out.push(ArchiveDelta {
            authority: vec![r.clone()],
            ..Default::default()
        });
    }
    for b in &d.batches {
        out.push(ArchiveDelta {
            batches: vec![b.clone()],
            ..Default::default()
        });
    }
    out.push(ArchiveDelta {
        members: d.members.clone(),
        member_info: d.member_info.clone(),
        messages: d.messages.clone(),
        ..Default::default()
    });
    out
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]
    #[test]
    fn any_delivery_order_ends_in_the_same_state(seed in any::<u64>()) {
        let (w, deltas) = scenario();
        let p = params(&w, 1);
        let slot_deltas: Vec<ArchiveDelta> = deltas.iter().flat_map(split).collect();
        // Reference: everything at once, as one whole state.
        let mut reference = ArchiveState::default();
        let mut all = ArchiveDelta::default();
        for d in &slot_deltas {
            all.authority.extend(d.authority.iter().cloned());
            all.batches.extend(d.batches.iter().cloned());
            all.members.extend(d.members.iter().cloned());
            all.member_info.extend(d.member_info.iter().cloned());
            all.messages.extend(d.messages.iter().cloned());
        }
        // Only what belongs to segment 1 applies there; others are malformed
        // for it, so filter by trying each piece.
        let fits = |d: &ArchiveDelta| d.batches.iter().all(|b| b.check(&p).is_ok());
        all.batches.retain(|b| b.check(&p).is_ok());
        reference.apply_delta(&p, &all).unwrap();
        // Random order, delivered twice (a waiting record arrives again).
        let mut order: Vec<&ArchiveDelta> = slot_deltas.iter().filter(|d| fits(d)).collect();
        let mut x = seed | 1;
        for i in (1..order.len()).rev() {
            x ^= x << 13; x ^= x >> 7; x ^= x << 17;
            order.swap(i, (x as usize) % (i + 1));
        }
        let mut a = ArchiveState::default();
        let mut b = ArchiveState::default();
        let half = order.len() / 2;
        for (i, d) in order.iter().chain(order.iter()).enumerate() {
            if i % order.len() < half { a.apply_delta(&p, d).unwrap(); } else { b.apply_delta(&p, d).unwrap(); }
        }
        // Merge the two partitions both ways.
        let mut ab = a.clone();
        ab.merge(&p, &b).unwrap();
        let mut ba = b.clone();
        ba.merge(&p, &a).unwrap();
        prop_assert_eq!(ab.encode(), ba.encode());
        // Idempotence.
        let mut aa = ab.clone();
        aa.merge(&p, &ab).unwrap();
        prop_assert_eq!(aa.encode(), ab.encode());
        // Equals delivering everything at once (once both partitions saw the
        // records they wait on, which the second pass guarantees).
        let mut full = ab.clone();
        full.apply_delta(&p, &all).unwrap();
        prop_assert_eq!(full.encode(), reference.encode());
        // Summary/delta sync converges.
        let mut c = ArchiveState::default();
        for _ in 0..10 {
            match reference.delta(&c.summarize()) {
                Some(d) => { c.apply_delta(&p, &d).unwrap(); }
                None => break,
            }
        }
        prop_assert_eq!(c.encode(), reference.encode());
    }
}

#[test]
fn golden_vectors() {
    let w = world();
    let p = params(&w, 1);
    assert_eq!(
        hex(&p.encode()),
        "a46870726f746f636f6c016b626f6172645f6f776e657258208a88e3dd7409f195fd52db2d3cba5d72ca6709bf1d94121bf3748801b40f6f5c6863617465676f72791864677365676d656e7401"
    );
    let b = ArchiveBatch::sign(
        &p,
        None,
        None,
        BatchBody::Messages {
            messages: [(
                cat(7),
                Entry {
                    digest: Digest([1; 16]),
                    len: 42,
                },
            )]
            .into(),
            members: [(MemberId(FastHash(9)), Digest([2; 16]))].into(),
        },
        &w.board.owner,
    )
    .unwrap();
    assert_eq!(hex(&b.encode()), "a56470726576f6656772616e74f6667369676e657258208a88e3dd7409f195fd52db2d3cba5d72ca6709bf1d94121bf3748801b40f6f5c64626f6479a1684d65737361676573a2686d65737361676573a107a2666469676573745001010101010101010101010101010101636c656e182a676d656d62657273a1095002020202020202020202020202020202697369676e61747572655840f8e35db24b24b3a21ed4ae48c8f2a1127317d8dbd29b006986d7e63fa45a06771acd9bf6d3da4e86a43de8a4d58bb2e52d3682ecab06a8bae54636f157d90f08");
    assert_eq!(
        hex(&b.id().0),
        "c33b7c7d2f9c120267c8d78c9d9295a25d8b19eacfab027cead0a9dfbddcff5e"
    );
    let mut out = Vec::new();
    ciborium::ser::into_writer(&ArchiveSummary::default(), &mut out).unwrap();
    assert_eq!(hex(&out), "a569617574686f7269747980676261746368657380676d656d62657273806b6d656d6265725f696e666fa0686d6573736167657380");
    // A digest is a 17-byte CBOR byte string.
    assert_eq!(freetalk_archive_core::encode(&Digest([0xff; 16])).len(), 17);
    assert_eq!(digest_of(&1u8), Digest::of_bytes(&[1]));
    let _ = RoomMessageBody::public(String::new());
    let _: Option<IndexRecord> = None;
}
