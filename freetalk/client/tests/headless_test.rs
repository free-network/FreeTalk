//! The headless archivist's and sync job's planning over the fixture board
//! (`freetalk_client::fixtures`): who archives, what a run writes, that a
//! second run writes nothing, the owner's grants, and the category room's
//! sync deltas (a pending invite, a removed member).

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, SystemTime};

use ed25519_dalek::VerifyingKey;
use freetalk_archive_core::archivist::Slot;
use freetalk_archive_core::ArchiveState;
use freetalk_client::fixtures::HeadlessBoard;
use freetalk_client::job::{build_job, chain_heads, grant_records, may_archive, plan, RoomInput};
use freetalk_client::protocol::archive::current_params;
use freetalk_client::reconcile::{self, SyncAction};
use freetalk_index_core::{Frontier, IndexBody, IndexDelta, IndexRecord, Key};
use river_core::room_state::member::MemberId;
use river_core::room_state::{ChatRoomParametersV1, ChatRoomStateV1};

fn now() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000)
}

fn apply(
    board: &VerifyingKey,
    states: &mut BTreeMap<Slot, ArchiveState>,
    writes: &[(Slot, freetalk_archive_core::ArchiveDelta)],
) {
    for (slot, d) in writes {
        let ignored = states
            .entry(slot.clone())
            .or_default()
            .apply_delta(&current_params(board, slot), d)
            .expect("the archive takes the archivist's write");
        assert!(ignored.is_empty(), "nothing of it ignored: {ignored:?}");
    }
}

#[test]
fn the_owner_and_a_granted_admin_archive_a_revoked_archivist_does_not() {
    let b = HeadlessBoard::new();
    let board = b.owner.verifying_key();
    let view = b.index.materialize(&board);
    assert!(may_archive(&board, &board, None));
    assert!(may_archive(&b.admin.verifying_key(), &board, Some(&view)));
    assert!(!may_archive(&b.rita.verifying_key(), &board, Some(&view)));
    assert!(!may_archive(&b.bob.verifying_key(), &board, Some(&view)));
    assert!(view.archivists.contains_key(&b.rita_grant));
    assert!(view.archivists[&b.rita_grant]
        .revoked
        .contains(&b.rita_revocation));
}

#[test]
fn a_run_past_the_cap_archives_the_oldest_threads_and_a_second_run_writes_nothing() {
    let b = HeadlessBoard::new();
    let board = b.owner.verifying_key();
    let view = b.index.materialize(&board);
    let staff = b.staff_input();
    let category_room = |vk: &VerifyingKey| (*vk == staff.owner_vk).then(|| staff.clone());
    let job = build_job(
        board,
        b.owner.clone(),
        b.board_input(),
        &category_room,
        Some((&b.index, &view)),
        false,
    );
    assert_eq!(job.grant, None, "the owner writes under no grant");
    assert!(job.owner_view.is_some());
    assert_eq!(job.rooms.len(), 2, "the board's room and the staff room");
    assert_eq!(
        job.authority[&Some(b.staff.clone())].len(),
        1,
        "the staff archive carries the owner's CategoryRoom record"
    );
    let mut states = BTreeMap::new();
    let (writes, status) = plan(&job, &states, 1.0);
    assert!(
        status.threads >= 1,
        "the cap triggers archiving: {status:?}"
    );
    assert!(status.messages >= 2);
    assert!(writes
        .iter()
        .all(|((c, _), _)| c.as_ref() == Some(&b.general)));
    apply(&board, &mut states, &writes);
    // The oldest thread is archived whole, root and reply.
    let seg: &ArchiveState = &states[&(Some(b.general.clone()), 1)];
    let oldest = &b.board_room.recent_messages.messages[1];
    assert!(seg.messages.contains_key(&oldest.id()));
    let (again, status) = plan(&job, &states, 2.0);
    assert!(again.iter().all(|(_, d)| d.is_empty()), "idempotent");
    assert_eq!(status.messages, 0);

    // A forced run archives the staff room's threads into its category.
    let mut forced = job;
    forced.force = true;
    let (writes, _) = plan(&forced, &states, 3.0);
    apply(&board, &mut states, &writes);
    let (again, _) = plan(&forced, &states, 4.0);
    assert!(again.iter().all(|(_, d)| d.is_empty()), "idempotent forced");
}

#[test]
fn an_admin_archives_under_its_grant() {
    let b = HeadlessBoard::new();
    let board = b.owner.verifying_key();
    let view = b.index.materialize(&board);
    let none = |_: &VerifyingKey| None;
    let job = build_job(
        board,
        b.admin.clone(),
        b.board_input(),
        &none,
        Some((&b.index, &view)),
        false,
    );
    assert_eq!(job.grant, Some(b.admin_grant));
    assert!(job.owner_view.is_none(), "only the owner writes grants");
    assert_eq!(job.authority[&None].len(), 1, "the grant travels along");
    let mut states = BTreeMap::new();
    let (writes, _) = plan(&job, &states, 1.0);
    assert!(!writes.is_empty());
    apply(&board, &mut states, &writes);
    let heads = chain_heads(&states);
    assert!(heads.contains_key(&Key(b.admin.verifying_key())));
}

#[test]
fn the_owner_grants_new_admins_and_revokes_dropped_ones() {
    let mut b = HeadlessBoard::new();
    let board = b.owner.verifying_key();
    let view = b.index.materialize(&board);
    assert!(
        grant_records(&view, &BTreeMap::new()).is_empty(),
        "the admin holds a grant, the revoked one stays revoked"
    );
    let mut write = |body| {
        let r = IndexRecord::sign(&board, b.index.heads(), body, &b.owner).unwrap();
        b.index
            .apply_delta(&board, &IndexDelta { records: vec![r] })
            .unwrap();
    };
    write(IndexBody::AdminAdd {
        key: Key(b.bob.verifying_key()),
    });
    write(IndexBody::AdminRemove {
        key: Key(b.admin.verifying_key()),
        frontier: Frontier::default(),
    });
    let view = b.index.materialize(&board);
    let bodies = grant_records(&view, &BTreeMap::new());
    assert!(bodies.contains(&IndexBody::ArchivistGrant {
        key: Key(b.bob.verifying_key())
    }));
    assert!(bodies.iter().any(|x| matches!(
        x,
        IndexBody::ArchivistRevoke { grant, .. } if *grant == b.admin_grant
    )));
}

fn members(s: &ChatRoomStateV1) -> BTreeSet<MemberId> {
    s.members.members.iter().map(|m| m.member.id()).collect()
}

#[test]
fn the_owner_sync_invites_the_pending_member_and_removes_the_dropped_one() {
    let b = HeadlessBoard::new();
    let board = b.owner.verifying_key();
    let view = b.index.materialize(&board);
    let room_vk = b.staff_room_key.verifying_key();
    let bans = reconcile::board_bans(&b.board_room, &board);
    let p = reconcile::plan(&view, &b.staff, &room_vk, &b.staff_room, &bans);
    let alice = Key(b.alice.verifying_key());
    let dave = Key(b.dave.verifying_key());
    let admin = Key(b.admin.verifying_key());
    let mut want = vec![
        SyncAction::Invite(alice),
        SyncAction::Invite(admin),
        SyncAction::Remove(dave),
        SyncAction::AddDeputy(MemberId::from(&admin.0)),
    ];
    want.sort();
    assert_eq!(
        p.actions, want,
        "the access group and the admins are invited"
    );
    // An admin who is not a deputy of the room can do none of it.
    assert!(p
        .doable_by(&b.admin.verifying_key(), &room_vk, false)
        .is_empty());
    let mut secrets = b.staff_input().secrets;
    let deltas = reconcile::deltas(
        &b.staff_room,
        &room_vk,
        &mut secrets,
        &b.staff_room_key,
        &p.actions,
        now(),
    )
    .expect("River takes every delta");
    assert_eq!(
        deltas.len(),
        4,
        "bans, the rotation, the invites, the deputies"
    );
    assert!(secrets.contains_key(&1), "the rotation's secret is held");
    // Applied the way the network merges them, then normalized.
    let params = ChatRoomParametersV1 { owner: room_vk };
    let mut state = b.staff_room.clone();
    for d in &deltas {
        let parent = state.clone();
        freenet_scaffold::ComposableState::apply_delta(
            &mut state,
            &parent,
            &params,
            &Some(d.clone()),
        )
        .unwrap();
    }
    let state = state.normalized(&params).unwrap();
    assert_eq!(
        members(&state),
        [MemberId::from(&alice.0), MemberId::from(&admin.0)].into(),
        "Alice and the admin kept (they hold the current secret), Dave banned"
    );
    assert_eq!(
        state.member_info.deputies_of(MemberId::from(&room_vk)),
        &[MemberId::from(&admin.0)]
    );
    assert_eq!(state.secrets.current_version, 1);
    assert!(state
        .secrets
        .encrypted_secrets
        .iter()
        .any(|s| s.secret.member_id == MemberId::from(&alice.0) && s.secret.secret_version == 1));
    assert!(
        !state
            .secrets
            .encrypted_secrets
            .iter()
            .any(|s| s.secret.member_id == MemberId::from(&dave.0) && s.secret.secret_version == 1),
        "Dave never gets the new secret"
    );
    // Nothing left to do: idempotent.
    let again = reconcile::plan(&view, &b.staff, &room_vk, &state, &bans);
    assert!(again.actions.is_empty(), "{:?}", again.actions);
    let none = reconcile::deltas(
        &state,
        &room_vk,
        &mut secrets,
        &b.staff_room_key,
        &again.actions,
        now(),
    )
    .unwrap();
    assert!(none.is_empty());
}

#[test]
fn deputies_follow_the_moderators_and_admins() {
    let b = HeadlessBoard::new();
    let room_vk = b.staff_room_key.verifying_key();
    let dave = MemberId::from(&b.dave.verifying_key());
    let mut secrets = b.staff_input().secrets;
    let deltas = reconcile::deltas(
        &b.staff_room,
        &room_vk,
        &mut secrets,
        &b.staff_room_key,
        &[SyncAction::AddDeputy(dave)],
        now(),
    )
    .unwrap();
    let params = ChatRoomParametersV1 { owner: room_vk };
    let mut state = b.staff_room.clone();
    for d in &deltas {
        let parent = state.clone();
        freenet_scaffold::ComposableState::apply_delta(
            &mut state,
            &parent,
            &params,
            &Some(d.clone()),
        )
        .unwrap();
    }
    assert_eq!(
        state.member_info.deputies_of(MemberId::from(&room_vk)),
        &[dave]
    );
    let back = reconcile::deltas(
        &state,
        &room_vk,
        &mut secrets,
        &b.staff_room_key,
        &[SyncAction::RemoveDeputy(dave)],
        now(),
    )
    .unwrap();
    assert_eq!(back.len(), 1);
}

#[test]
fn a_room_input_reports_its_current_secret() {
    let b = HeadlessBoard::new();
    let s: RoomInput = b.staff_input();
    assert!(s.is_private());
    assert_eq!(s.current().map(|(_, v)| v), Some(0));
    assert!(!b.board_input().is_private());
}
