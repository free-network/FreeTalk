//! Phase 5: restricted categories as their own rooms. The derived room key
//! (test vectors), the `CategoryRoom` record (golden vector, byte identity
//! of earlier records), who it counts for, supersession, the access and
//! deputy sets, the example data and order independence.
#![cfg(feature = "seal")]

mod util;

use std::collections::BTreeSet;

use freetalk_index_core::category_room::{category_room_key, CATEGORY_ROOM_CONTEXT};
use freetalk_index_core::fixtures::*;
use freetalk_index_core::{
    Frontier, GroupRole, IndexBody, IndexRecord, IndexState, Key, Kind, Principal, Reason, RecordId,
};
use proptest::prelude::*;
use util::Rng as XRng;
use util::*;

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Fixed vectors: a change here moves every restricted category's room.
#[test]
fn the_derived_room_key_has_fixed_test_vectors() {
    assert_eq!(CATEGORY_ROOM_CONTEXT, "freetalk category room v1");
    let k = category_room_key(&sk(1), &cat(42));
    assert_eq!(
        hex(k.verifying_key().as_bytes()),
        "7c88773871fe9078a3dcf21c45dc4729d0bf4711fe383843854026bcb4167753",
        "seed {}",
        hex(&k.to_bytes())
    );
    // The same as computing it by hand.
    let mut input = sk(1).to_bytes().to_vec();
    input.extend_from_slice(&42i64.to_le_bytes());
    assert_eq!(
        k.to_bytes(),
        blake3::derive_key("freetalk category room v1", &input)
    );
    let neg = category_room_key(&sk(2), &cat(-7));
    assert_eq!(
        hex(neg.verifying_key().as_bytes()),
        "a5050d2f112f19cef0e79266655119cf421ee7c9f36c13e6798fc837e60bf48f"
    );
}

#[test]
fn the_room_key_depends_on_the_owner_and_the_category() {
    let a = category_room_key(&sk(1), &cat(1)).verifying_key();
    assert_eq!(a, category_room_key(&sk(1), &cat(1)).verifying_key());
    assert_ne!(a, category_room_key(&sk(1), &cat(2)).verifying_key());
    assert_ne!(a, category_room_key(&sk(2), &cat(1)).verifying_key());
    assert_ne!(a, sk(1).verifying_key());
}

fn golden_category_room(moderators: Option<RecordId>) -> IndexRecord {
    let owner = sk(1);
    IndexRecord::sign(
        &owner.verifying_key(),
        [RecordId([7; 32])].into(),
        IndexBody::CategoryRoom {
            category: cat(9),
            room_owner_vk: key(&sk(3)),
            access: RecordId([5; 32]),
            moderators,
        },
        &owner,
    )
    .unwrap()
}

#[test]
fn category_room_record_golden_vector() {
    let r = golden_category_room(Some(RecordId([6; 32])));
    assert_eq!(hex(&r.encode()), "a467706172656e74738158200707070707070707070707070707070707070707070707070707070707070707667369676e657258208a88e3dd7409f195fd52db2d3cba5d72ca6709bf1d94121bf3748801b40f6f5c64626f6479a16c43617465676f7279526f6f6da46863617465676f7279096d726f6f6d5f6f776e65725f766b5820ed4928c628d1c2c6eae90338905995612959273a5c63f93636c14614ac8737d166616363657373582005050505050505050505050505050505050505050505050505050505050505056a6d6f64657261746f727358200606060606060606060606060606060606060606060606060606060606060606697369676e61747572655840cd89019a505b9669ca5f7fd9dcecc4ba59ee18f8deddd9cab8aca8a494ebbc2d9e2a3c0e018ae4da2ec22c6f66c88d2c0b5c93e5889c948ce2e21b5b95a41d02");
    assert_eq!(
        hex(&r.id().0),
        "10faeb6c0abc04d46b2ccfd173e370b010dbc4d11476bbc329d456615ae84192"
    );
    let decoded: IndexRecord = ciborium::de::from_reader(r.encode().as_slice()).unwrap();
    assert_eq!(decoded, r);
    // Without a moderator group the field is left out.
    let bare = golden_category_room(None);
    assert!(!hex(&bare.encode()).contains(&hex(b"moderators")));
    let decoded: IndexRecord = ciborium::de::from_reader(bare.encode().as_slice()).unwrap();
    assert_eq!(decoded, bare);
    assert_eq!(bare.body.kind(), Kind::CategoryRoom);
    assert!(Kind::ALL.contains(&Kind::CategoryRoom));
}

/// The owner, an admin, a group "Access" with `member`, a group "Mods" with
/// `moderator`.
struct Board {
    peer: Peer,
    owner: ed25519_dalek::SigningKey,
    admin: ed25519_dalek::SigningKey,
    access: RecordId,
    mods: RecordId,
}

fn board() -> Board {
    let owner = sk(1);
    let admin = sk(2);
    let mut peer = Peer::new(&owner);
    peer.write(&owner, IndexBody::AdminAdd { key: key(&admin) });
    let access = peer
        .write(
            &owner,
            IndexBody::GroupCreate {
                name: "Access".into(),
                owners: BTreeSet::new(),
                members: [Principal::Key(key(&sk(4)))].into(),
            },
        )
        .id();
    let mods = peer
        .write(
            &owner,
            IndexBody::GroupCreate {
                name: "Mods".into(),
                owners: BTreeSet::new(),
                members: [Principal::Key(key(&sk(5)))].into(),
            },
        )
        .id();
    Board {
        peer,
        owner,
        admin,
        access,
        mods,
    }
}

fn room_body(b: &Board, c: i64, room: &ed25519_dalek::SigningKey) -> IndexBody {
    IndexBody::CategoryRoom {
        category: cat(c),
        room_owner_vk: key(room),
        access: b.access,
        moderators: Some(b.mods),
    }
}

#[test]
fn only_the_owners_category_room_counts() {
    let mut b = board();
    let room = category_room_key(&b.owner, &cat(1));
    let by_admin = b.peer.write(&b.admin, room_body(&b, 1, &b.admin));
    let v = b.peer.view();
    assert!(b.peer.holds(&by_admin), "held: the admin is named");
    assert_eq!(v.ignored.get(&by_admin.id()), Some(&Reason::NotAuthorized));
    assert!(v.category_rooms.is_empty());
    let owners = b.peer.write(&b.owner, room_body(&b, 1, &room));
    let v = b.peer.view();
    let c = &v.category_rooms[&cat(1)];
    assert_eq!(c.record, owners.id());
    assert_eq!(c.room_owner, key(&room));
    assert_eq!(v.category_of_room(&key(&room)), Some(&cat(1)));
    // Members: the access group, the admin and the moderator group; the
    // board owner is the room's owner, not a member.
    assert_eq!(
        v.category_room_members(&cat(1)),
        [key(&sk(2)), key(&sk(4)), key(&sk(5))].into()
    );
    assert_eq!(
        v.category_room_deputies(&cat(1)),
        [key(&sk(2)), key(&sk(5))].into()
    );
    assert!(v.category_room_members(&cat(2)).is_empty());
}

#[test]
fn a_key_nobody_named_cannot_store_a_category_room() {
    let mut b = board();
    let stranger = sk(9);
    let r = b
        .peer
        .sign_on(&stranger, b.peer.state.heads(), room_body(&b, 1, &stranger));
    b.peer.apply(std::slice::from_ref(&r));
    assert!(!b.peer.holds(&r));
}

#[test]
fn groups_must_be_in_the_records_past() {
    let mut b = board();
    let room = category_room_key(&b.owner, &cat(1));
    let unknown = b.peer.write(
        &b.owner,
        IndexBody::CategoryRoom {
            category: cat(1),
            room_owner_vk: key(&room),
            access: RecordId([1; 32]),
            moderators: None,
        },
    );
    // A record that is not a group.
    let not_group = b.peer.write(
        &b.owner,
        IndexBody::CategoryRoom {
            category: cat(2),
            room_owner_vk: key(&room),
            access: b.access,
            moderators: Some(unknown.id()),
        },
    );
    let v = b.peer.view();
    assert_eq!(v.ignored.get(&unknown.id()), Some(&Reason::UnknownTarget));
    assert_eq!(v.ignored.get(&not_group.id()), Some(&Reason::UnknownTarget));
    assert!(v.category_rooms.is_empty());
}

#[test]
fn a_later_record_supersedes_and_concurrent_ones_resolve_by_id() {
    let mut b = board();
    let room = category_room_key(&b.owner, &cat(1));
    let first = b.peer.write(&b.owner, room_body(&b, 1, &room));
    let second = b.peer.write(
        &b.owner,
        IndexBody::CategoryRoom {
            category: cat(1),
            room_owner_vk: key(&room),
            access: b.mods,
            moderators: None,
        },
    );
    let v = b.peer.view();
    assert_eq!(v.category_rooms[&cat(1)].record, second.id());
    assert!(!v.ignored.contains_key(&first.id()));
    // Two concurrent records: the higher id wins.
    let heads = b.peer.state.heads();
    let x = b
        .peer
        .sign_on(&b.owner, heads.clone(), room_body(&b, 2, &room));
    let y = b.peer.sign_on(
        &b.owner,
        heads,
        IndexBody::CategoryRoom {
            category: cat(2),
            room_owner_vk: key(&room),
            access: b.mods,
            moderators: None,
        },
    );
    b.peer.apply(&[x.clone(), y.clone()]);
    assert_eq!(
        b.peer.view().category_rooms[&cat(2)].record,
        x.id().max(y.id())
    );
}

#[test]
fn removing_a_member_from_the_access_group_takes_them_out() {
    let mut b = board();
    let room = category_room_key(&b.owner, &cat(1));
    b.peer.write(&b.owner, room_body(&b, 1, &room));
    let frontier = Frontier {
        entries: b.peer.state.heads_by(&[key(&sk(4))].into()),
        pages: BTreeSet::new(),
    };
    b.peer.write(
        &b.admin,
        IndexBody::GroupRemove {
            group: b.access,
            principal: Principal::Key(key(&sk(4))),
            role: GroupRole::Member,
            frontier,
        },
    );
    assert!(!b
        .peer
        .view()
        .category_room_members(&cat(1))
        .contains(&key(&sk(4))));
}

#[test]
fn the_example_restricted_categories() {
    let mut ex = example_index();
    let removed = key(&sk(0x31));
    let input = ExampleCategoryRoomsInput {
        restricted: cat(2001),
        empty: cat(2002),
        access: [key(&ex.moderator), key(&ex.helper)].into(),
        moderators: [key(&ex.moderator)].into(),
        removed,
    };
    let rooms = add_example_category_rooms(&mut ex, &input);
    let ov = ex.owner.verifying_key();
    let v = ex.state.materialize(&ov);
    assert_eq!(v.category_rooms.len(), 2);
    assert_eq!(v.category_rooms[&cat(2001)].record, rooms.room_record);
    assert_eq!(
        v.category_rooms[&cat(2001)].room_owner,
        Key(rooms.room_key.verifying_key())
    );
    assert_eq!(
        rooms.room_key.to_bytes(),
        category_room_key(&ex.owner, &cat(2001)).to_bytes()
    );
    assert_eq!(
        v.ignored.get(&rooms.ignored_record),
        Some(&Reason::NotAuthorized)
    );
    let members = v.category_room_members(&cat(2001));
    assert!(!members.contains(&removed), "removed from access");
    assert!(members.contains(&key(&ex.helper)) && members.contains(&key(&ex.admin)));
    assert_eq!(
        v.category_room_members(&cat(2002)),
        [key(&ex.admin)].into(),
        "the empty one: the admins only"
    );
    // The earlier records encode as before: the fixture's state round-trips.
    let again = IndexState::validate(&ov, &ex.state.encode()).unwrap();
    assert_eq!(again, ex.state);
}

/// Random owner/admin histories of groups, removals and category rooms.
fn history(ops: &[(u8, u8, u8)]) -> (ed25519_dalek::SigningKey, Vec<IndexRecord>) {
    let owner = sk(1);
    let admin = sk(2);
    let mut peers = [Peer::new(&owner), Peer::new(&owner), Peer::new(&owner)];
    let mut all = Vec::new();
    let first = peers[0].write(&owner, IndexBody::AdminAdd { key: key(&admin) });
    all.push(first.clone());
    for p in &mut peers[1..] {
        p.apply(std::slice::from_ref(&first));
    }
    for (n, &(a, b, c)) in ops.iter().enumerate() {
        let i = a as usize % 3;
        if b % 5 == 0 {
            let j = (i + 1) % 3;
            let from = peers[j].state.clone();
            peers[i].sync_from(&from);
            continue;
        }
        let who = if c % 3 == 0 { &admin } else { &owner };
        let view = peers[i].view();
        let groups: Vec<RecordId> = view.groups.keys().copied().collect();
        let target = key(&sk(3 + c % 4));
        let body = match b % 4 {
            1 => IndexBody::GroupCreate {
                name: format!("g{n}"),
                owners: BTreeSet::new(),
                members: [Principal::Key(target)].into(),
            },
            2 if !groups.is_empty() => IndexBody::GroupRemove {
                group: groups[c as usize % groups.len()],
                principal: Principal::Key(target),
                role: GroupRole::Member,
                frontier: Frontier {
                    entries: peers[i].state.heads_by(&[target].into()),
                    pages: BTreeSet::new(),
                },
            },
            _ if !groups.is_empty() => IndexBody::CategoryRoom {
                category: cat((c % 3) as i64),
                room_owner_vk: key(&category_room_key(&owner, &cat((c % 3) as i64))),
                access: groups[a as usize % groups.len()],
                moderators: (c % 2 == 0).then(|| groups[b as usize % groups.len()]),
            },
            _ => continue,
        };
        let parents = peers[i].state.heads();
        let Ok(r) = IndexRecord::sign(&owner.verifying_key(), parents, body, who) else {
            continue;
        };
        peers[i].apply(std::slice::from_ref(&r));
        if peers[i].holds(&r) {
            all.push(r);
        }
    }
    (owner, all)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    /// Category rooms and their member sets are a function of the record
    /// set: any delivery order and partition ends in the same bytes and view.
    #[test]
    fn category_rooms_are_independent_of_delivery_order(
        ops in prop::collection::vec(any::<(u8, u8, u8)>(), 1..80),
        seed in 1u64..,
    ) {
        let (owner, all) = history(&ops);
        let ov = owner.verifying_key();
        let full = IndexState::from_records(&ov, all.clone()).unwrap();
        let view = full.materialize(&ov);
        let mut rng = XRng(seed);
        let mut shuffled = all.clone();
        rng.shuffle(&mut shuffled);
        let parts = 1 + rng.below(4);
        let mut peers = vec![Peer::new(&owner); parts];
        for r in &shuffled {
            peers[rng.below(parts)].apply(std::slice::from_ref(r));
        }
        let mut acc = peers.pop().unwrap();
        for p in &peers {
            acc.state.merge(&ov, &p.state).unwrap();
        }
        acc.sync_from(&full);
        prop_assert_eq!(acc.state.encode(), full.encode());
        let got = acc.view();
        prop_assert_eq!(&got, &view);
        for c in 0..3 {
            prop_assert_eq!(
                got.category_room_members(&cat(c)),
                view.category_room_members(&cat(c))
            );
        }
        // Only the owner's records ever take effect.
        for c in view.category_rooms.values() {
            prop_assert_eq!(full.records()[&c.record].signer, Key(ov));
        }
    }
}

#[test]
fn random_histories_cover_phase5() {
    let mut rng = XRng(5);
    let ops: Vec<(u8, u8, u8)> = (0..200)
        .map(|_| {
            let r = rng.next().to_le_bytes();
            (r[0], r[1], r[2])
        })
        .collect();
    let (owner, all) = history(&ops);
    let ov = owner.verifying_key();
    let state = IndexState::from_records(&ov, all).unwrap();
    let v = state.materialize(&ov);
    assert!(!v.category_rooms.is_empty());
    assert!(v.ignored.values().any(|r| *r == Reason::NotAuthorized));
}
