//! Phase 6 example data: archives for the sample board (debug builds) and
//! the example data's forum board. Local, never synced.
//!
//! On the sample board (you own it):
//! - **Off-topic** (its category lives only in the board index) holds 24
//!   archived threads the room pruned long ago, by you and by Zoe, a member
//!   the room no longer holds (her member record and nickname come from the
//!   archive): two pages beyond the one room post. The segments hold 18
//!   messages each, so the archive rolled over twice (segments 1 and 2 are
//!   sealed).
//! - **A purged archived thread**: "Spam from the old days" is tombstoned in
//!   its segment and its header marked removed; it never shows.
//! - **A revoked archivist**: Rita held an archivist grant; the owner revoked
//!   it with her first batch as the frontier. "Kept: archived by Rita" (in
//!   the frontier) shows; her later batch ("Ignored: archived by Rita after
//!   her revocation") is ignored, and the admin view lists it as Revoked.
//! - **A sealed segment**: the Staff room (a private category room) archived
//!   "Old staff minutes": ciphertext under the room's secret, its header's
//!   title sealed too.
//! - **An empty archive**: the Vault's category index exists and lists
//!   nothing.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ed25519_dalek::SigningKey;
use freetalk_archive_core::archivist::{Archivist, Limits, Reader, Slot};
use freetalk_archive_core::{ArchiveDelta, ArchiveState, BatchId, Ignored};
use freetalk_index_core::fixtures::ExampleIndex;
use freetalk_index_core::{ArchiveHead, IndexBody, IndexDelta, IndexRecord, Key, RecordId};
use river_core::room_state::member::{AuthorizedMember, Member, MemberId};
use river_core::room_state::member_info::{AuthorizedMemberInfo, MemberInfo};
use river_core::room_state::message::{AuthorizedMessageV1, MessageId};
use river_core::room_state::privacy::SealedBytes;
use river_core::ChatRoomStateV1;

use super::{SlotSource, SlotView};
use crate::forum_fixture::{titled_reply, ForumWriter};
use crate::room_data::RoomData;

pub const PURGED_TITLE: &str = "Spam from the old days";
pub const KEPT_BY_RITA: &str = "Kept: archived by Rita";
pub const IGNORED_BY_RITA: &str = "Ignored: archived by Rita after her revocation";
pub const STAFF_ARCHIVED: &str = "Old staff minutes";
pub const ZOE: &str = "Zoe Former";
/// Messages per segment in the example (the client's default is 1500).
pub const EXAMPLE_SEGMENT_MESSAGES: usize = 18;
/// Archived threads in Off-topic, besides Rita's and the purged one.
pub const ARCHIVED_THREADS: usize = 22;

fn write(ix: &mut ExampleIndex, body: IndexBody) -> RecordId {
    let ov = ix.owner.verifying_key();
    let r = IndexRecord::sign(&ov, ix.state.heads(), body, &ix.owner).expect("example record");
    let id = r.id();
    ix.state
        .apply_delta(&ov, &IndexDelta { records: vec![r] })
        .expect("example record applies");
    id
}

/// Applies `writes` to `states`, keeping what each archive ignored.
fn apply(
    owner: &ed25519_dalek::VerifyingKey,
    states: &mut BTreeMap<Slot, (ArchiveState, BTreeMap<BatchId, Ignored>)>,
    writes: &BTreeMap<Slot, ArchiveDelta>,
) {
    for (slot, d) in writes {
        let p = super::protocol::params(owner, slot, super::protocol::CURRENT_PROTOCOL);
        let e = states.entry(slot.clone()).or_default();
        let ig = e.0.apply_delta(&p, d).expect("example archive applies");
        e.1.extend(ig);
    }
}

fn snapshot(
    states: &BTreeMap<Slot, (ArchiveState, BTreeMap<BatchId, Ignored>)>,
) -> BTreeMap<Slot, ArchiveState> {
    states
        .iter()
        .map(|(k, (s, _))| (k.clone(), s.clone()))
        .collect()
}

/// An old room holding only what the example archives: the owner and Zoe.
fn old_room(owner: &SigningKey, zoe: &SigningKey) -> ChatRoomStateV1 {
    let owner_id = MemberId::from(&owner.verifying_key());
    let mut r = ChatRoomStateV1::default();
    r.configuration.configuration.max_recent_messages = 10_000;
    r.members.members.push(AuthorizedMember::new(
        Member {
            owner_member_id: owner_id,
            invited_by: owner_id,
            member_vk: zoe.verifying_key(),
        },
        owner,
    ));
    r.member_info
        .member_info
        .push(AuthorizedMemberInfo::new_with_member_key(
            MemberInfo {
                member_id: MemberId::from(&zoe.verifying_key()),
                version: 0,
                preferred_nickname: SealedBytes::public(ZOE.into()),
                deputies: Vec::new(),
            },
            zoe,
        ));
    r
}

fn reader(room: &RoomData) -> super::reader::RoomReader<'_> {
    super::reader::RoomReader {
        secrets: &room.secrets,
        private: room.is_private(),
        current: room.get_secret(),
    }
}

/// The sample board's archives (module docs). Adds Rita's archivist grant
/// and its revocation to `ix`. `staff`/`vault`: the restricted categories
/// and the Staff room (as the owner's device holds it).
pub fn sample_archives(
    board: &RoomData,
    ix: &mut ExampleIndex,
    staff: Option<(&MessageId, &RoomData)>,
    vault: Option<&MessageId>,
) -> BTreeMap<Slot, Arc<SlotView>> {
    let owner = ix.owner.clone();
    let ov = owner.verifying_key();
    let owner_id = MemberId::from(&ov);
    let zoe = SigningKey::from_bytes(&[0x5a; 32]);
    let off_topic = ix.off_topic.clone();
    let cats: BTreeSet<MessageId> = super::room_categories(board)
        .into_iter()
        .chain(ix.state.materialize(&ov).categories.keys().cloned())
        .collect();
    let mut states: BTreeMap<Slot, (ArchiveState, BTreeMap<BatchId, Ignored>)> = BTreeMap::new();
    let limits = Limits {
        segment_messages: EXAMPLE_SEGMENT_MESSAGES,
        ..Limits::default()
    };
    let public = super::reader::RoomReader {
        secrets: &board.secrets,
        private: false,
        current: None,
    };
    // Old threads, two months back, a day apart.
    let start = crate::forum_fixture::now_ms() - 60 * 24 * 60 * 60 * 1000;
    let mut old = old_room(&owner, &zoe);
    let mut purged_ids = BTreeSet::new();
    {
        let mut w = ForumWriter::new(owner_id, &mut old.recent_messages, start, 60 * 60 * 1000);
        for i in 0..ARCHIVED_THREADS {
            let (author, name) = if i % 2 == 0 {
                (&zoe, "Zoe")
            } else {
                (&owner, "you")
            };
            let root = w.add(
                author,
                titled_reply(
                    &off_topic,
                    &format!("Archived thread {:02}", i + 1),
                    &format!("Posted by {name} long ago; the room pruned it, the archive kept it."),
                ),
            );
            w.add(&zoe, titled_reply(&root, "", "A reply from the archive."));
        }
        let spam = w.add(
            &zoe,
            titled_reply(&off_topic, PURGED_TITLE, "Cheap tokens, act now!"),
        );
        purged_ids.insert(spam.clone());
        purged_ids.insert(w.add(&zoe, titled_reply(&spam, "", "More spam.")));
        w.finish();
    }
    let a = Archivist {
        board_owner: ov,
        room_owner: ov,
        fixed_category: None,
        signer: &owner,
        grant: None,
        authority: Vec::new(),
        categories: cats.clone(),
        limits,
    };
    let plan = a.plan(&old, &snapshot(&states), &public, &BTreeSet::new(), true);
    apply(&ov, &mut states, &plan.writes);
    // The purge: tombstones and a removed header.
    let plan = a.plan(&old, &snapshot(&states), &public, &purged_ids, false);
    apply(&ov, &mut states, &plan.writes);

    // Rita: granted, archives one thread, revoked with it as the frontier,
    // then archives another that every archive ignores.
    let rita = ix.revoked_admin.clone();
    let grant_body = IndexBody::ArchivistGrant {
        key: Key(rita.verifying_key()),
    };
    let grant = write(ix, grant_body);
    let grant_record = ix.state.records()[&grant].clone();
    let mut rita_room = old_room(&owner, &zoe);
    let later_ms = start + 40 * 24 * 60 * 60 * 1000;
    let (kept, ignored_root) = {
        let mut w = ForumWriter::new(owner_id, &mut rita_room.recent_messages, later_ms, 60_000);
        let kept = w.add(
            &zoe,
            titled_reply(
                &off_topic,
                KEPT_BY_RITA,
                "Rita archived this while she held her grant.",
            ),
        );
        let ignored = w.add(
            &zoe,
            titled_reply(
                &off_topic,
                IGNORED_BY_RITA,
                "Rita archived this after the owner revoked her grant: no reader shows it.",
            ),
        );
        w.finish();
        (kept, ignored)
    };
    let mut first = rita_room.clone();
    first.recent_messages.messages.retain(|m| m.id() == kept);
    let ra = Archivist {
        signer: &rita,
        grant: Some(grant),
        authority: vec![grant_record],
        ..Archivist {
            board_owner: ov,
            room_owner: ov,
            fixed_category: None,
            signer: &owner,
            grant: None,
            authority: Vec::new(),
            categories: cats.clone(),
            limits,
        }
    };
    let plan = ra.plan(&first, &snapshot(&states), &public, &BTreeSet::new(), true);
    apply(&ov, &mut states, &plan.writes);
    let me = Key(rita.verifying_key());
    let frontier: BTreeSet<ArchiveHead> = states
        .iter()
        .filter_map(|((c, s), (st, _))| {
            st.head_of(&me).map(|b| ArchiveHead {
                category: c.clone(),
                segment: *s,
                batch: b,
            })
        })
        .collect();
    let revoke = write(ix, IndexBody::ArchivistRevoke { grant, frontier });
    let revoke_record = ix.state.records()[&revoke].clone();
    // The owner's client carries the revocation into every archive.
    let slots: Vec<Slot> = states.keys().cloned().collect();
    let with_revocation: BTreeMap<Slot, ArchiveDelta> = slots
        .into_iter()
        .map(|s| {
            (
                s,
                ArchiveDelta {
                    authority: vec![revoke_record.clone()],
                    ..Default::default()
                },
            )
        })
        .collect();
    apply(&ov, &mut states, &with_revocation);
    let plan = ra.plan(
        &rita_room,
        &snapshot(&states),
        &public,
        &BTreeSet::new(),
        true,
    );
    apply(&ov, &mut states, &plan.writes);
    debug_assert!(!states
        .values()
        .any(|(s, _)| s.messages.contains_key(&ignored_root)));

    // The Staff room's sealed segment.
    if let Some((staff_cat, staff_room)) = staff {
        if let (Some(rsk), Some(c)) = (
            staff_room.self_sk.clone(),
            ix.state
                .materialize(&ov)
                .category_rooms
                .get(staff_cat)
                .cloned(),
        ) {
            let mut sroom = ChatRoomStateV1::default();
            sroom.configuration.configuration.max_recent_messages = 10_000;
            {
                let sealed = |title: &str, text: &str, target: &MessageId| {
                    let bytes = river_core::room_state::content::ReplyContentV1::new(
                        text.into(),
                        target.clone(),
                        String::new(),
                        String::new(),
                    )
                    .with_title(title.into())
                    .encode();
                    let (secret, v) = staff_room.get_secret().expect("the Staff room's secret");
                    crate::components::conversation::seal::SealInput::Raw(
                        river_core::room_state::content::CONTENT_TYPE_REPLY,
                        river_core::room_state::content::REPLY_CONTENT_VERSION,
                        bytes,
                    )
                    .seal(secret, v)
                };
                let mut w = ForumWriter::new(
                    MemberId::from(&staff_room.owner_vk),
                    &mut sroom.recent_messages,
                    start,
                    60 * 60 * 1000,
                );
                let root = w.add(
                    &rsk,
                    sealed(
                        STAFF_ARCHIVED,
                        "Archived from the Staff room: sealed like the room itself.",
                        staff_cat,
                    ),
                );
                w.add(&rsk, sealed("", "Minutes approved.", &root));
                w.finish();
            }
            let sa = Archivist {
                board_owner: ov,
                room_owner: staff_room.owner_vk,
                fixed_category: Some(staff_cat.clone()),
                signer: &owner,
                grant: None,
                authority: ix
                    .state
                    .records()
                    .get(&c.record)
                    .cloned()
                    .into_iter()
                    .collect(),
                categories: cats.clone(),
                limits,
            };
            let mine: BTreeMap<Slot, ArchiveState> = snapshot(&states)
                .into_iter()
                .filter(|((cat, _), _)| cat.as_ref() == Some(staff_cat))
                .collect();
            let plan = sa.plan(&sroom, &mine, &reader(staff_room), &BTreeSet::new(), true);
            apply(&ov, &mut states, &plan.writes);
        }
    }
    // The Vault's index: empty.
    if let Some(v) = vault {
        states.entry((Some(v.clone()), 0)).or_default();
    }
    states
        .into_iter()
        .map(|(slot, (s, ig))| (slot, Arc::new(SlotView::new(s, ig, SlotSource::Local))))
        .collect()
}

/// Whether a message is one of the example's archived ones (tests).
#[allow(dead_code)]
pub fn title_of(m: &AuthorizedMessageV1, room: &RoomData) -> String {
    match reader(room).title(m, None) {
        SealedBytes::Public { value } => String::from_utf8_lossy(&value).into_owned(),
        s => crate::util::ecies::unseal_text_or_placeholder(&s, &room.secrets),
    }
}

/// The example data's forum board: the same archives in its Off-topic
/// (archived threads over sealed segments, a purged thread, Rita's counted
/// and ignored batches), without restricted categories; the index gains
/// Rita's grant and its revocation.
#[cfg(feature = "example-data")]
pub fn register_example_board(room: &RoomData, ex: &mut ExampleIndex) {
    let slots = sample_archives(room, ex, None, None);
    super::set_local(room.owner_vk, slots);
    crate::board_index::set_local(room.owner_vk, ex.state.clone());
}
