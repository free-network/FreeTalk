//! The authority rules on hand-built histories.

mod util;

use std::collections::BTreeSet;

use freetalk_index_core::fixtures::{self, example_index};
use freetalk_index_core::record::Kind;
use freetalk_index_core::{
    Frontier, GroupRole, IndexBody, IndexDelta, IndexError, IndexRecord, IndexState, Power,
    Principal, Reason,
};
use util::*;

fn admin_add(k: &ed25519_dalek::SigningKey) -> IndexBody {
    IndexBody::AdminAdd { key: key(k) }
}

fn category(n: i64, name: &str) -> IndexBody {
    IndexBody::Category {
        category: cat(n),
        content: Some(content(name)),
        layout: None,
        sealed: None,
    }
}

fn removal_of(p: &Peer, k: &ed25519_dalek::SigningKey) -> IndexBody {
    IndexBody::AdminRemove {
        key: key(k),
        frontier: Frontier {
            entries: p.state.heads_by(&[key(k)].into()),
            pages: BTreeSet::new(),
        },
    }
}

#[test]
fn backdating_after_revocation_is_ignored_and_earlier_history_survives() {
    let (owner, a) = (sk(1), sk(2));
    let mut p = Peer::new(&owner);
    p.write(&owner, admin_add(&a));
    let before = p.write(&a, category(1, "before"));
    let heads_before_removal = p.state.heads();
    let removal = p.write(&owner, removal_of(&p, &a));
    // The revoked admin writes on the heads it held before the removal.
    let backdated = p.sign_on(&a, heads_before_removal, category(2, "backdated"));
    p.apply(std::slice::from_ref(&backdated));
    // And on top of everything, too.
    let after = p.write(&a, category(3, "after"));

    assert!(
        p.holds(&backdated) && p.holds(&after),
        "stored, not rejected"
    );
    let v = p.view();
    assert_eq!(v.categories[&cat(1)].record, before.id());
    assert!(!v.categories.contains_key(&cat(2)));
    assert!(!v.categories.contains_key(&cat(3)));
    assert_eq!(v.ignored.get(&backdated.id()), Some(&Reason::Revoked));
    assert_eq!(v.ignored.get(&after.id()), Some(&Reason::Revoked));
    assert!(!v.ignored.contains_key(&removal.id()));
    assert!(v.admins.is_empty());
}

#[test]
fn mutual_concurrent_admin_revocation_ends_both() {
    let (owner, a, b) = (sk(1), sk(2), sk(3));
    let mut p = Peer::new(&owner);
    p.write(&owner, admin_add(&a));
    p.write(&owner, admin_add(&b));
    let heads = p.state.heads();
    let a_removes_b = p.sign_on(&a, heads.clone(), removal_of(&p, &b));
    let b_removes_a = p.sign_on(&b, heads, removal_of(&p, &a));
    p.apply(&[a_removes_b.clone(), b_removes_a.clone()]);
    let a_later = p.write(&a, category(1, "a"));
    let b_later = p.write(&b, category(2, "b"));

    let v = p.view();
    assert!(v.admins.is_empty(), "both revocations take effect");
    for r in [&a_removes_b, &b_removes_a] {
        assert!(!v.ignored.contains_key(&r.id()));
    }
    assert_eq!(v.ignored.get(&a_later.id()), Some(&Reason::Revoked));
    assert_eq!(v.ignored.get(&b_later.id()), Some(&Reason::Revoked));
}

#[test]
fn a_revoked_admin_cannot_revoke_after_seeing_its_revocation() {
    let (owner, a, b) = (sk(1), sk(2), sk(3));
    let mut p = Peer::new(&owner);
    p.write(&owner, admin_add(&a));
    p.write(&owner, admin_add(&b));
    p.write(&b, removal_of(&p, &a));
    let late = p.write(&a, removal_of(&p, &b));
    let v = p.view();
    assert_eq!(v.admins, [key(&b)].into());
    assert_eq!(v.ignored.get(&late.id()), Some(&Reason::Revoked));
}

#[test]
fn readding_after_removal_restores_the_admin() {
    let (owner, a) = (sk(1), sk(2));
    let mut p = Peer::new(&owner);
    p.write(&owner, admin_add(&a));
    p.write(&owner, removal_of(&p, &a));
    p.write(&owner, admin_add(&a));
    let r = p.write(&a, category(1, "back"));
    let v = p.view();
    assert_eq!(v.admins, [key(&a)].into());
    assert!(
        v.categories.contains_key(&cat(1)),
        "{:?}",
        v.ignored.get(&r.id())
    );
}

#[test]
fn pending_owner_record_applies_when_its_parent_arrives() {
    let owner = sk(1);
    let mut source = Peer::new(&owner);
    let first = source.write(&owner, category(1, "first"));
    let second = source.write(&owner, category(1, "second"));

    let mut p = Peer::new(&owner);
    p.apply(std::slice::from_ref(&second));
    assert!(p.holds(&second));
    let v = p.view();
    assert_eq!(v.pending, [second.id()].into());
    assert!(v.categories.is_empty());
    assert_eq!(p.state.summarize().pending, [second.id()].into());

    // A sync sends the missing parent, which the summary's pending list asks for.
    p.sync_from(&source.state);
    assert!(p.holds(&first));
    let v = p.view();
    assert!(v.pending.is_empty());
    assert_eq!(v.categories[&cat(1)].record, second.id());
    assert_eq!(p.state, source.state);
}

#[test]
fn non_owner_record_without_its_parents_is_skipped_then_accepted() {
    let (owner, a) = (sk(1), sk(2));
    let mut source = Peer::new(&owner);
    let add = source.write(&owner, admin_add(&a));
    let r = source.write(&a, category(1, "a"));

    let mut p = Peer::new(&owner);
    p.apply(std::slice::from_ref(&r));
    assert!(
        p.state.is_empty(),
        "unauthorized until its ancestry arrives"
    );
    p.apply(&[r.clone(), add]);
    assert!(p.holds(&r));
    assert_eq!(p.view().categories[&cat(1)].record, r.id());
}

#[test]
fn a_signer_nobody_named_is_not_stored() {
    let (owner, stranger) = (sk(1), sk(9));
    let mut p = Peer::new(&owner);
    p.write(&owner, category(1, "x"));
    let r = p.write(&stranger, category(2, "spam"));
    assert!(!p.holds(&r));
}

#[test]
fn named_signer_without_power_is_stored_and_ignored() {
    let (owner, a, m) = (sk(1), sk(2), sk(3));
    let mut p = Peer::new(&owner);
    p.write(&owner, admin_add(&a));
    p.write(
        &a,
        IndexBody::GroupCreate {
            name: "g".into(),
            owners: BTreeSet::new(),
            members: [Principal::Key(key(&m))].into(),
        },
    );
    let r = p.write(&m, category(1, "nope"));
    let add = p.write(&m, admin_add(&m));
    let v = p.view();
    assert_eq!(
        v.ignored.get(&r.id()),
        Some(&Reason::MissingPower(Power::ManageCategories))
    );
    assert_eq!(v.ignored.get(&add.id()), Some(&Reason::NotAuthorized));
}

fn group(
    p: &mut Peer,
    by: &ed25519_dalek::SigningKey,
    members: Vec<Principal>,
) -> freetalk_index_core::RecordId {
    p.write(
        by,
        IndexBody::GroupCreate {
            name: "g".into(),
            owners: BTreeSet::new(),
            members: members.into_iter().collect(),
        },
    )
    .id()
}

fn grant(p: &mut Peer, by: &ed25519_dalek::SigningKey, to: Principal, cats: &[i64]) -> IndexRecord {
    p.write(
        by,
        IndexBody::Grant {
            principal: to,
            powers: [Power::ManageCategories].into(),
            categories: cats.iter().map(|&c| cat(c)).collect(),
        },
    )
}

#[test]
fn nested_groups_carry_a_grant() {
    let (owner, k) = (sk(1), sk(5));
    let mut p = Peer::new(&owner);
    let inner = group(&mut p, &owner, vec![Principal::Key(key(&k))]);
    let outer = group(&mut p, &owner, vec![Principal::Group(inner)]);
    grant(&mut p, &owner, Principal::Group(outer), &[1]);
    let ok = p.write(&k, category(1, "in scope"));
    let out_of_scope = p.write(&k, category(2, "out of scope"));
    let v = p.view();
    assert_eq!(v.categories[&cat(1)].record, ok.id());
    assert_eq!(
        v.ignored.get(&out_of_scope.id()),
        Some(&Reason::MissingPower(Power::ManageCategories))
    );
    assert!(v.has_power(&key(&k), Power::ManageCategories, Some(&cat(1))));
    assert!(!v.has_power(&key(&k), Power::ManageCategories, Some(&cat(2))));
    assert!(!v.has_power(&key(&k), Power::PinPosts, Some(&cat(1))));
}

#[test]
fn group_cycles_terminate_and_admit_nobody() {
    let (owner, k) = (sk(1), sk(5));
    let mut p = Peer::new(&owner);
    let g1 = group(&mut p, &owner, vec![Principal::Key(key(&sk(6)))]);
    let g2 = group(&mut p, &owner, vec![Principal::Group(g1)]);
    p.write(
        &owner,
        IndexBody::GroupAdd {
            group: g1,
            principal: Principal::Group(g2),
            role: GroupRole::Member,
        },
    );
    // `k` is named (so its records are stored) but in neither group.
    grant(&mut p, &owner, Principal::Key(key(&sk(7))), &[]);
    p.write(
        &owner,
        IndexBody::GroupCreate {
            name: "names k".into(),
            owners: [Principal::Key(key(&k))].into(),
            members: BTreeSet::new(),
        },
    );
    grant(&mut p, &owner, Principal::Group(g2), &[]);
    let r = p.write(&k, category(1, "x"));
    let v = p.view();
    assert!(v.ignored.contains_key(&r.id()));
    assert!(!v.has_power(&key(&k), Power::ManageCategories, None));
    assert!(v.has_power(&key(&sk(6)), Power::ManageCategories, None));
}

#[test]
fn group_owners_manage_members_but_not_owners() {
    let (owner, go, m, x) = (sk(1), sk(2), sk(3), sk(4));
    let mut p = Peer::new(&owner);
    p.write(
        &owner,
        IndexBody::GroupCreate {
            name: "g".into(),
            owners: [Principal::Key(key(&go))].into(),
            members: BTreeSet::new(),
        },
    );
    let g = p.state.heads().into_iter().next().unwrap();
    let add_member = p.write(
        &go,
        IndexBody::GroupAdd {
            group: g,
            principal: Principal::Key(key(&m)),
            role: GroupRole::Member,
        },
    );
    let add_owner = p.write(
        &go,
        IndexBody::GroupAdd {
            group: g,
            principal: Principal::Key(key(&x)),
            role: GroupRole::Owner,
        },
    );
    let v = p.view();
    assert!(!v.ignored.contains_key(&add_member.id()));
    assert_eq!(v.ignored.get(&add_owner.id()), Some(&Reason::NotAuthorized));
    assert_eq!(v.groups[&g].members, [Principal::Key(key(&m))].into());
    assert_eq!(v.groups[&g].owners, [Principal::Key(key(&go))].into());

    // Removing the member ends its later records, not its earlier ones.
    grant(&mut p, &owner, Principal::Group(g), &[]);
    let early = p.write(&m, category(1, "early"));
    p.write(
        &go,
        IndexBody::GroupRemove {
            group: g,
            principal: Principal::Key(key(&m)),
            role: GroupRole::Member,
            frontier: Frontier {
                entries: p.state.heads_by(&[key(&m)].into()),
                pages: BTreeSet::new(),
            },
        },
    );
    let late = p.write(&m, category(2, "late"));
    let v = p.view();
    assert_eq!(v.categories[&cat(1)].record, early.id());
    assert_eq!(v.ignored.get(&late.id()), Some(&Reason::Revoked));
    assert!(v.groups[&g].members.is_empty());
}

#[test]
fn revoked_grant_keeps_earlier_records() {
    let (owner, k) = (sk(1), sk(2));
    let mut p = Peer::new(&owner);
    let g = grant(&mut p, &owner, Principal::Key(key(&k)), &[]);
    let early = p.write(&k, category(1, "early"));
    p.write(
        &owner,
        IndexBody::GrantRevoke {
            grant: g.id(),
            frontier: Frontier {
                entries: p.state.heads_by(&[key(&k)].into()),
                pages: BTreeSet::new(),
            },
        },
    );
    let late = p.write(&k, category(1, "late"));
    let v = p.view();
    assert_eq!(v.categories[&cat(1)].record, early.id());
    assert_eq!(v.ignored.get(&late.id()), Some(&Reason::Revoked));
    assert!(v.grants.is_empty());
}

#[test]
fn frontier_pages_extend_a_frontier() {
    let (owner, a) = (sk(1), sk(2));
    let mut p = Peer::new(&owner);
    p.write(&owner, admin_add(&a));
    let kept = p.write(&a, category(1, "kept"));
    let page = p.write(
        &owner,
        IndexBody::FrontierPage {
            entries: [kept.id()].into(),
        },
    );
    let removal = p.write(
        &owner,
        IndexBody::AdminRemove {
            key: key(&a),
            frontier: Frontier {
                entries: BTreeSet::new(),
                pages: [page.id()].into(),
            },
        },
    );
    let v = p.view();
    assert!(!v.ignored.contains_key(&removal.id()));
    assert_eq!(v.categories[&cat(1)].record, kept.id());

    // A page the removal does not list as a parent makes it malformed.
    let bad = p.write(
        &owner,
        IndexBody::AdminRemove {
            key: key(&a),
            frontier: Frontier {
                entries: BTreeSet::new(),
                pages: [page.id()].into(),
            },
        },
    );
    assert_eq!(p.view().ignored.get(&bad.id()), Some(&Reason::BadFrontier));
}

#[test]
fn concurrent_category_edits_resolve_by_highest_id_and_later_supersedes() {
    let owner = sk(1);
    let mut p = Peer::new(&owner);
    p.write(&owner, category(1, "base"));
    let heads = p.state.heads();
    let x = p.sign_on(&owner, heads.clone(), category(1, "x"));
    let y = p.sign_on(&owner, heads, category(1, "y"));
    p.apply(&[x.clone(), y.clone()]);
    assert_eq!(p.view().categories[&cat(1)].record, x.id().max(y.id()));
    let z = p.write(&owner, category(1, "z"));
    let lower = z.id().min(x.id()).min(y.id());
    assert_eq!(p.view().categories[&cat(1)].record, z.id(), "{lower:?}");
    p.write(
        &owner,
        IndexBody::Category {
            category: cat(1),
            content: None,
            layout: None,
            sealed: None,
        },
    );
    assert_eq!(p.view().categories[&cat(1)].content, None);
}

#[test]
fn per_kind_cap_drops_the_same_records_in_any_order() {
    let (owner, a) = (sk(1), sk(2));
    let mut source = Peer::new(&owner);
    let add = source.write(&owner, admin_add(&a));
    let cap = Kind::FrontierPage.cap();
    let mut chain = vec![add];
    for i in 0..cap + 3 {
        let r = source.sign_on(
            &a,
            [chain.last().unwrap().id()].into(),
            IndexBody::FrontierPage {
                entries: [freetalk_index_core::RecordId([i as u8; 32])].into(),
            },
        );
        chain.push(r);
    }
    let all = IndexState::from_records(&source.owner, chain.clone()).unwrap();
    assert_eq!(all.len(), 1 + cap);
    for r in &chain[cap + 1..] {
        assert!(!all.records().contains_key(&r.id()));
    }
    // Reverse order, one per delta, re-offered until nothing changes.
    let mut p = Peer::new(&owner);
    let mut todo: Vec<IndexRecord> = chain.iter().rev().cloned().collect();
    loop {
        let before = p.state.len();
        for r in &todo {
            p.apply(std::slice::from_ref(r));
        }
        todo.retain(|r| !p.holds(r));
        if p.state.len() == before {
            break;
        }
    }
    assert_eq!(p.state, all);
    // The owner is not capped.
    let owner_page = source.sign_on(
        &owner,
        all.heads(),
        IndexBody::FrontierPage {
            entries: [freetalk_index_core::RecordId([0xff; 32])].into(),
        },
    );
    p.apply(std::slice::from_ref(&owner_page));
    assert!(p.holds(&owner_page));
}

#[test]
fn only_what_a_record_decides_alone_is_an_error() {
    let (owner, a) = (sk(1), sk(2));
    let ov = owner.verifying_key();
    let mut r = IndexRecord::sign(&ov, BTreeSet::new(), category(1, "x"), &owner).unwrap();
    r.body = category(1, "tampered");
    let mut s = IndexState::default();
    assert!(matches!(
        s.apply_delta(&ov, &IndexDelta { records: vec![r] }),
        Err(IndexError::BadSignature(_))
    ));
    // Signed for another board.
    let other = IndexRecord::sign(
        &sk(8).verifying_key(),
        BTreeSet::new(),
        category(1, "x"),
        &owner,
    )
    .unwrap();
    assert!(s
        .apply_delta(
            &ov,
            &IndexDelta {
                records: vec![other]
            }
        )
        .is_err());

    let too_many: BTreeSet<_> = (0..65u8)
        .map(|i| freetalk_index_core::RecordId([i; 32]))
        .collect();
    assert_eq!(
        IndexRecord::sign(&ov, too_many, category(1, "x"), &a).unwrap_err(),
        IndexError::TooManyParents(65)
    );
    let long = IndexBody::GroupCreate {
        name: "x".repeat(200),
        owners: BTreeSet::new(),
        members: BTreeSet::new(),
    };
    assert!(matches!(
        IndexRecord::sign(&ov, BTreeSet::new(), long, &owner),
        Err(IndexError::Malformed(_))
    ));

    let big = IndexDelta {
        records: (0..freetalk_index_core::MAX_DELTA_RECORDS as i64 + 1)
            .map(|i| IndexRecord::sign(&ov, BTreeSet::new(), category(i, "x"), &owner).unwrap())
            .collect(),
    };
    assert!(matches!(
        s.apply_delta(&ov, &big),
        Err(IndexError::WorkBound(_))
    ));
    assert!(s.is_empty());
}

#[test]
fn validate_requires_a_canonical_state() {
    let (owner, a) = (sk(1), sk(2));
    let ov = owner.verifying_key();
    let mut p = Peer::new(&owner);
    let add = p.write(&owner, admin_add(&a));
    let r = p.write(&a, category(1, "x"));
    let bytes = p.state.encode();
    assert_eq!(IndexState::validate(&ov, &bytes).unwrap(), p.state);

    // A non-owner record without its ancestry: the storage rule drops it.
    let mut raw = Vec::new();
    ciborium::ser::into_writer(&vec![r.clone()], &mut raw).unwrap();
    assert!(matches!(
        IndexState::validate(&ov, &raw),
        Err(IndexError::NotCanonical(_))
    ));
    // Records out of id order.
    let mut recs = vec![add, r];
    recs.sort_by_key(|r| std::cmp::Reverse(r.id()));
    let mut raw = Vec::new();
    ciborium::ser::into_writer(&recs, &mut raw).unwrap();
    assert!(matches!(
        IndexState::validate(&ov, &raw),
        Err(IndexError::NotCanonical(_))
    ));
}

#[test]
fn the_example_index_shows_every_case() {
    let ex = example_index();
    let ov = ex.owner.verifying_key();
    let v = ex.state.materialize(&ov);
    assert_eq!(
        IndexState::validate(&ov, &ex.state.encode()).unwrap(),
        ex.state
    );
    assert_eq!(v.admins, [key(&ex.admin)].into());
    assert_eq!(v.groups.len(), 2);
    assert!(v.groups[&ex.moderators_group]
        .members
        .contains(&Principal::Group(ex.helpers_group)));
    assert!(v.grants.contains_key(&ex.scoped_grant) && v.grants.contains_key(&ex.board_grant));
    assert_eq!(v.categories[&ex.off_topic].record, ex.pre_revocation_record);
    assert_eq!(v.ignored.get(&ex.backdated_record), Some(&Reason::Revoked));
    assert!(!v.ignored.contains_key(&ex.revocation));
    assert_eq!(
        v.categories[&ex.announcements].record,
        ex.edited_category_record
    );
    assert_eq!(v.categories[&ex.general].record, ex.nested_edit_record);
    assert_eq!(v.pending, [ex.pending_record].into());
    assert_eq!(v.ignored.len(), 1);
    // The layout (phase 1c) follows the winning record.
    let layout = |c| v.categories[c].layout.clone().unwrap_or_default();
    assert!(layout(&ex.community_group).is_group && layout(&ex.archive_group).is_group);
    assert_eq!(
        layout(&ex.announcements).group,
        Some(ex.community_group.clone())
    );
    assert_eq!(
        (layout(&ex.announcements).order, layout(&ex.general).order),
        (Some(1), Some(2))
    );
    assert_eq!(layout(&ex.general).group, Some(ex.community_group.clone()));
    assert!(!v.categories.values().any(|c| c
        .layout
        .as_ref()
        .is_some_and(|l| l.group.as_ref() == Some(&ex.archive_group))));
    let parent = |c| {
        v.categories[c]
            .content
            .as_ref()
            .unwrap()
            .parent_category_id
            .clone()
    };
    assert_eq!(parent(&ex.retro), Some(ex.off_topic.clone()));
    assert_eq!(parent(&ex.off_topic), Some(ex.general.clone()));
    assert_eq!(
        parent(&ex.orphan),
        Some(fixtures::example_pending_category())
    );
    assert!(!v
        .categories
        .contains_key(&fixtures::example_pending_category()));
    assert!(
        v.has_power(&key(&ex.helper), Power::HidePosts, Some(&ex.off_topic)),
        "subcategory of General"
    );
    assert!(!v.has_power(&key(&ex.helper), Power::EditPosts, None));
    assert!(v.has_power(
        &key(&ex.moderator),
        Power::EditPosts,
        Some(&ex.announcements)
    ));
}
