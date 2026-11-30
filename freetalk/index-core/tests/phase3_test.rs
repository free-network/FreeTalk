//! Phase 3: key epochs (rotation, the chain, a removed member cut off),
//! approvals, warnings, suspensions, report resolutions, the example data,
//! byte identity of older records and order independence.
#![cfg(feature = "seal")]

mod util;

use std::collections::BTreeSet;

use ed25519_dalek::SigningKey;
use freetalk_index_core::fixtures::*;
use freetalk_index_core::seal::{
    derive_epoch_key, epoch_public, next_epoch, open, open_from, seal, seal_to, wrap, Keyring,
};
use freetalk_index_core::{
    Bytes, CategoryLayout, EpochScope, Frontier, IndexBody, IndexRecord, IndexState, Key,
    MemberAction, ModAction, ModReason, Power, Principal, Reason, ReasonCode, RecordId,
    ReportAction,
};
use proptest::prelude::*;
use util::Rng as XRng;
use util::*;

const MODS: EpochScope = EpochScope::Moderators;

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn reason(text: &str) -> ModReason {
    ModReason::new(ReasonCode::Other, text)
}

/// Owner (1), an admin (2), a moderator (3) with `HidePosts` on the board,
/// a member (4) nobody granted anything.
fn board() -> (
    SigningKey,
    SigningKey,
    SigningKey,
    SigningKey,
    Peer,
    RecordId,
) {
    let (owner, admin, moderator, member) = (sk(1), sk(2), sk(3), sk(4));
    let mut p = Peer::new(&owner);
    p.write(&owner, IndexBody::AdminAdd { key: key(&admin) });
    let grant = p
        .write(
            &admin,
            IndexBody::Grant {
                principal: Principal::Key(key(&moderator)),
                powers: [Power::HidePosts].into(),
                categories: BTreeSet::new(),
            },
        )
        .id();
    // The member is named (a grant without HidePosts), so it may write.
    p.write(
        &owner,
        IndexBody::Grant {
            principal: Principal::Key(key(&member)),
            powers: [Power::PinPosts].into(),
            categories: [cat(9)].into(),
        },
    );
    (owner, admin, moderator, member, p, grant)
}

fn rotate(p: &mut Peer, by: &SigningKey, seed: u8) -> RecordId {
    let view = p.view();
    let ring = Keyring::open(&p.state, &view, by);
    let epoch = view.current_epoch(&MODS).map_or(0, |(_, e)| e.epoch + 1);
    let key = derive_epoch_key(&[seed; 32], &MODS, epoch);
    let body = next_epoch(&view, MODS, &key, &ring);
    p.write(by, body).id()
}

#[test]
fn an_epoch_reaches_the_moderators_and_a_removed_one_cannot_open_the_next() {
    let (owner, admin, moderator, member, mut p, grant) = board();
    let e0 = rotate(&mut p, &owner, 10);
    let v = p.view();
    assert!(v.ignored.is_empty(), "{:?}", v.ignored);
    assert_eq!(v.current_epoch(&MODS).unwrap().0, e0);
    assert_eq!(
        v.epochs[&MODS][&e0].recipients,
        [key(&owner), key(&admin), key(&moderator)].into()
    );
    assert!(!v.needs_rotation(&MODS));
    assert_eq!(v.sealable_epoch(&MODS), Some(e0));
    let k0 = *Keyring::open(&p.state, &v, &moderator).get(&e0).unwrap();
    assert!(Keyring::open(&p.state, &v, &member).keys.is_empty());
    let old_report = seal(&k0, b"sealed before the removal");

    // The moderator's grant is revoked: the epoch still reaches them, so
    // nothing may be sealed to it and it needs a rotation.
    let entries = p.state.heads_by(&[key(&moderator)].into());
    p.write(
        &admin,
        IndexBody::GrantRevoke {
            grant,
            frontier: Frontier {
                entries,
                pages: BTreeSet::new(),
            },
        },
    );
    let v = p.view();
    assert!(v.needs_rotation(&MODS));
    assert_eq!(v.sealable_epoch(&MODS), None);

    let e1 = rotate(&mut p, &admin, 11);
    let v = p.view();
    assert!(v.ignored.is_empty(), "{:?}", v.ignored);
    assert_eq!(v.epochs[&MODS][&e1].epoch, 1);
    assert_eq!(v.epochs[&MODS][&e1].chain, [e0].into());
    assert_eq!(v.sealable_epoch(&MODS), Some(e1));
    assert!(!v.needs_rotation(&MODS));

    let removed = Keyring::open(&p.state, &v, &moderator);
    assert!(removed.get(&e0).is_some(), "the old epoch stays theirs");
    assert!(removed.get(&e1).is_none(), "the next one does not");
    let owners = Keyring::open(&p.state, &v, &owner);
    let k1 = *owners.get(&e1).unwrap();
    assert_eq!(owners.get(&e0), Some(&k0), "the chain leads back");
    let new_report = seal(&k1, b"sealed after the rotation");
    assert_eq!(open(&k0, &new_report), None);
    // A member who holds no epoch seals a report to the current one.
    let public = v.epochs[&MODS][&e1].public;
    let (eph, boxed) = seal_to(&public, &member, b"a report");
    assert_eq!(open_from(&k1, &eph, &boxed).unwrap(), b"a report");
    assert_eq!(open_from(&k0, &eph, &boxed), None, "nor by the old epoch");
    let (eph2, _) = seal_to(&public, &member, b"another report");
    assert_ne!(eph, eph2, "a fresh ephemeral per report");
    assert_eq!(
        open(owners.get(&e0).unwrap(), &old_report).unwrap(),
        b"sealed before the removal"
    );
    // A later joiner reads the old report through the chain.
    p.write(
        &admin,
        IndexBody::Grant {
            principal: Principal::Key(key(&member)),
            powers: [Power::HidePosts].into(),
            categories: BTreeSet::new(),
        },
    );
    let v = p.view();
    assert!(v.needs_rotation(&MODS));
    assert_eq!(v.sealable_epoch(&MODS), Some(e1), "a joiner leaks nothing");
    let e2 = rotate(&mut p, &owner, 12);
    let v = p.view();
    let joiner = Keyring::open(&p.state, &v, &member);
    assert!(joiner.get(&e2).is_some() && joiner.get(&e1).is_some());
    assert_eq!(
        open(joiner.get(&e0).unwrap(), &old_report).unwrap(),
        b"sealed before the removal"
    );
}

#[test]
fn an_epoch_concurrent_with_a_removal_is_rotated_away() {
    let (owner, admin, moderator, _member, mut p, grant) = board();
    let before = p.state.heads();
    let entries = p.state.heads_by(&[key(&moderator)].into());
    p.write(
        &owner,
        IndexBody::GrantRevoke {
            grant,
            frontier: Frontier {
                entries,
                pages: BTreeSet::new(),
            },
        },
    );
    // The admin, not having seen the revocation, wraps to the moderator.
    let k = derive_epoch_key(&[3; 32], &MODS, 0);
    let body = IndexBody::KeyEpoch {
        scope: MODS,
        epoch: 0,
        public: Bytes(epoch_public(&k).to_vec()),
        wraps: [&owner, &admin, &moderator]
            .iter()
            .map(|s| (key(s), wrap(&k, &key(s))))
            .collect(),
        chain: Default::default(),
    };
    let r = p.sign_on(&admin, before, body);
    p.apply(std::slice::from_ref(&r));
    // Its basis is its causal past, where the moderator still was one: it
    // takes effect, but it reaches a removed key, so nothing may be sealed
    // to it and the next writer rotates.
    let v = p.view();
    assert!(!v.ignored.contains_key(&r.id()));
    assert_eq!(v.current_epoch(&MODS).unwrap().0, r.id());
    assert!(v.needs_rotation(&MODS));
    assert_eq!(v.sealable_epoch(&MODS), None);
    let e1 = rotate(&mut p, &owner, 4);
    let v = p.view();
    assert_eq!(v.sealable_epoch(&MODS), Some(e1));
    assert!(Keyring::open(&p.state, &v, &moderator).get(&e1).is_none());
}

#[test]
fn epoch_authority_and_basis() {
    let (owner, admin, moderator, member, mut p, _) = board();
    let k = derive_epoch_key(&[5; 32], &MODS, 0);
    let to = |ks: &[&SigningKey]| ks.iter().map(|s| (key(s), wrap(&k, &key(s)))).collect();
    let epoch = |wraps, epoch, chain| IndexBody::KeyEpoch {
        scope: MODS,
        epoch,
        public: Bytes(epoch_public(&k).to_vec()),
        wraps,
        chain,
    };
    // A moderator who is not an admin may not publish one.
    let by_mod = p.write(&moderator, epoch(to(&[&moderator]), 0, Default::default()));
    // Wrapped to a non-moderator: ignored, even from the owner.
    let outsider = p.write(&owner, epoch(to(&[&owner, &member]), 0, Default::default()));
    // Numbered wrongly.
    let misnumbered = p.write(&owner, epoch(to(&[&owner]), 3, Default::default()));
    let good = p.write(&admin, epoch(to(&[&owner, &admin]), 0, Default::default()));
    // Chained to something that is not an epoch.
    let bad_chain = p.write(
        &owner,
        epoch(
            to(&[&owner]),
            1,
            [(by_mod.parents[0], seal(&k, &[0; 32]))].into(),
        ),
    );
    let v = p.view();
    assert_eq!(v.ignored.get(&by_mod.id()), Some(&Reason::NotAuthorized));
    assert_eq!(v.ignored.get(&outsider.id()), Some(&Reason::BadEpoch));
    assert_eq!(v.ignored.get(&misnumbered.id()), Some(&Reason::BadEpoch));
    assert_eq!(v.ignored.get(&bad_chain.id()), Some(&Reason::BadEpoch));
    assert!(!v.ignored.contains_key(&good.id()));
    assert_eq!(v.epochs[&MODS].len(), 1);
    // Not wrapped to the moderator: a rotation is due.
    assert!(v.needs_rotation(&MODS));

    // A group's epoch: its owners may publish one, wrapped to its members.
    let g = p
        .write(
            &admin,
            IndexBody::GroupCreate {
                name: "Reviewers".into(),
                owners: [Principal::Key(key(&moderator))].into(),
                members: [Principal::Key(key(&member))].into(),
            },
        )
        .id();
    let scope = EpochScope::Group(g);
    let gk = derive_epoch_key(&[6; 32], &scope, 0);
    let ok = p.write(
        &moderator,
        IndexBody::KeyEpoch {
            scope,
            epoch: 0,
            public: Bytes(epoch_public(&gk).to_vec()),
            wraps: [(key(&member), wrap(&gk, &key(&member)))].into(),
            chain: Default::default(),
        },
    );
    let not_member = p.write(
        &moderator,
        IndexBody::KeyEpoch {
            scope,
            epoch: 0,
            public: Bytes(epoch_public(&gk).to_vec()),
            wraps: [(key(&moderator), wrap(&gk, &key(&moderator)))].into(),
            chain: Default::default(),
        },
    );
    let v = p.view();
    assert!(!v.ignored.contains_key(&ok.id()));
    assert_eq!(v.ignored.get(&not_member.id()), Some(&Reason::BadEpoch));
    assert!(!v.needs_rotation(&scope));
    let ring = Keyring::open(&p.state, &v, &member);
    assert_eq!(ring.get(&ok.id()), Some(&gk));
}

#[test]
fn warnings_suspensions_and_resolutions() {
    let (owner, admin, moderator, member, mut p, grant) = board();
    let m4 = key(&member);
    let warn = p.write(
        &moderator,
        IndexBody::Member {
            action: MemberAction::Warn { member: m4 },
            reason: reason("Be nice"),
        },
    );
    let by_member = p.write(
        &member,
        IndexBody::Member {
            action: MemberAction::Warn {
                member: key(&admin),
            },
            reason: reason("Members cannot warn"),
        },
    );
    let mod_suspends = p.write(
        &moderator,
        IndexBody::Member {
            action: MemberAction::Suspend {
                member: m4,
                until: 10,
            },
            reason: reason("Moderators do not ban"),
        },
    );
    let suspend = p.write(
        &admin,
        IndexBody::Member {
            action: MemberAction::Suspend {
                member: m4,
                until: 1_000,
            },
            reason: reason("A week"),
        },
    );
    let report = cat(500);
    let resolve = p.write(
        &moderator,
        IndexBody::Resolve {
            report: report.clone(),
            resolved: true,
            action: ReportAction::Warned,
            links: [warn.id()].into(),
            reason: reason("Warned"),
        },
    );
    let bad_link = p.write(
        &moderator,
        IndexBody::Resolve {
            report: cat(501),
            resolved: true,
            action: ReportAction::Other,
            links: [RecordId([9; 32])].into(),
            reason: reason("Unknown link"),
        },
    );
    let v = p.view();
    assert_eq!(v.warnings.keys().collect::<Vec<_>>(), [&warn.id()]);
    assert_eq!(v.ignored.get(&by_member.id()), Some(&Reason::NotAuthorized));
    assert_eq!(
        v.ignored.get(&mod_suspends.id()),
        Some(&Reason::NotAuthorized)
    );
    assert_eq!(v.suspensions[&m4].record, suspend.id());
    assert!(matches!(
        v.suspensions[&m4].action,
        MemberAction::Suspend { until: 1_000, .. }
    ));
    assert_eq!(v.resolutions[&report].record, resolve.id());
    assert_eq!(v.ignored.get(&bad_link.id()), Some(&Reason::UnknownTarget));

    // Reopen, then lift; the revoked moderator's later resolution is ignored.
    p.write(
        &admin,
        IndexBody::Resolve {
            report: report.clone(),
            resolved: false,
            action: ReportAction::NoAction,
            links: BTreeSet::new(),
            reason: reason("Reopened"),
        },
    );
    p.write(
        &owner,
        IndexBody::Member {
            action: MemberAction::Lift { member: m4 },
            reason: reason("Served"),
        },
    );
    let entries = p.state.heads_by(&[key(&moderator)].into());
    p.write(
        &owner,
        IndexBody::GrantRevoke {
            grant,
            frontier: Frontier {
                entries,
                pages: BTreeSet::new(),
            },
        },
    );
    let late = p.write(
        &moderator,
        IndexBody::Resolve {
            report: report.clone(),
            resolved: true,
            action: ReportAction::NoAction,
            links: BTreeSet::new(),
            reason: reason("After revocation"),
        },
    );
    let v = p.view();
    assert!(!v.resolutions[&report].resolved);
    assert!(v.suspensions.is_empty());
    assert_eq!(v.ignored.get(&late.id()), Some(&Reason::Revoked));
    assert_eq!(
        v.warnings.len(),
        1,
        "a warning stands after its signer goes"
    );
}

/// The example data (sample board, example builds) shows every phase 3 state.
#[test]
fn the_example_phase3_shows_every_state() {
    let mut ex = example_index();
    let posts = ExamplePosts::fixed();
    let trent = example_trash_moderator();
    let rec = add_example_moderation(&mut ex, &trent, &posts);
    let outsider = Key(sk(0xB0).verifying_key());
    let helper = ex.helper.clone();
    let epochs = add_example_epochs(&mut ex, &outsider);
    let input = ExamplePhase3Input {
        moderated: cat(3000),
        moderated_content: example_category("Introductions", None),
        pending: cat(3001),
        approved: cat(3002),
        rejected: cat(3003),
        resolved_report: cat(3100),
        resolved_link: Some(rec.notice),
        open_report: cat(3101),
        warned: outsider,
        suspended_due: Key(sk(0xB1).verifying_key()),
        due_until: 100,
        suspended_later: Key(sk(0xB2).verifying_key()),
        later_until: u64::MAX / 2,
    };
    let p3 = add_example_phase3(&mut ex, &trent, &input);
    let ov = ex.owner.verifying_key();
    let mut board_posts = example_board_posts();
    board_posts.categories.insert(input.moderated.clone(), None);
    for p in [&input.pending, &input.approved, &input.rejected] {
        board_posts.posts.insert(
            p.clone(),
            freetalk_index_core::Place::Category(Some(input.moderated.clone())),
        );
    }
    let (a, v) = ex.state.materialize_board(&ov, &board_posts);

    // Epochs before and after the removal; ignored ones.
    assert_eq!(a.current_epoch(&MODS).unwrap().0, epochs.new_epoch);
    assert!(!a.needs_rotation(&MODS));
    assert_eq!(
        a.ignored.get(&epochs.unauthorized_epoch),
        Some(&Reason::NotAuthorized)
    );
    assert_eq!(a.ignored.get(&epochs.bad_epoch), Some(&Reason::BadEpoch));
    assert!(a.epochs[&MODS][&epochs.old_epoch]
        .recipients
        .contains(&Key(helper.verifying_key())));
    let hers = Keyring::open(&ex.state, &a, &helper);
    assert_eq!(hers.get(&epochs.old_epoch), Some(&epochs.old_key));
    assert_eq!(hers.get(&epochs.new_epoch), None);
    let owners = Keyring::open(&ex.state, &a, &ex.owner);
    assert_eq!(owners.get(&epochs.new_epoch), Some(&epochs.new_key));
    assert_eq!(owners.get(&epochs.old_epoch), Some(&epochs.old_key));

    // Approval queue.
    let cat_view = &a.categories[&input.moderated];
    assert!(cat_view.layout.as_ref().unwrap().moderated);
    assert_eq!(v.verdicts[&p3.approve], Ok(()));
    assert_eq!(v.verdicts[&p3.reject], Ok(()));
    assert_eq!(
        v.verdicts[&p3.unauthorized_approve],
        Err(Reason::MissingPower(Power::ManageTrash))
    );
    assert!(v.approved.contains_key(&input.approved));
    assert!(v.rejected.contains_key(&input.rejected));
    assert!(!v.approved.contains_key(&input.pending));

    // Warnings, suspensions, resolutions.
    assert_eq!(a.warnings.keys().collect::<Vec<_>>(), [&p3.warning]);
    assert_eq!(
        a.ignored.get(&p3.unauthorized_warning),
        Some(&Reason::Revoked)
    );
    assert_eq!(a.suspensions.len(), 2);
    assert_eq!(
        a.ignored.get(&p3.unauthorized_suspension),
        Some(&Reason::NotAuthorized)
    );
    assert_eq!(a.resolutions[&input.resolved_report].record, p3.resolution);
    assert_eq!(
        a.resolutions[&input.resolved_report].links,
        [rec.notice].into()
    );
    assert_eq!(
        a.ignored.get(&p3.unauthorized_resolution),
        Some(&Reason::Revoked)
    );
    assert!(!a.resolutions.contains_key(&input.open_report));
    assert!(a.ignored.get(&p3.moderated_category).is_none());
}

/// Records written before phase 3 keep their bytes and ids: a layout
/// without `moderated` leaves the field out, and the new kinds are pinned.
#[test]
fn older_records_encode_as_before_and_new_kinds_are_pinned() {
    let owner = sk(1);
    let layout = CategoryLayout {
        order: Some(2),
        ..Default::default()
    };
    let mut bytes = Vec::new();
    ciborium::ser::into_writer(&layout, &mut bytes).unwrap();
    // {"order": 2}, as phase 1c wrote it.
    assert_eq!(hex(&bytes), "a1656f7264657202");
    let moderated = CategoryLayout {
        moderated: true,
        ..Default::default()
    };
    let mut bytes = Vec::new();
    ciborium::ser::into_writer(&moderated, &mut bytes).unwrap();
    assert_eq!(hex(&bytes), "a1696d6f64657261746564f5");

    let warn = IndexRecord::sign(
        &owner.verifying_key(),
        BTreeSet::new(),
        IndexBody::Member {
            action: MemberAction::Warn {
                member: key(&sk(2)),
            },
            reason: ModReason::new(ReasonCode::Spam, ""),
        },
        &owner,
    )
    .unwrap();
    assert_eq!(
        hex(&warn.id().0),
        GOLDEN_WARN_ID,
        "the Member record's encoding moved"
    );
    let approve = IndexRecord::sign(
        &owner.verifying_key(),
        BTreeSet::new(),
        IndexBody::Moderate {
            action: ModAction::Approve { post: cat(1) },
            reason: ModReason::default(),
        },
        &owner,
    )
    .unwrap();
    assert_eq!(hex(&approve.id().0), GOLDEN_APPROVE_ID);
}

const GOLDEN_WARN_ID: &str = "ca901e827dafae7b24ed37bd110d4c5104825be4aa16e277f4dd3773f6e0a491";
const GOLDEN_APPROVE_ID: &str = "6cb9d1cf3ac5688ac7a871dfd84a34e369a5f7f4f383c5dda45b724769a7b31a";

/// Random three-replica histories with admins, grants, revocations,
/// rotations, warnings, suspensions and resolutions.
fn history(ops: &[(u8, u8, u8)]) -> (SigningKey, Vec<IndexRecord>) {
    let owner = sk(1);
    let signers: Vec<SigningKey> = (1..=5).map(sk).collect();
    let mut base = Peer::new(&owner);
    for s in &signers[1..] {
        // Everyone named, so everyone may write.
        base.write(
            &owner,
            IndexBody::Grant {
                principal: Principal::Key(key(s)),
                powers: [Power::PinPosts].into(),
                categories: [cat(9)].into(),
            },
        );
    }
    let mut peers = vec![base.clone(); 3];
    let mut all: Vec<IndexRecord> = base.state.records().values().cloned().collect();
    for (n, &(op, a, x)) in ops.iter().enumerate() {
        let i = (a % 3) as usize;
        let who = &signers[(a / 3) as usize % signers.len()];
        let target = &signers[x as usize % signers.len()];
        let view = peers[i].view();
        let body = match op % 9 {
            0 => {
                let j = (x % 3) as usize;
                if i != j {
                    let other = peers[j].state.clone();
                    peers[i]
                        .state
                        .merge(&owner.verifying_key(), &other)
                        .unwrap();
                }
                continue;
            }
            1 => IndexBody::AdminAdd { key: key(target) },
            2 => IndexBody::AdminRemove {
                key: key(target),
                frontier: Frontier {
                    entries: peers[i].state.heads_by(&[key(target)].into()),
                    pages: BTreeSet::new(),
                },
            },
            3 => IndexBody::Grant {
                principal: Principal::Key(key(target)),
                powers: [Power::HidePosts].into(),
                categories: BTreeSet::new(),
            },
            4 => {
                let Some((&grant, _)) = view
                    .grants
                    .iter()
                    .find(|(_, g)| g.powers.contains(&Power::HidePosts))
                else {
                    continue;
                };
                let keys = match view.grants[&grant].principal {
                    Principal::Key(k) => [k].into(),
                    Principal::Group(_) => BTreeSet::new(),
                };
                IndexBody::GrantRevoke {
                    grant,
                    frontier: Frontier {
                        entries: peers[i].state.heads_by(&keys),
                        pages: BTreeSet::new(),
                    },
                }
            }
            5 | 6 => {
                let ring = Keyring::open(&peers[i].state, &view, who);
                let k = derive_epoch_key(&[n as u8; 32], &MODS, n as u32);
                next_epoch(&view, MODS, &k, &ring)
            }
            7 => IndexBody::Member {
                action: match x % 3 {
                    0 => MemberAction::Warn {
                        member: key(target),
                    },
                    1 => MemberAction::Suspend {
                        member: key(target),
                        until: x as u64,
                    },
                    _ => MemberAction::Lift {
                        member: key(target),
                    },
                },
                reason: reason("note"),
            },
            _ => IndexBody::Resolve {
                report: cat((x % 4) as i64),
                resolved: x % 2 == 0,
                action: ReportAction::ALL[x as usize % ReportAction::ALL.len()],
                links: BTreeSet::new(),
                reason: reason("resolution"),
            },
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

    /// Epochs, member notes and resolutions are a function of the record
    /// set; every epoch that took effect reaches only keys that were
    /// moderators at its position, and the keyrings agree in every order.
    #[test]
    fn phase3_is_independent_of_delivery_order(
        ops in prop::collection::vec(any::<(u8, u8, u8)>(), 1..90),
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
        prop_assert_eq!(acc.view(), view.clone());
        for s in (1..=5).map(sk) {
            prop_assert_eq!(
                Keyring::open(&acc.state, &view, &s),
                Keyring::open(&full, &view, &s)
            );
            // A key opens an epoch only if wrapped to it or chained from one.
            let ring = Keyring::open(&full, &view, &s);
            for id in ring.keys.keys() {
                let reached = view.epochs[&MODS][id].recipients.contains(&key(&s))
                    || view.epochs[&MODS]
                        .iter()
                        .any(|(j, e)| e.chain.contains(id) && ring.keys.contains_key(j));
                prop_assert!(reached);
            }
        }
    }
}

#[test]
fn random_histories_cover_phase3() {
    let mut rng = XRng(11);
    let ops: Vec<(u8, u8, u8)> = (0..300)
        .map(|_| {
            let r = rng.next().to_le_bytes();
            (r[0], r[1], r[2])
        })
        .collect();
    let (owner, all) = history(&ops);
    let ov = owner.verifying_key();
    let state = IndexState::from_records(&ov, all).unwrap();
    let v = state.materialize(&ov);
    let epochs = v.epochs.get(&MODS).map_or(0, |m| m.len());
    assert!(epochs > 3, "{epochs} epochs took effect");
    assert!(
        v.epochs[&MODS].values().any(|e| !e.chain.is_empty()),
        "a chained epoch"
    );
    assert!(!v.warnings.is_empty() && !v.resolutions.is_empty());
    assert!(v
        .ignored
        .values()
        .any(|r| *r == Reason::BadEpoch || *r == Reason::Revoked));
}
