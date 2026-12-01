//! Example data for moderation on private boards (leftovers): two private
//! boards with the same history and a local board index whose words are
//! sealed (`forum::sealed`), one seen by a moderator and one by a plain
//! member, so both views show without a network
//! (`?private-moderation=1` in example-data builds, and native tests).
//!
//! Each board: categories General and Introductions (the second needs
//! approval, set by the layout editor's sealed record), the moderators' key
//! epoch, a thread retitled with a sealed title, a hidden post and a closed
//! thread whose reasons are sealed to the moderators, a warning to the
//! member sealed to the room, a report by the member sealed to the epoch,
//! and the member's thread waiting for approval.

use ed25519_dalek::SigningKey;
use freetalk_index_core::{
    IndexBody, IndexState, Key, MemberAction, ModAction, ModReason, ReasonCode,
};
use river_core::room_state::content::CategoryContentV1;
use river_core::room_state::member::MemberId;
use river_core::room_state::member_info::{AuthorizedMemberInfo, MemberInfo};
use river_core::room_state::message::{MessageId, RoomMessageBody};
use river_core::room_state::ChatRoomParametersV1;

use crate::components::conversation::seal::SealInput;
use crate::forum_fixture::{category, titled_reply, ForumWriter};
use crate::room_data::RoomData;

/// Who looks at an example private board.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Viewer {
    /// Max, an admin of the board's index: a moderator, who reads reasons.
    Moderator,
    /// Mia, a member who moderates nothing: she sees what moderation does,
    /// reads titles, notices and her warning, but no reason.
    Member,
}

/// The boards' names.
pub const MODERATOR_BOARD: &str = "Private board (you moderate)";
pub const MEMBER_BOARD: &str = "Private board (you are a member)";
/// The retitled thread's sealed title, and its original.
pub const RETITLED: &str = "Meetup on Saturday (retitled)";
pub const ORIGINAL_TITLE: &str = "meetup???";
/// The sealed reasons a moderator reads.
pub const HIDE_REASON: &str = "Posted a phone number; hidden until they agree.";
pub const CLOSE_REASON: &str = "Answered: the venue is booked.";
/// The warning to Mia, sealed to the room (she reads it).
pub const WARNING: &str = "Please keep personal details out of the board.";
/// Mia's report, sealed to the moderators' epoch.
pub const REPORT: &str = "This shares someone's phone number.";
/// Introductions' name, sealed in the index's layout record.
pub const INTRODUCTIONS: &str = "Introductions";

/// The keys of an example private board: its owner, Max (admin) and Mia.
pub struct Keys {
    pub owner: SigningKey,
    pub max: SigningKey,
    pub mia: SigningKey,
}

impl Keys {
    fn for_viewer(viewer: Viewer) -> Self {
        let base = match viewer {
            Viewer::Moderator => 0x71,
            Viewer::Member => 0x81,
        };
        Keys {
            owner: SigningKey::from_bytes(&[base; 32]),
            max: SigningKey::from_bytes(&[base + 1; 32]),
            mia: SigningKey::from_bytes(&[base + 2; 32]),
        }
    }
}

/// The example private board seen by `viewer`: the room (its `self_sk` the
/// viewer's) and its board index.
pub fn build(viewer: Viewer) -> (RoomData, IndexState, Keys) {
    let k = Keys::for_viewer(viewer);
    let name = match viewer {
        Viewer::Moderator => MODERATOR_BOARD,
        Viewer::Member => MEMBER_BOARD,
    };
    let mut scratch = crate::room_data::Rooms {
        map: Default::default(),
        current_room_key: None,
        removed_rooms: Default::default(),
        notification_modes: Default::default(),
        migrated_rooms: Vec::new(),
        room_order: Vec::new(),
    };
    let vk = scratch.create_new_room_with_name(
        k.owner.clone(),
        name.to_string(),
        "Priya Owner".to_string(),
        true,
    );
    let mut room = scratch.map.remove(&vk).expect("the board was created");
    room.key_migrated_to_delegate = true;
    let (secret, version) = room
        .get_secret()
        .map(|(s, v)| (*s, v))
        .expect("a private board holds its secret");
    let owner_id = MemberId::from(&vk);
    // Max and Mia, invited by the owner, with the room's secret and their
    // nicknames sealed to it.
    crate::category_rooms::reconcile::apply(
        &mut room,
        &k.owner,
        &[
            crate::category_rooms::reconcile::SyncAction::Invite(Key(k.max.verifying_key())),
            crate::category_rooms::reconcile::SyncAction::Invite(Key(k.mia.verifying_key())),
        ],
    )
    .expect("the invites apply");
    for (sk, nick) in [(&k.max, "Max Moderator"), (&k.mia, "Mia Member")] {
        room.room_state
            .member_info
            .member_info
            .push(AuthorizedMemberInfo::new_with_member_key(
                MemberInfo {
                    member_id: MemberId::from(&sk.verifying_key()),
                    version: 0,
                    preferred_nickname: crate::util::ecies::seal_bytes(
                        nick.as_bytes(),
                        &secret,
                        version,
                    ),
                    deputies: Vec::new(),
                },
                sk,
            ));
    }

    // Max is the owner's River deputy: a FreeTalk admin (the owner's client
    // mirrors deputies into the index's admins, as below).
    let deputy = freetalk_client::reconcile::deputies_update(
        &room.room_state,
        &k.owner,
        &[MemberId::from(&k.max.verifying_key())],
        &[],
    )
    .expect("the owner deputizes Max");
    room.room_state.member_info.member_info.push(deputy);

    // The room's posts, sealed.
    let seal = |body: RoomMessageBody| match body {
        RoomMessageBody::Public {
            content_type,
            content_version,
            data,
        } => SealInput::Raw(content_type, content_version, data).seal(&secret, version),
        b => b,
    };
    let start = crate::forum_fixture::now_ms() - 3 * 24 * 60 * 60 * 1000;
    let mut w = ForumWriter::new(
        owner_id,
        &mut room.room_state.recent_messages,
        start,
        53 * 60 * 1000,
    );
    let general = w.add(
        &k.owner,
        seal(category(
            "General",
            Some("Anything goes"),
            "#6366f1",
            None,
            None,
        )),
    );
    let intros = w.add(
        &k.owner,
        seal(category(
            INTRODUCTIONS,
            Some("Say hello; a moderator approves new threads"),
            "#10b981",
            None,
            None,
        )),
    );
    let meetup = w.add(
        &k.mia,
        seal(titled_reply(
            &general,
            ORIGINAL_TITLE,
            "When and where do we meet?",
        )),
    );
    let number = w.add(
        &k.mia,
        seal(titled_reply(
            &meetup,
            "",
            "Call me on 555-0100 to sort it out.",
        )),
    );
    let venue = w.add(
        &k.max,
        seal(titled_reply(
            &general,
            "Venue question (closed)",
            "Is the community hall free?",
        )),
    );
    let answer = w.add(
        &k.owner,
        seal(titled_reply(&venue, "", "Yes, it is booked for us.")),
    );
    let _waiting = w.add(
        &k.mia,
        seal(titled_reply(
            &intros,
            "Hi, I'm Mia (waiting for approval)",
            "New here!",
        )),
    );
    // Phase 7: an image sealed to the room's secret (crate::files::example).
    crate::files::example::add_sealed_post(&mut w, &k.owner, &general, version, &secret, &seal);
    w.finish();

    // The board index: Max is an admin; the moderators' epoch; then the
    // moderation, sealed as the UI seals it.
    let ov = vk;
    let mut state = IndexState::default();
    let mut write = |state: &mut IndexState, sk: &SigningKey, body: IndexBody| {
        let (_, kept) = state.write(&ov, body, sk).expect("example record signs");
        assert!(kept, "example record kept");
    };
    write(
        &mut state,
        &k.owner,
        IndexBody::AdminAdd {
            key: Key(k.max.verifying_key()),
        },
    );
    let view = state.materialize(&ov);
    let epoch = freetalk_client::writer::rotation(&k.owner, &state, &view, [0x5A; 32])
        .expect("the owner writes the moderators' first epoch");
    write(&mut state, &k.owner, epoch);
    let view = state.materialize(&ov);
    let keyring = freetalk_index_core::seal::Keyring::open(&state, &view, &k.max);
    let sealer = super::sealed::Sealer::new(
        Some(&keyring),
        super::sealed::sealable(&view),
        &room.secrets,
        room.current_secret_version,
    );
    let mut sealed = |state: &mut IndexState, sk: &SigningKey, body: IndexBody| {
        let body = sealer.seal_body(body).expect("example sealing");
        write(state, sk, body);
    };
    let intro_content = CategoryContentV1::new(
        INTRODUCTIONS.to_string(),
        Some("Say hello; a moderator approves new threads".to_string()),
        "#10b981".to_string(),
    );
    sealed(
        &mut state,
        &k.owner,
        super::category_admin::placement_record(
            intros.clone(),
            intro_content,
            None,
            None,
            Some(2),
            true,
        ),
    );
    sealed(
        &mut state,
        &k.max,
        IndexBody::Moderate {
            action: ModAction::Retitle {
                post: meetup.clone(),
                title: RETITLED.to_string(),
                sealed_title: None,
            },
            reason: ModReason::new(ReasonCode::Housekeeping, "A clearer title."),
        },
    );
    sealed(
        &mut state,
        &k.max,
        IndexBody::Moderate {
            action: ModAction::Hide {
                post: number.clone(),
            },
            reason: ModReason::new(ReasonCode::Abuse, HIDE_REASON),
        },
    );
    sealed(
        &mut state,
        &k.owner,
        IndexBody::Moderate {
            action: ModAction::Close {
                post: venue,
                frontier: [answer].into(),
                pages: Default::default(),
            },
            reason: ModReason::new(ReasonCode::Resolved, CLOSE_REASON),
        },
    );
    sealed(
        &mut state,
        &k.max,
        IndexBody::Member {
            action: MemberAction::Warn {
                member: Key(k.mia.verifying_key()),
            },
            reason: ModReason::new(ReasonCode::Abuse, WARNING),
        },
    );

    // Mia's report about the hidden post, sealed to the moderators' epoch
    // (and by River to the room).
    let (epoch_id, public) = view
        .epochs
        .get(&freetalk_index_core::EpochScope::Moderators)
        .and_then(|m| m.iter().next_back())
        .map(|(id, e)| (*id, e.public))
        .expect("the moderators' epoch");
    {
        use super::room_records::{
            ReportBodyV1, ReportContentV1, CONTENT_TYPE_REPORT, RECORD_VERSION,
        };
        let report = ReportContentV1::seal(
            epoch_id,
            &public,
            &k.mia,
            &ReportBodyV1 {
                target: number.clone(),
                code: ReasonCode::Abuse,
                text: REPORT.to_string(),
            },
        );
        let mut w = ForumWriter::new(
            owner_id,
            &mut room.room_state.recent_messages,
            crate::forum_fixture::now_ms() - 60 * 60 * 1000,
            60_000,
        );
        w.add(
            &k.mia,
            SealInput::Raw(CONTENT_TYPE_REPORT, RECORD_VERSION, report.encode())
                .seal(&secret, version),
        );
        w.finish();
    }

    room.room_state = room
        .room_state
        .normalized(&ChatRoomParametersV1 { owner: vk })
        .expect("the example private board normalizes");
    room.rebuild_private_actions_state();
    // The viewer.
    let me = match viewer {
        Viewer::Moderator => k.max.clone(),
        Viewer::Member => k.mia.clone(),
    };
    room.self_vk = Some(me.verifying_key());
    room.self_sk = Some(me);
    (room, state, k)
}

/// Registers both example private boards (rooms into `map`, indexes as
/// local indexes).
#[cfg(feature = "example-data")]
pub fn register(map: &mut std::collections::HashMap<ed25519_dalek::VerifyingKey, RoomData>) {
    for viewer in [Viewer::Moderator, Viewer::Member] {
        let (room, state, _) = build(viewer);
        crate::board_index::set_local(room.owner_vk, state);
        map.insert(room.owner_vk, room);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board_index::{BoardIndex, Source};
    use dioxus::prelude::*;

    fn view(
        viewer: Viewer,
    ) -> (
        crate::components::forum::BoardView,
        BoardIndex,
        RoomData,
        SigningKey,
    ) {
        let (room, state, keys) = build(viewer);
        let me = match viewer {
            Viewer::Moderator => keys.max,
            Viewer::Member => keys.mia,
        };
        let ix = BoardIndex::new(room.owner_vk, state, Source::Local);
        let dom = VirtualDom::new(|| rsx! {});
        let b = dom.in_scope(ScopeId::ROOT, || {
            crate::components::forum::board_view(&room, Some(&ix))
        });
        (b, ix, room, me)
    }

    #[test]
    fn the_public_index_holds_no_readable_words() {
        for viewer in [Viewer::Moderator, Viewer::Member] {
            let (_, state, _) = build(viewer);
            let bytes = state.encode();
            let hay = String::from_utf8_lossy(&bytes);
            for word in [
                RETITLED,
                HIDE_REASON,
                CLOSE_REASON,
                WARNING,
                INTRODUCTIONS,
                "clearer",
            ] {
                assert!(!hay.contains(word), "{word} is readable in the index");
            }
        }
    }

    #[test]
    fn a_moderator_reads_everything() {
        let (b, ix, room, me) = view(Viewer::Moderator);
        assert!(!b.is_public);
        let titles: Vec<&str> = b.messages.iter().map(|m| m.title.as_str()).collect();
        assert!(titles.contains(&RETITLED), "{titles:?}");
        assert!(!titles.contains(&ORIGINAL_TITLE));
        assert!(
            !b.messages.iter().any(|m| m.text.contains("555-0100")),
            "the hidden post is hidden"
        );
        let intros = b
            .messages
            .iter()
            .find(|m| m.is_category() && m.title == INTRODUCTIONS)
            .expect("Introductions, its sealed name opened");
        assert!(b.layouts.get(&intros.id).is_some_and(|l| l.moderated));
        assert!(b.queue.is_moderator);
        assert!(b.is_admin, "Max is the owner's deputy: the layout editor shows");
        assert!(b
            .queue
            .reports
            .iter()
            .any(|r| r.body.as_ref().is_some_and(|x| x.text == REPORT)));
        assert_eq!(
            b.queue.warnings.first().map(|w| w.reason.text.as_str()),
            Some(WARNING)
        );
        let names = std::collections::HashMap::new();
        let ring = crate::components::forum::queue::keyring(&ix, &me);
        let open = |r: &freetalk_index_core::ModReason| {
            crate::components::forum::queue::shown_reason(r, Some(&ring), &room.secrets)
        };
        let rows = crate::components::forum::audit::log_rows(&ix, &b, &names, &open);
        assert!(rows
            .iter()
            .any(|r| r.reason.as_deref().is_some_and(|t| t.contains(HIDE_REASON))));
    }

    #[test]
    fn a_member_sees_effects_titles_and_her_warning_but_no_reason() {
        let (b, ix, room, me) = view(Viewer::Member);
        let titles: Vec<&str> = b.messages.iter().map(|m| m.title.as_str()).collect();
        assert!(titles.contains(&RETITLED));
        assert!(!b.messages.iter().any(|m| m.text.contains("555-0100")));
        assert!(titles.contains(&INTRODUCTIONS));
        assert!(!b.queue.is_moderator);
        assert!(b.queue.reports.is_empty(), "reports are for moderators");
        assert_eq!(
            b.queue.warnings.first().map(|w| w.reason.text.as_str()),
            Some(WARNING),
            "the warning is sealed to the room: she reads it"
        );
        // Her waiting thread is shown to her, marked.
        assert!(!b.queue.own.is_empty());
        let names = std::collections::HashMap::new();
        let ring = crate::components::forum::queue::keyring(&ix, &me);
        let open = |r: &freetalk_index_core::ModReason| {
            crate::components::forum::queue::shown_reason(r, Some(&ring), &room.secrets)
        };
        let rows = crate::components::forum::audit::log_rows(&ix, &b, &names, &open);
        assert!(!rows
            .iter()
            .any(|r| r.reason.as_deref().is_some_and(|t| t.contains(HIDE_REASON))));
        assert!(rows.iter().any(|r| r
            .reason
            .as_deref()
            .is_some_and(|t| t.contains(crate::components::forum::sealed::SEALED_REASON))));
    }
}
