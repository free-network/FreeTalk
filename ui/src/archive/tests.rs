//! Phase 6 on the sample board: what the example archives hold, and what a
//! reader sees through `forum::board_view` with them.

use std::collections::BTreeSet;
use std::sync::Arc;

use dioxus::prelude::*;
use freetalk_archive_core::Ignored;
use freetalk_index_core::Key;

use super::example::*;
use super::*;
use crate::board_index::{BoardIndex, Source};

fn sample() -> (
    RoomData,
    freetalk_index_core::fixtures::ExampleIndex,
    Vec<RoomData>,
    BTreeMap<Slot, Arc<SlotView>>,
) {
    crate::sample_board::build_sample_board_archived()
}

fn archives_of(owner: VerifyingKey, slots: BTreeMap<Slot, Arc<SlotView>>) -> BoardArchives {
    BoardArchives {
        owner,
        slots,
        revision: 0,
    }
}

/// `current_board` without signals: the rooms augmented as it does.
fn view(
    room: &RoomData,
    ix: &BoardIndex,
    rooms: &[RoomData],
    archives: &BoardArchives,
) -> crate::components::forum::BoardView {
    let restricted: BTreeSet<MessageId> = ix.view.category_rooms.keys().cloned().collect();
    let board = augment(room, &slots_for_room(archives, &restricted, None));
    let extra: Vec<(RoomData, Option<Arc<(RoomData, HashSet<MessageId>)>>)> = ix
        .view
        .category_rooms
        .iter()
        .filter_map(|(cat, c)| {
            rooms
                .iter()
                .find(|r| r.owner_vk == c.room_owner.0)
                .map(|r| {
                    (
                        r.clone(),
                        augment(r, &slots_for_room(archives, &restricted, Some(cat))),
                    )
                })
        })
        .collect();
    let refs: Vec<&RoomData> = extra
        .iter()
        .map(|(r, a)| a.as_ref().map_or(r, |a| &a.0))
        .collect();
    let dom = VirtualDom::new(|| rsx! {});
    dom.in_scope(ScopeId::ROOT, || {
        let mut b = crate::components::forum::board_view_merged(
            board.as_ref().map_or(room, |a| &a.0),
            Some(ix),
            &refs,
        );
        for a in board
            .iter()
            .chain(extra.iter().filter_map(|(_, a)| a.as_ref()))
        {
            b.archived.extend(a.1.iter().cloned());
        }
        b
    })
}

#[test]
fn the_sample_archives_hold_every_example_state() {
    let (room, ex, _rooms, slots) = sample();
    let off = Some(ex.off_topic.clone());
    // Rollover: segments 1 and 2 sealed, 3 open.
    assert_eq!(slots[&(off.clone(), 1)].view.sealed, Some(2));
    assert_eq!(slots[&(off.clone(), 2)].view.sealed, Some(3));
    assert!(slots.contains_key(&(off.clone(), 3)));
    assert!(slots[&(off.clone(), 3)].view.sealed.is_none());
    // The purged thread: tombstoned, its header removed.
    let index = &slots[&(off.clone(), 0)].view;
    let purged: Vec<_> = index.headers.values().filter(|h| h.removed).collect();
    assert_eq!(purged.len(), 1);
    assert!(slots.values().any(|s| !s.view.tombstones.is_empty()));
    // Rita's later batch is ignored as revoked, somewhere.
    assert!(slots
        .values()
        .any(|s| s.ignored.values().any(|i| *i == Ignored::Revoked)));
    // The index names her grant, revoked.
    let v = ex.state.materialize(&room.owner_vk);
    let rita = Key(ex.revoked_admin.verifying_key());
    assert!(v
        .archivists
        .values()
        .any(|a| a.key == rita && !a.revoked.is_empty()));
    // The Staff room's segment is ciphertext; its header title sealed.
    let staff = v
        .category_rooms
        .keys()
        .find(|c| slots.contains_key(&(Some((*c).clone()), 1)))
        .expect("an archived restricted category")
        .clone();
    let seg = &slots[&(Some(staff.clone()), 1)];
    assert!(seg
        .state
        .messages
        .values()
        .all(|m| m.message.content.is_private()));
    assert!(slots[&(Some(staff), 0)]
        .view
        .headers
        .values()
        .all(|h| h.title.is_private()));
    // An empty archive (the Vault's index).
    assert!(slots.values().any(|s| s.state.is_empty()));
    // Every example archive is canonical.
    for ((c, seg), s) in &slots {
        let p = protocol::params(
            &room.owner_vk,
            &(c.clone(), *seg),
            protocol::CURRENT_PROTOCOL,
        );
        freetalk_archive_core::ArchiveState::validate(&p, &s.state.encode())
            .unwrap_or_else(|e| panic!("{c:?}/{seg}: {e}"));
    }
}

#[test]
fn a_reader_sees_the_archived_threads_beside_the_room() {
    let (room, ex, rooms, slots) = sample();
    let ix = BoardIndex::new(room.owner_vk, ex.state.clone(), Source::Local);
    let archives = archives_of(room.owner_vk, slots);
    let b = view(&room, &ix, &rooms, &archives);
    let titles: Vec<String> = b
        .posts_in(Some(&ex.off_topic))
        .iter()
        .map(|m| m.title.clone())
        .collect();
    assert!(
        titles.len() > crate::components::forum::layout::THREADS_PER_PAGE,
        "{titles:?}"
    );
    assert!(titles.iter().any(|t| t == "Archived thread 01"));
    assert!(titles.iter().any(|t| t == KEPT_BY_RITA));
    assert!(!titles.iter().any(|t| t == IGNORED_BY_RITA));
    assert!(!titles.iter().any(|t| t == PURGED_TITLE));
    let archived = b
        .messages
        .iter()
        .find(|m| m.title == "Archived thread 01")
        .unwrap();
    assert!(b.archived.contains(&archived.id));
    assert_eq!(archived.author_name, ZOE, "named from the archive");
    assert_eq!(b.replies_to(&archived.id).len(), 1);
    // The Staff room's archived thread opens with the room's secret.
    assert!(b.messages.iter().any(|m| m.title == STAFF_ARCHIVED));
    // The room alone shows none of it.
    let alone = view(
        &room,
        &ix,
        &rooms,
        &archives_of(room.owner_vk, Default::default()),
    );
    assert!(!alone
        .messages
        .iter()
        .any(|m| m.title == "Archived thread 01"));
    assert!(alone.archived.is_empty());
}

#[test]
fn archive_now_on_the_sample_board_archives_its_threads_once() {
    let (room, ex, rooms, slots) = sample();
    let ix = BoardIndex::new(room.owner_vk, ex.state.clone(), Source::Local);
    let mut map = std::collections::HashMap::new();
    map.insert(room.owner_vk, room.clone());
    for r in &rooms {
        map.insert(r.owner_vk, r.clone());
    }
    let all = crate::room_data::Rooms {
        map,
        current_room_key: None,
        removed_rooms: Default::default(),
        notification_modes: Default::default(),
        migrated_rooms: Vec::new(),
        room_order: Vec::new(),
    };
    let job = runner::job_for(&all, &room.owner_vk, Some(&ix), true).expect("the owner archives");
    let states: BTreeMap<Slot, freetalk_archive_core::ArchiveState> = slots
        .iter()
        .map(|(k, v)| (k.clone(), v.state.clone()))
        .collect();
    let (writes, status) = runner::plan(&job, &states);
    assert!(status.threads > 5, "{status:?}");
    let mut after = states.clone();
    for (slot, d) in &writes {
        let p = protocol::params(&room.owner_vk, slot, protocol::CURRENT_PROTOCOL);
        after
            .entry(slot.clone())
            .or_default()
            .apply_delta(&p, d)
            .unwrap();
    }
    let (again, _) = runner::plan(&job, &after);
    assert!(
        again.iter().all(|(_, d)| d.is_empty()),
        "idempotent: {again:?}"
    );
    // Mallory's and Eve's posts (banned) are never copied.
    let banned: BTreeSet<_> = room
        .room_state
        .bans
        .0
        .iter()
        .map(|b| b.ban.banned_user)
        .collect();
    for s in after.values() {
        assert!(s
            .messages
            .values()
            .all(|m| !banned.contains(&m.message.author)));
    }
}

#[test]
fn the_owner_grants_admins_and_revokes_the_rest() {
    let (room, ex, _rooms, slots) = sample();
    let ix = BoardIndex::new(room.owner_vk, ex.state.clone(), Source::Local);
    let states: BTreeMap<Slot, freetalk_archive_core::ArchiveState> = slots
        .iter()
        .map(|(k, v)| (k.clone(), v.state.clone()))
        .collect();
    let bodies = runner::grant_records(&ix, &runner::chain_heads(&states));
    // Alice (the admin) has no grant yet; Rita's is already revoked.
    assert_eq!(bodies.len(), 1, "{bodies:?}");
    assert!(matches!(
        bodies[0],
        freetalk_index_core::IndexBody::ArchivistGrant { key } if key == Key(ex.admin.verifying_key())
    ));
}
