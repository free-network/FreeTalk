//! Moderation records (phase 2): each action, authority at the record's
//! position (scope, revocation, missing power), supersession, concurrent
//! moves, place loops, and order independence on random histories.

mod util;

use std::collections::BTreeSet;

use ed25519_dalek::SigningKey;
use freetalk_index_core::{
    BoardPosts, Frontier, IndexBody, IndexRecord, IndexState, ModAction, ModReason, ModerationView,
    Place, Power, Principal, Reason, ReasonCode, RecordId,
};
use proptest::prelude::*;
use river_core::room_state::message::MessageId;
use util::Rng as XRng;
use util::*;

fn m(n: i64) -> MessageId {
    cat(n)
}

fn reason() -> ModReason {
    ModReason::new(ReasonCode::Housekeeping, "test")
}

fn moderate(action: ModAction) -> IndexBody {
    IndexBody::Moderate {
        action,
        reason: reason(),
    }
}

// Categories: A (100) with child A1 (101), B (102).
const A: i64 = 100;
const A1: i64 = 101;
const B: i64 = 102;
// Posts: T1 in A1 with replies R1 <- R2, T2 in B, T3 in A, T4 at the root.
const T1: i64 = 1;
const R1: i64 = 11;
const R2: i64 = 12;
const T2: i64 = 2;
const T3: i64 = 3;
const T4: i64 = 4;

fn posts() -> BoardPosts {
    let mut b = BoardPosts::default();
    b.categories.insert(m(A), None);
    b.categories.insert(m(A1), Some(m(A)));
    b.categories.insert(m(B), None);
    b.posts.insert(m(T1), Place::Category(Some(m(A1))));
    b.posts.insert(m(R1), Place::Reply(m(T1)));
    b.posts.insert(m(R2), Place::Reply(m(R1)));
    b.posts.insert(m(T2), Place::Category(Some(m(B))));
    b.posts.insert(m(T3), Place::Category(Some(m(A))));
    b.posts.insert(m(T4), Place::Category(None));
    b
}

/// owner 1, admin 2, moderator 3 (a "Mods" group scoped to A: pin, hide,
/// close, move), trasher 4 (`ManageTrash` on the board), editor 5
/// (`EditPosts` in B).
struct Board {
    owner: SigningKey,
    admin: SigningKey,
    moderator: SigningKey,
    trasher: SigningKey,
    editor: SigningKey,
    peer: Peer,
    trash_grant: RecordId,
}

fn board() -> Board {
    let (owner, admin, moderator, trasher, editor) = (sk(1), sk(2), sk(3), sk(4), sk(5));
    let mut peer = Peer::new(&owner);
    peer.write(&owner, IndexBody::AdminAdd { key: key(&admin) });
    let mods = peer
        .write(
            &admin,
            IndexBody::GroupCreate {
                name: "Mods".into(),
                owners: BTreeSet::new(),
                members: [Principal::Key(key(&moderator))].into(),
            },
        )
        .id();
    peer.write(
        &admin,
        IndexBody::Grant {
            principal: Principal::Group(mods),
            powers: [
                Power::PinPosts,
                Power::HidePosts,
                Power::ClosePosts,
                Power::MovePosts,
            ]
            .into(),
            categories: [m(A)].into(),
        },
    );
    let trash_grant = peer
        .write(
            &owner,
            IndexBody::Grant {
                principal: Principal::Key(key(&trasher)),
                powers: [Power::ManageTrash].into(),
                categories: BTreeSet::new(),
            },
        )
        .id();
    peer.write(
        &owner,
        IndexBody::Grant {
            principal: Principal::Key(key(&editor)),
            powers: [Power::EditPosts].into(),
            categories: [m(B)].into(),
        },
    );
    Board {
        owner,
        admin,
        moderator,
        trasher,
        editor,
        peer,
        trash_grant,
    }
}

impl Board {
    fn act(&mut self, who: &SigningKey, action: ModAction) -> RecordId {
        let k = who.clone();
        self.peer.write(&k, moderate(action)).id()
    }

    fn act_on(
        &mut self,
        who: &SigningKey,
        parents: BTreeSet<RecordId>,
        action: ModAction,
    ) -> RecordId {
        let r = self.peer.sign_on(who, parents, moderate(action));
        self.peer.apply(std::slice::from_ref(&r));
        r.id()
    }

    fn view(&self) -> ModerationView {
        self.peer.state.moderate(&self.peer.owner, &posts())
    }
}

#[test]
fn a_scoped_moderator_pins_in_scope_and_subcategories_only() {
    let mut b = board();
    let mod_ = b.moderator.clone();
    let in_sub = b.act(&mod_, ModAction::Pin { post: m(T1) });
    let outside = b.act(&mod_, ModAction::Pin { post: m(T2) });
    let v = b.view();
    assert_eq!(v.pinned.get(&m(T1)), Some(&in_sub), "A covers A1");
    assert!(!v.pinned.contains_key(&m(T2)));
    assert_eq!(
        v.verdicts[&outside],
        Err(Reason::MissingPower(Power::PinPosts))
    );
    // Unpin supersedes.
    let unpin = b.act(&mod_, ModAction::Unpin { post: m(T1) });
    let v = b.view();
    assert!(v.pinned.is_empty());
    assert_eq!(v.verdicts[&unpin], Ok(()));
}

#[test]
fn announcing_needs_the_power_for_the_whole_board() {
    let mut b = board();
    let (mod_, admin) = (b.moderator.clone(), b.admin.clone());
    let by_mod = b.act(&mod_, ModAction::Announce { post: m(T3) });
    let by_admin = b.act(&admin, ModAction::Announce { post: m(T1) });
    let v = b.view();
    assert_eq!(
        v.verdicts[&by_mod],
        Err(Reason::MissingPower(Power::PinPosts))
    );
    assert_eq!(v.announced.keys().collect::<Vec<_>>(), [&m(T1)]);
    assert_eq!(v.announced[&m(T1)], by_admin);
}

#[test]
fn close_carries_its_frontier_and_reopen_supersedes_it() {
    let mut b = board();
    let mod_ = b.moderator.clone();
    let close = b.act(
        &mod_,
        ModAction::Close {
            post: m(T1),
            frontier: [m(R1)].into(),
            pages: Default::default(),
        },
    );
    let v = b.view();
    assert_eq!(v.closed[&m(T1)], (close, [m(R1)].into()));
    b.act(&mod_, ModAction::Reopen { post: m(T1) });
    assert!(b.view().closed.is_empty());
}

#[test]
fn hide_and_trash_are_undone_by_restore_with_the_matching_power() {
    let mut b = board();
    let (mod_, trasher) = (b.moderator.clone(), b.trasher.clone());
    b.act(&mod_, ModAction::Hide { post: m(T3) });
    b.act(&trasher, ModAction::Trash { post: m(T1) });
    let v = b.view();
    assert!(v.hidden.contains_key(&m(T3)));
    assert!(v.trashed.contains_key(&m(T1)));
    // The moderator (hide power) cannot restore a trashed post.
    let wrong = b.act(&mod_, ModAction::Restore { post: m(T1) });
    let right = b.act(&mod_, ModAction::Restore { post: m(T3) });
    let v = b.view();
    assert_eq!(
        v.verdicts[&wrong],
        Err(Reason::MissingPower(Power::ManageTrash))
    );
    assert_eq!(v.verdicts[&right], Ok(()));
    assert!(
        v.trashed.contains_key(&m(T1)),
        "an ignored restore supersedes nothing"
    );
    assert!(!v.hidden.contains_key(&m(T3)));
    let restore = b.act(&trasher, ModAction::Restore { post: m(T1) });
    let v = b.view();
    assert_eq!(v.verdicts[&restore], Ok(()));
    assert!(v.trashed.is_empty() && v.hidden.is_empty());
}

#[test]
fn a_revoked_moderators_later_and_backdated_records_are_ignored() {
    let mut b = board();
    let (owner, trasher) = (b.owner.clone(), b.trasher.clone());
    let before = b.act(&trasher, ModAction::Trash { post: m(T2) });
    let heads_before_revocation = b.peer.state.heads();
    let frontier = Frontier {
        entries: b.peer.state.heads_by(&[key(&trasher)].into()),
        pages: BTreeSet::new(),
    };
    b.peer.write(
        &owner,
        IndexBody::GrantRevoke {
            grant: b.trash_grant,
            frontier,
        },
    );
    let later = b.act(&trasher, ModAction::Trash { post: m(T3) });
    let backdated = b.act_on(
        &trasher,
        heads_before_revocation,
        ModAction::Trash { post: m(T4) },
    );
    let v = b.view();
    assert_eq!(v.verdicts[&before], Ok(()), "inside the frontier: stands");
    assert_eq!(v.verdicts[&later], Err(Reason::Revoked));
    assert_eq!(v.verdicts[&backdated], Err(Reason::Revoked));
    assert_eq!(v.trashed.keys().collect::<Vec<_>>(), [&m(T2)]);
}

#[test]
fn a_signer_without_the_power_is_ignored_and_scope_follows_moves_at_position() {
    let mut b = board();
    let (mod_, admin, editor) = (b.moderator.clone(), b.admin.clone(), b.editor.clone());
    // The editor holds EditPosts in B only.
    let retitle = b.act(
        &editor,
        ModAction::Retitle {
            post: m(T2),
            title: "Better title".into(),
            sealed_title: None,
        },
    );
    let not_his = b.act(
        &editor,
        ModAction::Retitle {
            post: m(T3),
            title: "Nope".into(),
            sealed_title: None,
        },
    );
    let hide_not_his = b.act(&editor, ModAction::Hide { post: m(T2) });
    // T2 is in B: the moderator (scope A) cannot hide it ...
    let before_move = b.peer.state.heads();
    let move_in = b.act(
        &admin,
        ModAction::Move {
            post: m(T2),
            to: Some(m(A)),
        },
    );
    // ... until it has been moved into A, in the hide's causal past.
    let after = b.act(&mod_, ModAction::Hide { post: m(T2) });
    let concurrent = b.act_on(
        &mod_,
        before_move,
        ModAction::Close {
            post: m(T2),
            frontier: BTreeSet::new(),
            pages: Default::default(),
        },
    );
    let v = b.view();
    assert_eq!(v.verdicts[&retitle], Ok(()));
    assert_eq!(v.titles[&m(T2)], (retitle, "Better title".to_string()));
    assert_eq!(
        v.verdicts[&not_his],
        Err(Reason::MissingPower(Power::EditPosts))
    );
    assert_eq!(
        v.verdicts[&hide_not_his],
        Err(Reason::MissingPower(Power::HidePosts))
    );
    assert_eq!(v.verdicts[&move_in], Ok(()));
    assert_eq!(v.places[&m(T2)], (move_in, Place::Category(Some(m(A)))));
    assert_eq!(v.verdicts[&after], Ok(()));
    assert_eq!(
        v.verdicts[&concurrent],
        Err(Reason::MissingPower(Power::ClosePosts)),
        "a record that did not see the move is judged where the post was"
    );
}

#[test]
fn concurrent_moves_resolve_by_position_then_record_id() {
    let mut b = board();
    let (owner, admin) = (b.owner.clone(), b.admin.clone());
    let heads = b.peer.state.heads();
    let x = b.act_on(
        &owner,
        heads.clone(),
        ModAction::Move {
            post: m(T3),
            to: Some(m(B)),
        },
    );
    let y = b.act_on(
        &admin,
        heads,
        ModAction::Move {
            post: m(T3),
            to: Some(m(A1)),
        },
    );
    let v = b.view();
    let winner = x.max(y);
    assert_eq!(v.places[&m(T3)].0, winner);
    // A later move sees both and supersedes them.
    let z = b.act(
        &admin,
        ModAction::Move {
            post: m(T3),
            to: None,
        },
    );
    assert_eq!(b.view().places[&m(T3)], (z, Place::Category(None)));
}

#[test]
fn merge_and_split_refile_threads_and_their_replies() {
    let mut b = board();
    let (owner, mod_) = (b.owner.clone(), b.moderator.clone());
    let merge = b.act(
        &owner,
        ModAction::Merge {
            post: m(T4),
            into: m(T1),
        },
    );
    let split = b.act(
        &owner,
        ModAction::Split {
            post: m(R1),
            to: Some(m(B)),
            title: "Split off".into(),
            sealed_title: None,
        },
    );
    let v = b.view();
    assert_eq!(v.places[&m(T4)], (merge, Place::Reply(m(T1))));
    assert_eq!(v.places[&m(R1)], (split, Place::Category(Some(m(B)))));
    assert_eq!(v.titles[&m(R1)], (split, "Split off".to_string()));
    // R2 followed R1 into B: the moderator (scope A) can no longer hide it.
    let hide = b.act(&mod_, ModAction::Hide { post: m(R2) });
    assert_eq!(
        b.view().verdicts[&hide],
        Err(Reason::MissingPower(Power::HidePosts))
    );
    // Merging into itself names no other thread.
    let selfish = b.act(
        &owner,
        ModAction::Merge {
            post: m(T3),
            into: m(T3),
        },
    );
    assert_eq!(b.view().verdicts[&selfish], Err(Reason::UnknownTarget));
}

#[test]
fn a_merge_loop_keeps_the_room_place_of_its_lowest_post() {
    let mut b = board();
    let (owner, admin) = (b.owner.clone(), b.admin.clone());
    let heads = b.peer.state.heads();
    let into_t2 = b.act_on(
        &owner,
        heads.clone(),
        ModAction::Merge {
            post: m(T3),
            into: m(T2),
        },
    );
    let into_t3 = b.act_on(
        &admin,
        heads,
        ModAction::Merge {
            post: m(T2),
            into: m(T3),
        },
    );
    let v = b.view();
    assert_eq!(v.verdicts[&into_t2], Ok(()));
    assert_eq!(v.verdicts[&into_t3], Ok(()));
    // T2 < T3: T2 keeps its room place, T3 is merged into it.
    assert!(!v.places.contains_key(&m(T2)));
    assert_eq!(v.places[&m(T3)].1, Place::Reply(m(T2)));
    // A later record about T3 is judged in B, where T2 is.
    let mod_ = b.moderator.clone();
    let hide = b.act(&mod_, ModAction::Hide { post: m(T3) });
    assert_eq!(
        b.view().verdicts[&hide],
        Err(Reason::MissingPower(Power::HidePosts))
    );
}

#[test]
fn unknown_posts_are_ignored_but_a_purge_notice_needs_none() {
    let mut b = board();
    let (owner, mod_) = (b.owner.clone(), b.moderator.clone());
    let gone = m(999);
    let hide = b.act(&owner, ModAction::Hide { post: gone.clone() });
    let notice = b.act(
        &mod_,
        ModAction::Notice {
            post: gone.clone(),
            category: Some(m(A1)),
            text: "Removed: spam".into(),
            sealed_text: None,
        },
    );
    let elsewhere = b.act(
        &mod_,
        ModAction::Notice {
            post: m(998),
            category: Some(m(B)),
            text: "Removed".into(),
            sealed_text: None,
        },
    );
    let lying = b.act(
        &owner,
        ModAction::Notice {
            post: m(T2),
            category: Some(m(A)),
            text: "T2 is in B".into(),
            sealed_text: None,
        },
    );
    let v = b.view();
    assert_eq!(v.verdicts[&hide], Err(Reason::UnknownTarget));
    assert_eq!(v.verdicts[&notice], Ok(()));
    assert_eq!(
        v.notices[&gone],
        (notice, Some(m(A1)), "Removed: spam".to_string())
    );
    assert_eq!(
        v.verdicts[&elsewhere],
        Err(Reason::MissingPower(Power::HidePosts))
    );
    assert_eq!(v.verdicts[&lying], Err(Reason::UnknownTarget));
    // An empty notice withdraws it.
    b.act(
        &mod_,
        ModAction::Notice {
            post: gone.clone(),
            category: Some(m(A1)),
            text: String::new(),
            sealed_text: None,
        },
    );
    assert!(b.view().notices.is_empty());
}

#[test]
fn moderation_records_have_no_authority_and_are_not_listed_as_ignored() {
    let mut b = board();
    let editor = b.editor.clone();
    b.act(&editor, ModAction::Trash { post: m(T1) });
    let view = b.peer.view();
    assert!(view.ignored.is_empty(), "{:?}", view.ignored);
    assert_eq!(view.admins.len(), 1);
}

#[test]
fn limits_a_moderation_record_decides_alone() {
    let owner = sk(1);
    let sign = |action| {
        IndexRecord::sign(
            &owner.verifying_key(),
            BTreeSet::new(),
            moderate(action),
            &owner,
        )
    };
    assert!(sign(ModAction::Retitle {
        post: m(1),
        title: "two\nlines".into(),
        sealed_title: None,
    })
    .is_err());
    assert!(sign(ModAction::Retitle {
        post: m(1),
        title: "x".repeat(257),
        sealed_title: None,
    })
    .is_err());
    assert!(IndexRecord::sign(
        &owner.verifying_key(),
        BTreeSet::new(),
        IndexBody::Moderate {
            action: ModAction::Hide { post: m(1) },
            reason: ModReason::new(ReasonCode::Spam, "x".repeat(513)),
        },
        &owner
    )
    .is_err());
    assert!(sign(ModAction::Close {
        post: m(1),
        frontier: (0..1025).map(m).collect(),
        pages: Default::default(),
    })
    .is_err());
    assert!(sign(ModAction::Hide { post: m(1) }).is_ok());
}

// ---- Order independence on random histories ----

const SIGNERS: u8 = 5;

fn signer(a: u8) -> SigningKey {
    sk(1 + a % SIGNERS)
}

fn post(n: u8) -> MessageId {
    [m(T1), m(R1), m(R2), m(T2), m(T3), m(T4), m(999)][n as usize % 7].clone()
}

fn category(n: u8) -> Option<MessageId> {
    [None, Some(m(A)), Some(m(A1)), Some(m(B)), Some(m(77))][n as usize % 5].clone()
}

fn action(kind: u8, a: u8, b: u8) -> ModAction {
    let p = post(a);
    match kind % 16 {
        0 => ModAction::Pin { post: p },
        1 => ModAction::Unpin { post: p },
        2 => ModAction::Announce { post: p },
        3 => ModAction::Unannounce { post: p },
        4 => ModAction::Close {
            post: p,
            frontier: [post(b)].into(),
            pages: Default::default(),
        },
        5 => ModAction::Reopen { post: p },
        6 => ModAction::Move {
            post: p,
            to: category(b),
        },
        7 => ModAction::Merge {
            post: p,
            into: post(b),
        },
        8 => ModAction::Split {
            post: p,
            to: category(b),
            title: format!("split {b}"),
            sealed_title: None,
        },
        9 => ModAction::Hide { post: p },
        10 => ModAction::Trash { post: p },
        11 => ModAction::Restore { post: p },
        12 => ModAction::Retitle {
            post: p,
            title: format!("title {b}"),
            sealed_title: None,
        },
        13 => ModAction::Notice {
            post: p,
            category: category(b),
            text: format!("notice {b}"),
            sealed_text: None,
        },
        14 => ModAction::Approve { post: p },
        _ => ModAction::Reject { post: p },
    }
}

/// Three replicas write on their own heads with random syncs: grants (to
/// keys and to a group), revocations with frontiers, and moderation by
/// every signer. Returns every record some replica kept.
fn history(ops: &[(u8, u8, u8, u8)]) -> (SigningKey, Vec<IndexRecord>) {
    let b = board();
    let owner = b.owner.clone();
    let mut peers = vec![b.peer.clone(); 3];
    let mut all: Vec<IndexRecord> = b.peer.state.records().values().cloned().collect();
    for &(op, a, x, y) in ops {
        let i = (a % 3) as usize;
        let who = signer(a / 3);
        let body = match op % 8 {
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
            1 => IndexBody::Grant {
                principal: Principal::Key(key(&signer(x))),
                powers: [Power::HidePosts, Power::MovePosts, Power::ManageTrash][y as usize % 3..]
                    .iter()
                    .copied()
                    .collect(),
                categories: category(y).into_iter().collect(),
            },
            2 => {
                let grants: Vec<RecordId> = peers[i]
                    .state
                    .records()
                    .iter()
                    .filter(|(_, r)| matches!(r.body, IndexBody::Grant { .. }))
                    .map(|(id, _)| *id)
                    .collect();
                let grant = grants[x as usize % grants.len()];
                let IndexBody::Grant { principal, .. } = &peers[i].state.records()[&grant].body
                else {
                    unreachable!()
                };
                let keys = match principal {
                    Principal::Key(k) => [*k].into(),
                    Principal::Group(_) => [key(&signer(3))].into(),
                };
                IndexBody::GrantRevoke {
                    grant,
                    frontier: Frontier {
                        entries: peers[i].state.heads_by(&keys),
                        pages: BTreeSet::new(),
                    },
                }
            }
            _ => moderate(action(x, y, x ^ y)),
        };
        let parents = peers[i].state.heads();
        let Ok(r) = IndexRecord::sign(&owner.verifying_key(), parents, body, &who) else {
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
    #![proptest_config(ProptestConfig::with_cases(64))]

    /// The board's moderation is a function of the record set: any delivery
    /// order and partition, merged and synced, gives the same view, and so
    /// does materializing on a state built in another order.
    #[test]
    fn moderation_is_independent_of_delivery_order(
        ops in prop::collection::vec(any::<(u8, u8, u8, u8)>(), 1..120),
        seed in 1u64..,
    ) {
        let (owner, all) = history(&ops);
        let ov = owner.verifying_key();
        let full = IndexState::from_records(&ov, all.clone()).unwrap();
        let (authority, moderation) = full.materialize_board(&ov, &posts());
        prop_assert_eq!(&authority, &full.materialize(&ov));
        // Every complete moderation record has a verdict.
        let moderating = full.records().values().filter(|r| matches!(r.body, IndexBody::Moderate { .. })).count();
        prop_assert_eq!(moderation.verdicts.len(), moderating);

        let mut rng = XRng(seed);
        let mut shuffled = all.clone();
        rng.shuffle(&mut shuffled);
        let parts = 1 + rng.below(4);
        let mut peers = vec![Peer::new(&owner); parts];
        for r in &shuffled {
            peers[rng.below(parts)].apply(std::slice::from_ref(r));
        }
        rng.shuffle(&mut peers);
        let mut acc = peers.pop().unwrap();
        for p in &peers {
            acc.state.merge(&ov, &p.state).unwrap();
        }
        acc.sync_from(&full);
        prop_assert_eq!(acc.state.encode(), full.encode());
        prop_assert_eq!(acc.state.moderate(&ov, &posts()), moderation.clone());

        // Records re-delivered one by one in another order until nothing
        // changes: same view.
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
        prop_assert_eq!(p.state.moderate(&ov, &posts()), moderation);
    }
}

/// The random histories exercise what they should: effective and ignored
/// moderation of several kinds, refiled posts and revocations.
#[test]
fn random_histories_cover_effects_and_ignores() {
    let mut rng = XRng(7);
    let ops: Vec<(u8, u8, u8, u8)> = (0..400)
        .map(|_| {
            let r = rng.next().to_le_bytes();
            (r[0], r[1], r[2], r[3])
        })
        .collect();
    let (owner, all) = history(&ops);
    let ov = owner.verifying_key();
    let state = IndexState::from_records(&ov, all).unwrap();
    let v = state.moderate(&ov, &posts());
    let ok = v.verdicts.values().filter(|r| r.is_ok()).count();
    let revoked = v
        .verdicts
        .values()
        .filter(|r| **r == Err(Reason::Revoked))
        .count();
    let missing = v
        .verdicts
        .values()
        .filter(|r| matches!(r, Err(Reason::MissingPower(_))))
        .count();
    assert!(ok > 20 && missing > 20, "ok {ok}, missing power {missing}");
    assert!(revoked > 0, "no revoked record");
    assert!(!v.places.is_empty() && !v.titles.is_empty());
}

/// The example moderation (sample board, example data) shows every state:
/// each action takes effect, the concurrent moves resolve by record id, and
/// the four ignored records are ignored for the reasons they illustrate.
#[test]
fn the_example_moderation_shows_every_state() {
    use freetalk_index_core::fixtures::*;
    let mut ex = example_index();
    let posts = ExamplePosts::fixed();
    let rec = add_example_moderation(&mut ex, &example_trash_moderator(), &posts);
    let ov = ex.owner.verifying_key();
    let (authority, v) = ex.state.materialize_board(&ov, &example_board_posts());
    assert_eq!(authority, ex.state.materialize(&ov));
    for ok in [
        rec.pin,
        rec.announce,
        rec.close,
        rec.reopen,
        rec.move_by_owner,
        rec.move_by_admin,
        rec.merge,
        rec.retitle,
        rec.split,
        rec.hide,
        rec.restore,
        rec.trash,
        rec.notice,
    ] {
        assert_eq!(v.verdicts[&ok], Ok(()), "{ok:?}");
    }
    assert_eq!(
        v.verdicts[&rec.unauthorized],
        Err(Reason::MissingPower(Power::ManageTrash))
    );
    assert_eq!(v.verdicts[&rec.revoked_later], Err(Reason::Revoked));
    assert_eq!(v.verdicts[&rec.revoked_admin_later], Err(Reason::Revoked));
    assert_eq!(
        v.verdicts[&rec.out_of_scope],
        Err(Reason::MissingPower(Power::HidePosts))
    );
    assert_eq!(v.pinned.keys().collect::<Vec<_>>(), [&posts.pinned]);
    assert_eq!(v.announced.keys().collect::<Vec<_>>(), [&posts.announced]);
    assert_eq!(v.closed[&posts.closed].1, posts.closed_frontier);
    assert!(!v.closed.contains_key(&posts.reopened));
    let winner = rec.move_by_owner.max(rec.move_by_admin);
    assert_eq!(v.places[&posts.moving].0, winner);
    assert_eq!(
        v.places[&posts.merged].1,
        Place::Reply(posts.merge_target.clone())
    );
    assert_eq!(v.titles[&posts.merge_target].1, "Build tips (merged)");
    assert_eq!(v.titles[&posts.split_reply].1, "A tangent (split off)");
    assert!(
        v.hidden.is_empty(),
        "restored, and the ignored hides do nothing"
    );
    assert_eq!(v.trashed.keys().collect::<Vec<_>>(), [&posts.trashed]);
    assert!(v.notices.contains_key(&posts.purged));
    // The revocation left the trash moderator without a grant.
    assert!(!authority.grants.contains_key(&rec.trash_grant));
}
