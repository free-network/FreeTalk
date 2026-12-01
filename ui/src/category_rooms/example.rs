//! Phase 5 example data: restricted categories on the sample board (debug
//! builds) and on the example data's forum board.
//!
//! The sample board (you own it):
//! - **Staff room**, restricted, with its room on this device: Alice (admin)
//!   and Bob (its moderator) are the room's deputies, Bob, Carol and Dave
//!   were invited, Mallory and Eve's board bans were copied in; threads by
//!   you and Carol, Bob's reply, and Alice's repost of Carol's "Draft budget"
//!   from General (the original is hidden). Alice has since removed Dave
//!   from its access group: the room still holds him, so the admin view
//!   lists "Remove Dave (removed from access, waiting for sync)".
//! - **Vault**, restricted, its room empty: its access group is empty, so
//!   the sync would only invite the admin.
//! - An ignored `CategoryRoom` record by Alice (not the owner).
//!
//! The example forum board (you are a member): "Moderators' lounge", whose
//! access group you are not in, so it shows its name only.

use ed25519_dalek::SigningKey;
use freetalk_index_core::fixtures::{
    add_example_category_rooms, ExampleCategoryRooms, ExampleCategoryRoomsInput, ExampleIndex,
};
use freetalk_index_core::{
    IndexBody, IndexDelta, IndexRecord, Key, ModAction, ModReason, ReasonCode,
};
use river_core::room_state::content::{ReplyContentV1, CONTENT_TYPE_REPLY, REPLY_CONTENT_VERSION};
use river_core::room_state::member::MemberId;
use river_core::room_state::message::{MessageId, RoomMessageBody};
use river_core::room_state::ChatRoomParametersV1;

use super::reconcile::{self, SyncAction};
use crate::components::conversation::seal::SealInput;
use crate::components::forum::repost::{RepostContentV1, CONTENT_TYPE_REPOST};
use crate::forum_fixture::{category, titled_reply, ForumWriter};
use crate::room_data::RoomData;

pub const STAFF_ROOM: &str = "Staff room";
pub const VAULT: &str = "Vault";
pub const MOVED_TITLE: &str = "Draft budget for the meetup";

/// What the sample board's room holds for phase 5.
pub struct MainRoomParts {
    pub staff: MessageId,
    pub vault: MessageId,
    /// Carol's post in General that Alice moved into the Staff room.
    pub moved: MessageId,
    pub moved_time_ms: u64,
}

/// Adds the two restricted categories and the post later moved to the
/// sample board's room.
pub fn add_main_room_parts(
    w: &mut ForumWriter<'_>,
    owner: &SigningKey,
    carol: &SigningKey,
    general: &MessageId,
) -> MainRoomParts {
    let staff = w.add(
        owner,
        category(
            STAFF_ROOM,
            Some("Restricted: the board's staff only"),
            "#64748b",
            Some("\u{1F512}"),
            None,
        ),
    );
    let vault = w.add(
        owner,
        category(
            VAULT,
            Some("Restricted, and empty so far"),
            "#334155",
            Some("\u{1F5C4}\u{FE0F}"),
            None,
        ),
    );
    let moved_time_ms = w.next_time_ms();
    let moved = w.add(
        carol,
        titled_reply(
            general,
            MOVED_TITLE,
            "Venue, snacks and a projector: about 200 in total. (Moved to the Staff room.)",
        ),
    );
    MainRoomParts {
        staff,
        vault,
        moved,
        moved_time_ms,
    }
}

/// The sample board's members who take part.
pub struct People<'a> {
    pub owner: &'a SigningKey,
    pub alice: &'a SigningKey,
    pub bob: &'a SigningKey,
    pub carol: &'a SigningKey,
    pub dave: &'a SigningKey,
}

fn sealed_reply(room: &RoomData, target: &MessageId, title: &str, text: &str) -> RoomMessageBody {
    let bytes = ReplyContentV1::new(
        text.to_string(),
        target.clone(),
        String::new(),
        String::new(),
    )
    .with_title(title.to_string())
    .encode();
    sealed(room, CONTENT_TYPE_REPLY, REPLY_CONTENT_VERSION, bytes)
}

fn sealed(room: &RoomData, content_type: u32, version: u32, bytes: Vec<u8>) -> RoomMessageBody {
    let (secret, v) = room
        .get_secret()
        .map(|(s, v)| (*s, v))
        .expect("a created private room holds its secret");
    SealInput::Raw(content_type, version, bytes).seal(&secret, v)
}

fn write(ix: &mut ExampleIndex, signer: &SigningKey, body: IndexBody) {
    let ov = ix.owner.verifying_key();
    let r = IndexRecord::sign(&ov, ix.state.heads(), body, signer).expect("example record");
    ix.state
        .apply_delta(&ov, &IndexDelta { records: vec![r] })
        .expect("example record applies");
}

/// The text of the report inside the Staff room (leftovers).
pub const STAFF_REPORT: &str = "Off-topic in the staff rota (reported from the Staff room).";

/// The sample board's restricted categories: their index records (on `ix`)
/// and their rooms, as the owner's device holds them.
pub fn sample_rooms(
    board: &RoomData,
    ix: &mut ExampleIndex,
    parts: &MainRoomParts,
    p: &People<'_>,
    moved_author_name: &str,
) -> (ExampleCategoryRooms, Vec<RoomData>) {
    let key = |s: &SigningKey| Key(s.verifying_key());
    let rec = add_example_category_rooms(
        ix,
        &ExampleCategoryRoomsInput {
            restricted: parts.staff.clone(),
            empty: parts.vault.clone(),
            access: [key(p.bob), key(p.carol)].into(),
            moderators: [key(p.bob)].into(),
            removed: key(p.dave),
        },
    );
    // Alice hides the moved original (phase 2's hide).
    write(
        ix,
        p.alice,
        IndexBody::Moderate {
            action: ModAction::Hide {
                post: parts.moved.clone(),
            },
            reason: ModReason::new(ReasonCode::Housekeeping, "Moved by repost"),
        },
    );

    // The Staff room as a sync before Dave's removal left it.
    let mut staff = super::create_room(p.owner, &parts.staff, STAFF_ROOM, "Sample Owner");
    let rsk = rec.room_key.clone();
    let mut actions: Vec<SyncAction> = [p.alice, p.bob, p.carol, p.dave]
        .iter()
        .map(|s| SyncAction::Invite(key(s)))
        .collect();
    actions.extend(
        reconcile::board_bans(board)
            .into_iter()
            .map(SyncAction::CopyBan),
    );
    actions.extend(
        [p.alice, p.bob]
            .iter()
            .map(|s| SyncAction::AddDeputy(MemberId::from(&s.verifying_key()))),
    );
    reconcile::apply(&mut staff, &rsk, &actions).expect("the example sync applies");
    {
        let start = crate::forum_fixture::now_ms() - 2 * 24 * 60 * 60 * 1000;
        let notes_body = sealed_reply(
            &staff,
            &parts.staff,
            "Staff meeting notes",
            "Only the access group reads this: it lives in the category's own private room.",
        );
        let reply = |room: &RoomData, target: &MessageId| {
            sealed_reply(room, target, "", "Noted. I'll take the weekend shift.")
        };
        let rota = sealed_reply(
            &staff,
            &parts.staff,
            "Moderation rota",
            "Who covers which days next month?",
        );
        let repost = sealed(
            &staff,
            CONTENT_TYPE_REPOST,
            1,
            RepostContentV1 {
                parent: Some(parts.staff.clone()),
                original: parts.moved.clone(),
                author: MemberId::from(&p.carol.verifying_key()),
                author_name: moved_author_name.to_string(),
                time_ms: parts.moved_time_ms as i64,
                title: MOVED_TITLE.to_string(),
                text:
                    "Venue, snacks and a projector: about 200 in total. (Moved to the Staff room.)"
                        .to_string(),
            }
            .encode(),
        );
        let owner_id = MemberId::from(&staff.owner_vk);
        let snapshot = staff.clone();
        let mut w = ForumWriter::new(
            owner_id,
            &mut staff.room_state.recent_messages,
            start,
            41 * 60 * 1000,
        );
        let notes = w.add(&rsk, notes_body);
        w.add(p.bob, reply(&snapshot, &notes));
        let rota = w.add(p.carol, rota);
        w.add(p.alice, repost);
        // Leftovers: FreeTalk's room records inside a category room. Carol
        // opts her thread into author moderation and hides Bob's off-topic
        // reply, and reports it to the moderators (sealed to their epoch,
        // then by River to the Staff room's secret).
        let off_topic = w.add(
            p.bob,
            sealed_reply(&snapshot, &rota, "", "Unrelated: anyone selling a bike?"),
        );
        use crate::components::forum::room_records::{
            ReportBodyV1, ReportContentV1, TopicModAction, TopicModContentV1, CONTENT_TYPE_REPORT,
            CONTENT_TYPE_TOPIC_MOD, RECORD_VERSION,
        };
        for action in [
            TopicModAction::OptIn { enabled: true },
            TopicModAction::Hide {
                reply: off_topic.clone(),
            },
        ] {
            let content = TopicModContentV1 {
                topic: rota.clone(),
                action,
            };
            w.add(
                p.carol,
                sealed(
                    &snapshot,
                    CONTENT_TYPE_TOPIC_MOD,
                    RECORD_VERSION,
                    content.encode(),
                ),
            );
        }
        let ov = ix.owner.verifying_key();
        let (epoch, _) = ix
            .state
            .materialize(&ov)
            .current_epoch(&freetalk_index_core::EpochScope::Moderators)
            .map(|(id, e)| (id, e.clone()))
            .expect("the sample board has a moderators' epoch");
        let epoch = crate::forum_fixture::epoch_of(ix, epoch);
        let report = ReportContentV1::seal(
            epoch.0,
            &epoch.1,
            p.carol,
            &ReportBodyV1 {
                target: off_topic,
                code: ReasonCode::OffTopic,
                text: STAFF_REPORT.to_string(),
            },
        );
        w.add(
            p.carol,
            sealed(
                &snapshot,
                CONTENT_TYPE_REPORT,
                RECORD_VERSION,
                report.encode(),
            ),
        );
        w.finish();
    }
    let params = ChatRoomParametersV1 {
        owner: staff.owner_vk,
    };
    staff.room_state = staff
        .room_state
        .normalized(&params)
        .expect("the Staff room normalizes");
    staff.rebuild_private_actions_state();
    staff.key_migrated_to_delegate = true;

    let mut vault = super::create_room(p.owner, &parts.vault, VAULT, "Sample Owner");
    vault.key_migrated_to_delegate = true;
    (rec, vec![staff, vault])
}

/// The example forum board's restricted category, which you (`me`) are not
/// in: "Moderators' lounge" (index-only, its room not on this device), and
/// an empty "Archive vault".
#[cfg(feature = "example-data")]
pub fn add_to_example_board(ix: &mut ExampleIndex, me: Key) -> (MessageId, MessageId) {
    use freenet_scaffold::util::FastHash;
    use std::collections::BTreeSet;
    let lounge = MessageId(FastHash(4_401));
    let vault = MessageId(FastHash(4_402));
    let owner = ix.owner.clone();
    for (id, name) in [(&lounge, "Moderators' lounge"), (&vault, "Archive vault")] {
        write(
            ix,
            &owner,
            IndexBody::category(
                id.clone(),
                Some(freetalk_index_core::fixtures::example_category(name, None)),
            ),
        );
    }
    let other = |b: u8| Key(SigningKey::from_bytes(&[b; 32]).verifying_key());
    let access: BTreeSet<Key> = [other(0xB5), other(0xB6)]
        .into_iter()
        .filter(|k| *k != me)
        .collect();
    add_example_category_rooms(
        ix,
        &ExampleCategoryRoomsInput {
            restricted: lounge.clone(),
            empty: vault.clone(),
            access,
            moderators: [other(0xB5)].into(),
            removed: other(0xB7),
        },
    );
    (lounge, vault)
}
