//! Phase 5: category rooms (native tests).

use std::collections::BTreeSet;

use ed25519_dalek::SigningKey;
use freenet_scaffold::util::FastHash;
use freetalk_index_core::{
    Frontier, GroupRole, IndexBody, IndexDelta, IndexRecord, IndexState, Key, Principal, RecordId,
};
use river_core::room_state::member::MemberId;
use river_core::room_state::message::MessageId;
use river_core::room_state::ChatRoomParametersV1;

use super::reconcile::{plan, SyncAction};
use super::*;

fn sk(n: u8) -> SigningKey {
    SigningKey::from_bytes(&[n; 32])
}

fn cat() -> MessageId {
    MessageId(FastHash(77))
}

struct Index {
    owner: SigningKey,
    state: IndexState,
    access: RecordId,
}

impl Index {
    fn write(&mut self, signer: &SigningKey, body: IndexBody) -> RecordId {
        let ov = self.owner.verifying_key();
        let r = IndexRecord::sign(&ov, self.state.heads(), body, signer).unwrap();
        let id = r.id();
        self.state
            .apply_delta(&ov, &IndexDelta { records: vec![r] })
            .unwrap();
        id
    }
    fn view(&self) -> freetalk_index_core::AuthorityView {
        self.state.materialize(&self.owner.verifying_key())
    }
}

/// Owner 1, admin 2; the access group holds 3 and 4; the moderator group 5.
fn index(room: &SigningKey) -> Index {
    let owner = sk(1);
    let mut ix = Index {
        owner: owner.clone(),
        state: IndexState::default(),
        access: RecordId([0; 32]),
    };
    ix.write(
        &owner,
        IndexBody::AdminAdd {
            key: Key(sk(2).verifying_key()),
        },
    );
    ix.access = ix.write(
        &owner,
        IndexBody::GroupCreate {
            name: "access".into(),
            owners: BTreeSet::new(),
            members: [3u8, 4]
                .map(|n| Principal::Key(Key(sk(n).verifying_key())))
                .into(),
        },
    );
    let mods = ix.write(
        &owner,
        IndexBody::GroupCreate {
            name: "mods".into(),
            owners: BTreeSet::new(),
            members: [Principal::Key(Key(sk(5).verifying_key()))].into(),
        },
    );
    ix.write(
        &owner,
        IndexBody::CategoryRoom {
            category: cat(),
            room_owner_vk: Key(room.verifying_key()),
            access: ix.access,
            moderators: Some(mods),
        },
    );
    ix
}

/// The room owner's (derived) key the test room holds.
fn owner_key(room: &crate::room_data::RoomData) -> SigningKey {
    match room.signing_key() {
        Some(k) => k.clone(),
        None => panic!("the created room holds its owner key"),
    }
}

fn id(n: u8) -> MemberId {
    MemberId::from(&sk(n).verifying_key())
}

fn normalize(room: &mut crate::room_data::RoomData) {
    let params = ChatRoomParametersV1 {
        owner: room.owner_vk,
    };
    room.room_state = room.room_state.normalized(&params).unwrap();
}

#[test]
fn the_marker_round_trips() {
    let board = sk(1).verifying_key();
    let m = marker(&board, &cat());
    assert_eq!(parse_marker(&m), Some((board, cat())));
    assert_eq!(parse_marker("General chat"), None);
}

#[test]
fn the_owner_creates_a_private_room_with_the_derived_key() {
    let room = create_room(&sk(1), &cat(), "Staff", "Owner");
    let derived = freetalk_index_core::category_room::category_room_key(&sk(1), &cat());
    assert_eq!(room.owner_vk, derived.verifying_key());
    assert_eq!(
        room.signing_key().map(|k| k.to_bytes()),
        Some(derived.to_bytes())
    );
    assert!(room.is_private());
    assert!(!room.is_awaiting_initial_sync());
    assert_eq!(room.decrypted_name().as_deref(), Some("Staff"));
    assert_eq!(marker_of(&room), Some((sk(1).verifying_key(), cat())));
    assert!(is_category_room(&room));
    // The forum's caps (Configuration::forum()).
    let forum = river_core::room_state::configuration::Configuration::forum();
    assert_eq!(
        room.room_state
            .configuration
            .configuration
            .max_recent_messages,
        forum.max_recent_messages
    );
}

/// The sync job invites the access group, the admin and the moderator with
/// their own keys, wraps the secret to each and makes the admin and the
/// moderator deputies; then it has nothing left to do.
#[test]
fn the_owner_sync_invites_wraps_the_secret_and_sets_deputies() {
    let mut room = create_room(&sk(1), &cat(), "Staff", "Owner");
    let rsk = owner_key(&room);
    let ix = index(&rsk);
    let view = ix.view();
    let p = plan(
        &view,
        &cat(),
        &room.owner_vk,
        &room.room_state,
        &BTreeSet::new(),
    );
    let mut want: Vec<SyncAction> = [2u8, 3, 4, 5]
        .map(|n| SyncAction::Invite(Key(sk(n).verifying_key())))
        .into();
    want.extend([SyncAction::AddDeputy(id(2)), SyncAction::AddDeputy(id(5))]);
    want.sort();
    assert_eq!(p.actions, want);
    assert!(p.blocked.is_empty());
    let n = reconcile::apply(&mut room, &rsk, &p.actions).unwrap();
    assert_eq!(n, 6);
    normalize(&mut room);
    let members: BTreeSet<MemberId> = room
        .room_state
        .members
        .members
        .iter()
        .map(|m| m.member.id())
        .collect();
    assert_eq!(
        members,
        [2u8, 3, 4, 5].map(id).into(),
        "kept by cleanup: they hold the secret"
    );
    let deputies: BTreeSet<MemberId> = room
        .room_state
        .member_info
        .deputies_of(MemberId::from(&room.owner_vk))
        .iter()
        .copied()
        .collect();
    assert_eq!(deputies, [id(2), id(5)].into());
    assert!(plan(
        &view,
        &cat(),
        &room.owner_vk,
        &room.room_state,
        &BTreeSet::new()
    )
    .actions
    .is_empty());
    // A member adds the room with their board key and opens its secret.
    let mut theirs = import_room(room.owner_vk, sk(3));
    assert!(theirs.is_awaiting_initial_sync());
    theirs.room_state = room.room_state.clone();
    theirs.repopulate_secrets_from_state();
    assert_eq!(theirs.current_secret(), room.current_secret());
    assert_eq!(theirs.decrypted_name().as_deref(), Some("Staff"));
}

#[test]
fn a_member_dropped_from_access_is_banned_and_the_secret_rotates() {
    let mut room = create_room(&sk(1), &cat(), "Staff", "Owner");
    let rsk = owner_key(&room);
    let mut ix = index(&rsk);
    let p = plan(
        &ix.view(),
        &cat(),
        &room.owner_vk,
        &room.room_state,
        &BTreeSet::new(),
    );
    reconcile::apply(&mut room, &rsk, &p.actions).unwrap();
    normalize(&mut room);
    let before = room.room_state.secrets.current_version;
    let owner = ix.owner.clone();
    let four = Key(sk(4).verifying_key());
    let frontier = Frontier {
        entries: ix.state.heads_by(&[four].into()),
        pages: BTreeSet::new(),
    };
    let access = ix.access;
    ix.write(
        &owner,
        IndexBody::GroupRemove {
            group: access,
            principal: Principal::Key(four),
            role: GroupRole::Member,
            frontier,
        },
    );
    let view = ix.view();
    let p = plan(
        &view,
        &cat(),
        &room.owner_vk,
        &room.room_state,
        &BTreeSet::new(),
    );
    assert_eq!(p.actions, vec![SyncAction::Remove(four)]);
    // A deputy may do this one too; a plain member nothing.
    let owner_vk = room.owner_vk;
    assert_eq!(
        p.doable_by(&sk(2).verifying_key(), &owner_vk, true).len(),
        1
    );
    assert!(p
        .doable_by(&sk(3).verifying_key(), &owner_vk, false)
        .is_empty());
    reconcile::apply(&mut room, &rsk, &p.actions).unwrap();
    normalize(&mut room);
    assert!(room
        .room_state
        .members
        .members
        .iter()
        .all(|m| m.member.id() != id(4)));
    assert_eq!(
        room.room_state.secrets.current_version,
        before + 1,
        "rotated"
    );
    assert!(!room
        .room_state
        .secrets
        .encrypted_secrets
        .iter()
        .any(|s| s.secret.member_id == id(4) && s.secret.secret_version == before + 1));
    assert!(plan(
        &view,
        &cat(),
        &room.owner_vk,
        &room.room_state,
        &BTreeSet::new()
    )
    .actions
    .is_empty());
    // Added back: River has no unban, so it is blocked.
    ix.write(
        &owner,
        IndexBody::GroupAdd {
            group: access,
            principal: Principal::Key(four),
            role: GroupRole::Member,
        },
    );
    let p = plan(
        &ix.view(),
        &cat(),
        &room.owner_vk,
        &room.room_state,
        &BTreeSet::new(),
    );
    assert!(p.actions.is_empty());
    assert_eq!(p.blocked.len(), 1);
}

#[test]
fn board_bans_are_copied_and_keep_the_member_out() {
    let mut room = create_room(&sk(1), &cat(), "Staff", "Owner");
    let rsk = owner_key(&room);
    let ix = index(&rsk);
    let view = ix.view();
    // 3 is banned on the board, and 9 (not in the group) too.
    let bans: BTreeSet<MemberId> = [id(3), id(9)].into();
    let p = plan(&view, &cat(), &room.owner_vk, &room.room_state, &bans);
    assert!(!p
        .actions
        .contains(&SyncAction::Invite(Key(sk(3).verifying_key()))));
    assert!(p.actions.contains(&SyncAction::CopyBan(id(3))));
    assert!(p.actions.contains(&SyncAction::CopyBan(id(9))));
    reconcile::apply(&mut room, &rsk, &p.actions).unwrap();
    normalize(&mut room);
    let banned: BTreeSet<MemberId> = room
        .room_state
        .bans
        .0
        .iter()
        .map(|b| b.ban.banned_user)
        .collect();
    assert!(banned.contains(&id(3)) && banned.contains(&id(9)));
    assert!(plan(&view, &cat(), &room.owner_vk, &room.room_state, &bans)
        .actions
        .is_empty());
}

/// Two owner devices running the job on the same room at once: River's
/// merge converges in both directions.
#[test]
fn concurrent_runs_converge() {
    let base = create_room(&sk(1), &cat(), "Staff", "Owner");
    let rsk = owner_key(&base);
    let ix = index(&rsk);
    let view = ix.view();
    let run = || {
        let mut r = base.clone();
        let p = plan(&view, &cat(), &r.owner_vk, &r.room_state, &BTreeSet::new());
        reconcile::apply(&mut r, &rsk, &p.actions).unwrap();
        normalize(&mut r);
        r.room_state
    };
    let (a, b) = (run(), run());
    let params = ChatRoomParametersV1 {
        owner: base.owner_vk,
    };
    let mut ab = a.clone();
    ab.merge_from(&params, &b).unwrap();
    let mut ba = b.clone();
    ba.merge_from(&params, &a).unwrap();
    let enc = |s: &river_core::ChatRoomStateV1| {
        let mut v = Vec::new();
        ciborium::ser::into_writer(s, &mut v).unwrap();
        v
    };
    assert_eq!(enc(&ab), enc(&ba));
    let members = ab.members.members.len();
    assert_eq!(members, 4);
}

#[test]
fn restricted_state_tells_readers_why() {
    let room = create_room(&sk(1), &cat(), "Staff", "Owner");
    let rsk = owner_key(&room);
    let ix = index(&rsk);
    let view = ix.view();
    let board = sk(1).verifying_key();
    let me = |n: u8| sk(n).verifying_key();
    assert_eq!(
        restricted_state(&view, &cat(), Some(&me(9)), &board, None),
        Restricted::NotMember
    );
    assert_eq!(
        restricted_state(&view, &cat(), Some(&me(3)), &board, None),
        Restricted::NotJoined
    );
    assert_eq!(
        restricted_state(&view, &cat(), Some(&board), &board, None),
        Restricted::NotOnThisDevice
    );
    assert_eq!(
        restricted_state(&view, &cat(), Some(&board), &board, Some(&room)),
        Restricted::Readable
    );
    let theirs = import_room(room.owner_vk, sk(3));
    assert_eq!(
        restricted_state(&view, &cat(), Some(&me(3)), &board, Some(&theirs)),
        Restricted::WaitingForSync
    );
}

/// riverctl's headless sync job carries the same plan out through
/// `freetalk_client::reconcile::deltas`: it ends where the app's `apply`
/// does (members, their secret blobs, deputies).
#[test]
fn the_headless_deltas_end_where_the_apps_apply_does() {
    let room = create_room(&sk(1), &cat(), "Staff", "Owner");
    let rsk = owner_key(&room);
    let view = index(&rsk).view();
    let p = plan(
        &view,
        &cat(),
        &room.owner_vk,
        &room.room_state,
        &BTreeSet::new(),
    );
    assert!(!p.actions.is_empty());
    let mut app = room.clone();
    reconcile::apply(&mut app, &rsk, &p.actions).unwrap();
    normalize(&mut app);

    let params = ChatRoomParametersV1 {
        owner: room.owner_vk,
    };
    let mut secrets = room.secrets.clone();
    let mut state = room.room_state.clone();
    let deltas = freetalk_client::reconcile::deltas(
        &room.room_state,
        &room.owner_vk,
        &mut secrets,
        &rsk,
        &p.actions,
        std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000),
    )
    .unwrap();
    for d in deltas {
        let parent = state.clone();
        freenet_scaffold::ComposableState::apply_delta(&mut state, &parent, &params, &Some(d))
            .unwrap();
    }
    let state = state.normalized(&params).unwrap();

    let ids = |s: &river_core::ChatRoomStateV1| -> BTreeSet<MemberId> {
        s.members.members.iter().map(|m| m.member.id()).collect()
    };
    let blobs = |s: &river_core::ChatRoomStateV1| -> BTreeSet<(MemberId, u32)> {
        s.secrets
            .encrypted_secrets
            .iter()
            .map(|b| (b.secret.member_id, b.secret.secret_version))
            .collect()
    };
    assert_eq!(ids(&state), ids(&app.room_state));
    assert_eq!(
        state.members, app.room_state.members,
        "the same signed records"
    );
    assert_eq!(blobs(&state), blobs(&app.room_state));
    let owner = MemberId::from(&room.owner_vk);
    assert_eq!(
        state.member_info.deputies_of(owner),
        app.room_state.member_info.deputies_of(owner)
    );
}
