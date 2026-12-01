//! `freetalk sync` passes over the fixture board (`freetalk_client::fixtures`)
//! against an in-memory node that merges like the contracts do.

use std::collections::HashMap;

use anyhow::{anyhow, Result};
use ed25519_dalek::VerifyingKey;
use freenet_scaffold::ComposableState;
use freenet_stdlib::prelude::{ContractCode, ContractInstanceId, ContractKey, Parameters};
use freetalk_archive_core::{ArchiveDelta, ArchiveParamsV1, ArchiveState};
use freetalk_client::fixtures::HeadlessBoard;
use freetalk_client::protocol::{archive, index};
use freetalk_index_core::{IndexDelta, IndexState};
use river_core::room_state::member::MemberId;
use river_core::room_state::{ChatRoomParametersV1, ChatRoomStateV1, ChatRoomStateV1Delta};

use super::sync::{Got, Net, Options, Rooms, Syncer};

#[allow(clippy::large_enum_variant)]
enum Held {
    Index(IndexState),
    Archive(ArchiveParamsV1, ArchiveState),
}

/// FreeTalk's contracts: merges PUTs and applies UPDATEs as the contracts
/// do, and counts the writes.
struct FakeNet {
    board: VerifyingKey,
    held: HashMap<ContractInstanceId, Held>,
    puts: usize,
    updates: usize,
}

impl FakeNet {
    fn new(board: VerifyingKey) -> Self {
        FakeNet {
            board,
            held: HashMap::new(),
            puts: 0,
            updates: 0,
        }
    }
}

impl Net for FakeNet {
    async fn get(&mut self, id: ContractInstanceId) -> Result<Got> {
        Ok(match self.held.get(&id) {
            Some(Held::Index(s)) => Got::State(s.encode()),
            Some(Held::Archive(_, s)) => Got::State(s.encode()),
            None => Got::Missing,
        })
    }

    async fn put(&mut self, code: &[u8], params: Vec<u8>, state: Vec<u8>) -> Result<()> {
        self.puts += 1;
        let id = *ContractKey::from_params_and_code(
            Parameters::from(params.clone()),
            ContractCode::from(code.to_vec()),
        )
        .id();
        if code == index::INDEX_CONTRACT_WASM {
            let s = IndexState::validate(&self.board, &state).map_err(|e| anyhow!("{e}"))?;
            match self
                .held
                .entry(id)
                .or_insert(Held::Index(IndexState::default()))
            {
                Held::Index(h) => h.merge(&self.board, &s).map_err(|e| anyhow!("{e}"))?,
                Held::Archive(..) => return Err(anyhow!("not an index")),
            }
        } else {
            let p: ArchiveParamsV1 = ciborium::de::from_reader(params.as_slice())?;
            let s = ArchiveState::validate(&p, &state).map_err(|e| anyhow!("{e}"))?;
            match self
                .held
                .entry(id)
                .or_insert(Held::Archive(p.clone(), ArchiveState::default()))
            {
                Held::Archive(p, h) => {
                    h.merge(p, &s).map_err(|e| anyhow!("{e}"))?;
                }
                Held::Index(_) => return Err(anyhow!("not an archive")),
            }
        }
        Ok(())
    }

    async fn update(&mut self, key: ContractKey, delta: Vec<u8>) -> Result<()> {
        self.updates += 1;
        match self.held.get_mut(key.id()) {
            Some(Held::Index(h)) => {
                let d: IndexDelta = ciborium::de::from_reader(delta.as_slice())?;
                h.apply_delta(&self.board, &d).map_err(|e| anyhow!("{e}"))
            }
            Some(Held::Archive(p, h)) => {
                let d: ArchiveDelta = ciborium::de::from_reader(delta.as_slice())?;
                h.apply_delta(p, &d).map(|_| ()).map_err(|e| anyhow!("{e}"))
            }
            None => Err(anyhow!("missing contract: {}", key.id())),
        }
    }
}

/// River's rooms: deltas applied as the room contract applies them.
struct FakeRooms(HashMap<VerifyingKey, ChatRoomStateV1>);

impl Rooms for FakeRooms {
    async fn room(&mut self, owner: &VerifyingKey) -> Result<Option<ChatRoomStateV1>> {
        Ok(self.0.get(owner).cloned())
    }

    async fn send(&mut self, owner: &VerifyingKey, delta: &ChatRoomStateV1Delta) -> Result<()> {
        let params = ChatRoomParametersV1 { owner: *owner };
        let s = self.0.get_mut(owner).ok_or_else(|| anyhow!("no room"))?;
        let parent = s.clone();
        s.apply_delta(&parent, &params, &Some(delta.clone()))
            .map_err(|e| anyhow!("{e:?}"))?;
        *s = s.normalized(&params).map_err(|e| anyhow!(e))?;
        Ok(())
    }
}

const ALL: Options = Options {
    archive: true,
    category_rooms: true,
    index: true,
    force: false,
};

fn setup(b: &HeadlessBoard) -> (FakeNet, FakeRooms) {
    let board = b.owner.verifying_key();
    let mut net = FakeNet::new(board);
    net.held.insert(
        *index::board_index_key(&board).id(),
        Held::Index(b.index.clone()),
    );
    let rooms = FakeRooms(HashMap::from([
        (board, b.board_room.clone()),
        (b.staff_room_key.verifying_key(), b.staff_room.clone()),
    ]));
    (net, rooms)
}

fn members(s: &ChatRoomStateV1) -> Vec<MemberId> {
    let mut v: Vec<MemberId> = s.members.members.iter().map(|m| m.member.id()).collect();
    v.sort();
    v
}

#[tokio::test]
async fn the_owner_archives_past_the_cap_syncs_the_category_room_and_a_second_pass_does_nothing() {
    let b = HeadlessBoard::new();
    let board = b.owner.verifying_key();
    let (mut net, mut rooms) = setup(&b);
    let mut s = Syncer::new(board, b.owner.clone(), HashMap::new());

    let r = s.pass(&mut net, &mut rooms, ALL).await.unwrap();
    assert_eq!(r.role, "owner");
    assert!(r.index_on_network);
    assert_eq!(r.grants_written, 0, "the admin holds a grant already");
    let a = r.archive.clone().expect("the owner archives");
    assert!(a.threads >= 1 && a.messages >= 2, "{a:?}");
    assert!(a.pushed >= 2, "a category index and a segment: {a:?}");
    assert_eq!(a.re_put, 0);
    // The archive is on the network: General's segment 1 holds the oldest thread.
    let seg = archive::archive_key(&board, &(Some(b.general.clone()), 1));
    let Some(Held::Archive(_, held)) = net.held.get(seg.id()) else {
        panic!("segment 1 written");
    };
    assert!(held
        .messages
        .contains_key(&b.board_room.recent_messages.messages[1].id()));
    // The staff room: Alice and the admin invited, Dave banned, the admin
    // made a deputy, the secret rotated.
    assert_eq!(r.category_rooms.len(), 1);
    assert_eq!(
        r.category_rooms[0].applied.len(),
        4,
        "{:?}",
        r.category_rooms
    );
    let staff = &rooms.0[&b.staff_room_key.verifying_key()];
    let mut want = vec![
        MemberId::from(&b.alice.verifying_key()),
        MemberId::from(&b.admin.verifying_key()),
    ];
    want.sort();
    assert_eq!(members(staff), want);
    assert_eq!(staff.secrets.current_version, 1);

    // Idempotent: nothing more to archive, push or apply.
    let (puts, updates) = (net.puts, net.updates);
    let r = s.pass(&mut net, &mut rooms, ALL).await.unwrap();
    let a = r.archive.unwrap();
    assert_eq!((a.messages, a.pushed), (0, 0));
    assert!(r.category_rooms[0].applied.is_empty());
    assert_eq!((net.puts, net.updates), (puts, updates), "no writes");

    // The network loses a segment (eviction under storage pressure): the
    // next pass PUTs it back from the copy it holds.
    net.held.remove(seg.id());
    let r = s.pass(&mut net, &mut rooms, ALL).await.unwrap();
    assert_eq!(r.archive.unwrap().re_put, 1);
    assert!(net.held.contains_key(seg.id()));

    // A fresh riverctl (or the app) reading it all sees the same, and has
    // nothing to add.
    let mut fresh = Syncer::new(board, b.owner.clone(), HashMap::new());
    let r = fresh.pass(&mut net, &mut rooms, ALL).await.unwrap();
    assert_eq!(r.archive.unwrap().pushed, 0);
}

#[tokio::test]
async fn an_admin_archives_under_its_grant_and_leaves_invites_to_the_owner() {
    let b = HeadlessBoard::new();
    let board = b.owner.verifying_key();
    let (mut net, mut rooms) = setup(&b);
    let mut s = Syncer::new(board, b.admin.clone(), HashMap::new());
    let r = s.pass(&mut net, &mut rooms, ALL).await.unwrap();
    assert_eq!(r.role, "admin");
    assert!(r.archive.unwrap().messages >= 2);
    assert_eq!(r.grants_written, 0, "only the owner writes grants");
    assert!(
        r.notes
            .iter()
            .any(|n| n.contains("not a member of its room")),
        "{:?}",
        r.notes
    );
    // The staff room is untouched.
    assert_eq!(
        members(&rooms.0[&b.staff_room_key.verifying_key()]),
        members(&b.staff_room)
    );

    // Once the owner invited the admin, the admin can sync the room's bans
    // but still not its invites.
    let mut owner = Syncer::new(board, b.owner.clone(), HashMap::new());
    owner
        .pass(
            &mut net,
            &mut rooms,
            Options {
                archive: false,
                ..ALL
            },
        )
        .await
        .unwrap();
    let r = s.pass(&mut net, &mut rooms, ALL).await.unwrap();
    assert!(r.category_rooms[0].applied.is_empty(), "nothing left");
}

#[tokio::test]
async fn a_revoked_archivist_has_nothing_to_sync() {
    let b = HeadlessBoard::new();
    let (mut net, mut rooms) = setup(&b);
    let mut s = Syncer::new(b.owner.verifying_key(), b.rita.clone(), HashMap::new());
    let e = s.pass(&mut net, &mut rooms, ALL).await.unwrap_err();
    assert!(e.to_string().contains("nothing to sync"), "{e}");
}

#[tokio::test]
async fn an_index_only_at_an_earlier_generation_is_read_and_copied_forward() {
    let b = HeadlessBoard::new();
    let board = b.owner.verifying_key();
    let legacy = index::legacy_board_index_keys(&board);
    let Some(old) = legacy.first() else {
        return; // no earlier generation listed
    };
    let (mut net, mut rooms) = setup(&b);
    let held = net
        .held
        .remove(index::board_index_key(&board).id())
        .unwrap();
    net.held.insert(*old.id(), held);
    let mut s = Syncer::new(board, b.owner.clone(), HashMap::new());
    let r = s
        .pass(
            &mut net,
            &mut rooms,
            Options {
                archive: false,
                ..ALL
            },
        )
        .await
        .unwrap();
    assert!(r.index_on_network, "PUT at the current key");
    let Some(Held::Index(now)) = net.held.get(index::board_index_key(&board).id()) else {
        panic!("copied forward");
    };
    assert!(
        b.index.records().keys().all(|id| now.records().contains_key(id)),
        "every record of the old generation carried forward"
    );
    // The category room sync ran on the index read from the old key.
    assert_eq!(r.category_rooms.len(), 1);
}

/// The owner makes Bob a River deputy; one headless pass mirrors him into
/// the index's admins and grants him an archivist grant, and a second pass
/// writes nothing.
#[tokio::test]
async fn a_new_river_deputy_becomes_an_index_admin_and_archivist() {
    let b = HeadlessBoard::new();
    let board = b.owner.verifying_key();
    let (mut net, mut rooms) = setup(&b);
    let bob = MemberId::from(&b.bob.verifying_key());
    let info = freetalk_client::reconcile::deputies_update(&b.board_room, &b.owner, &[bob], &[])
        .expect("Bob becomes a deputy");
    rooms
        .send(
            &board,
            &ChatRoomStateV1Delta {
                member_info: Some(vec![info]),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let mut s = Syncer::new(board, b.owner.clone(), HashMap::new());
    let r = s.pass(&mut net, &mut rooms, ALL).await.unwrap();
    assert!(r.index_written >= 1, "{r:?}");
    assert_eq!(r.grants_written, 1);
    let Some(Held::Index(now)) = net.held.get(index::board_index_key(&board).id()) else {
        panic!("index held");
    };
    let view = now.materialize(&board);
    let bob_key = freetalk_index_core::Key(b.bob.verifying_key());
    assert!(view.admins.contains(&bob_key));
    assert!(view.archivist_grant(&bob_key).is_some());
    // The room's General category is mirrored into the index too.
    assert!(view.categories.contains_key(&b.general));
    let r = s.pass(&mut net, &mut rooms, ALL).await.unwrap();
    assert_eq!((r.index_written, r.grants_written), (0, 0));
}

/// Leftovers: an index with more heads than one record lists (an admin's
/// burst); the owner's headless pass folds them before it writes, and the
/// held index ends with one head.
#[tokio::test]
async fn the_owners_pass_folds_a_wide_index_before_writing() {
    let mut b = HeadlessBoard::new();
    b.widen(100);
    assert!(b.index.heads().len() > 64);
    let board = b.owner.verifying_key();
    let (mut net, mut rooms) = setup(&b);
    let bob = MemberId::from(&b.bob.verifying_key());
    let info = freetalk_client::reconcile::deputies_update(&b.board_room, &b.owner, &[bob], &[])
        .expect("Bob becomes a deputy");
    rooms
        .send(
            &board,
            &ChatRoomStateV1Delta {
                member_info: Some(vec![info]),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let mut s = Syncer::new(board, b.owner.clone(), HashMap::new());
    let r = s.pass(&mut net, &mut rooms, ALL).await.unwrap();
    assert!(r.index_written >= 1, "{r:?}");
    let Some(Held::Index(now)) = net.held.get(index::board_index_key(&board).id()) else {
        panic!("index held");
    };
    assert!(now
        .records()
        .values()
        .any(|r| matches!(r.body, freetalk_index_core::IndexBody::Fold)));
    assert_eq!(now.heads().len(), 1);
    assert!(now
        .materialize(&board)
        .admins
        .contains(&freetalk_index_core::Key(b.bob.verifying_key())));
}

/// An admin's key mirrors categories but never changes the admins.
#[tokio::test]
async fn an_admin_mirrors_categories_but_not_admins() {
    let b = HeadlessBoard::new();
    let board = b.owner.verifying_key();
    let (mut net, mut rooms) = setup(&b);
    let mut s = Syncer::new(board, b.admin.clone(), HashMap::new());
    s.pass(&mut net, &mut rooms, ALL).await.unwrap();
    let Some(Held::Index(now)) = net.held.get(index::board_index_key(&board).id()) else {
        panic!("index held");
    };
    let view = now.materialize(&board);
    assert!(view.categories.contains_key(&b.general));
    assert_eq!(view.admins, b.index.materialize(&board).admins);
}
