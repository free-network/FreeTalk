//! FreeTalk's post title rule, enforced by the room contract.
//!
//! A PUBLIC text or reply message whose title is longer than the room's
//! `effective_max_title_size()` bytes, or holds `\n` or `\r`, is not admitted:
//! it is skipped on arrival and dropped where held, by one rule, exactly as a
//! message over `max_message_size` is (merge-laws.md). It is never an `Err`,
//! so a peer holding one never fails a merge.

use ed25519_dalek::SigningKey;
use freenet_scaffold::ComposableState;
use river_core::room_state::configuration::{AuthorizedConfigurationV1, Configuration};
use river_core::room_state::content::{ReplyContentV1, CONTENT_TYPE_REPLY, REPLY_CONTENT_VERSION};
use river_core::room_state::member::MemberId;
use river_core::room_state::message::{
    AuthorizedMessageV1, MessageId, MessageV1, MessagesV1, RoomMessageBody,
};
use river_core::room_state::{ChatRoomParametersV1, ChatRoomStateV1};
use std::time::{Duration, SystemTime};

const MAX_TITLE: usize = 20;

fn owner() -> SigningKey {
    SigningKey::from_bytes(&[7; 32])
}

fn params(owner: &SigningKey) -> ChatRoomParametersV1 {
    ChatRoomParametersV1 {
        owner: owner.verifying_key(),
    }
}

fn room(owner: &SigningKey) -> ChatRoomStateV1 {
    let owner_id: MemberId = owner.verifying_key().into();
    ChatRoomStateV1 {
        configuration: AuthorizedConfigurationV1::new(
            Configuration {
                owner_member_id: owner_id,
                max_title_size: Some(MAX_TITLE),
                ..Default::default()
            },
            owner,
        ),
        ..Default::default()
    }
}

/// An owner-signed message, `secs` seconds ago (distinct times keep the
/// order deterministic).
fn msg(owner: &SigningKey, secs: u64, content: RoomMessageBody) -> AuthorizedMessageV1 {
    let owner_id: MemberId = owner.verifying_key().into();
    AuthorizedMessageV1::new(
        MessageV1 {
            room_owner: owner_id,
            author: owner_id,
            time: (SystemTime::now() - Duration::from_secs(secs)).into(),
            content,
        },
        owner,
    )
}

fn post(owner: &SigningKey, secs: u64, title: &str) -> AuthorizedMessageV1 {
    msg(
        owner,
        secs,
        RoomMessageBody::public_post(title.to_string(), "body".to_string()),
    )
}

fn titled_reply(owner: &SigningKey, secs: u64, title: &str) -> AuthorizedMessageV1 {
    let reply = ReplyContentV1::new(
        "reply".to_string(),
        MessageId(freenet_scaffold::util::FastHash(1)),
        "a".to_string(),
        "b".to_string(),
    )
    .with_title(title.to_string());
    msg(
        owner,
        secs,
        RoomMessageBody::public_raw(CONTENT_TYPE_REPLY, REPLY_CONTENT_VERSION, reply.encode()),
    )
}

fn apply(
    state: &ChatRoomStateV1,
    held: Vec<AuthorizedMessageV1>,
    delta: Option<Vec<AuthorizedMessageV1>>,
) -> Vec<AuthorizedMessageV1> {
    let owner = owner();
    let mut messages = MessagesV1 {
        messages: held,
        ..Default::default()
    };
    messages
        .apply_delta(state, &params(&owner), &delta)
        .expect("a title over the limit is skipped, never an Err");
    messages.messages
}

#[test]
fn over_long_title_is_skipped_on_arrival() {
    let owner = owner();
    let state = room(&owner);
    let ok = post(&owner, 3, &"t".repeat(MAX_TITLE));
    let long = post(&owner, 2, &"t".repeat(MAX_TITLE + 1));
    let long_reply = titled_reply(&owner, 1, &"r".repeat(MAX_TITLE + 1));
    let kept = apply(&state, vec![], Some(vec![ok.clone(), long, long_reply]));
    assert_eq!(kept, vec![ok]);
}

#[test]
fn over_long_title_is_dropped_where_held() {
    let owner = owner();
    let state = room(&owner);
    let ok = post(&owner, 2, "fine");
    let long = post(&owner, 1, &"t".repeat(MAX_TITLE + 1));
    // Held as a full-state PUT could leave it: `verify` does not check titles.
    assert_eq!(
        apply(&state, vec![ok.clone(), long.clone()], None),
        vec![ok.clone()]
    );
    // A non-empty delta drops it as well.
    let other = post(&owner, 3, "other");
    assert_eq!(
        apply(&state, vec![ok.clone(), long], Some(vec![other.clone()])),
        vec![other, ok]
    );
}

#[test]
fn title_with_a_line_break_is_dropped() {
    let owner = owner();
    let state = room(&owner);
    let lf = post(&owner, 4, "two\nlines");
    let cr = post(&owner, 3, "two\rlines");
    let reply = titled_reply(&owner, 2, "re\n");
    assert!(apply(
        &state,
        vec![],
        Some(vec![lf.clone(), cr.clone(), reply.clone()])
    )
    .is_empty());
    assert!(apply(&state, vec![lf, cr, reply], None).is_empty());
}

#[test]
fn untitled_and_non_text_messages_are_unaffected() {
    let owner = owner();
    let mut state = room(&owner);
    // Even a room whose title limit is below any title keeps untitled posts.
    state.configuration.configuration.max_title_size = Some(1);
    let plain = msg(
        &owner,
        4,
        RoomMessageBody::public("a\nmulti-line\r\nbody".to_string()),
    );
    let untitled_post = post(&owner, 3, "");
    let reply = msg(
        &owner,
        2,
        RoomMessageBody::reply(
            "reply\n".to_string(),
            plain.id(),
            "name\n".to_string(),
            "preview\n".to_string(),
        ),
    );
    // Undecodable text content counts as untitled.
    let garbage = msg(
        &owner,
        1,
        RoomMessageBody::public_raw(
            river_core::room_state::content::CONTENT_TYPE_TEXT,
            1,
            vec![0xff, 0x00, 0x7b],
        ),
    );
    let all = vec![plain, untitled_post, reply, garbage];
    assert_eq!(apply(&state, vec![], Some(all.clone())), all);
    assert_eq!(apply(&state, all.clone(), None), all);
}

#[test]
fn legacy_configuration_uses_the_default_title_limit() {
    let owner = owner();
    let mut state = room(&owner);
    state.configuration.configuration.max_title_size = None;
    let max = state.configuration.configuration.effective_max_title_size();
    let ok = post(&owner, 2, &"t".repeat(max));
    let long = post(&owner, 1, &"t".repeat(max + 1));
    assert_eq!(
        apply(&state, vec![], Some(vec![ok.clone(), long])),
        vec![ok]
    );
}

#[test]
fn zero_title_limit_fails_the_value_check() {
    let owner = owner();
    let p = params(&owner);
    let mut config = room(&owner).configuration.configuration;
    assert!(config.check_values(&p).is_ok());
    config.max_title_size = None;
    assert!(config.check_values(&p).is_ok(), "legacy None stays valid");
    config.max_title_size = Some(0);
    let err = config.check_values(&p).unwrap_err();
    assert!(err.contains("max_title_size"), "{err}");
}

fn merged(a: &ChatRoomStateV1, b: &ChatRoomStateV1) -> ChatRoomStateV1 {
    let mut out = a.clone();
    out.merge_from(&params(&owner()), b)
        .expect("a held over-long title never fails a merge");
    out
}

fn bytes(state: &ChatRoomStateV1) -> Vec<u8> {
    let mut out = Vec::new();
    ciborium::into_writer(state, &mut out).unwrap();
    out
}

#[test]
fn merge_laws_hold_with_an_over_long_title() {
    let owner = owner();
    let p = params(&owner);
    let base = room(&owner);

    let mut a = base.clone();
    a.recent_messages.messages = vec![post(&owner, 5, "a")];
    let a = a.normalized(&p).unwrap();

    // `b` holds a validly signed post with an over-long title, as a peer on
    // an older WASM (or a full-state PUT) could.
    let mut b = base.clone();
    b.recent_messages.messages = vec![
        post(&owner, 4, "b"),
        post(&owner, 3, &"t".repeat(MAX_TITLE + 1)),
        post(&owner, 2, "line\nbreak"),
    ];

    let ab = merged(&a, &b);
    let ba = merged(&b, &a);
    assert_eq!(bytes(&ab), bytes(&ba), "commutativity");
    assert_eq!(ab.recent_messages.messages.len(), 2);
    assert_eq!(bytes(&merged(&ab, &ab)), bytes(&ab), "idempotence");
    assert_eq!(bytes(&merged(&ab, &a)), bytes(&ab), "absorbs a");
    assert_eq!(bytes(&merged(&ab, &b)), bytes(&ab), "absorbs b");
    // The merge output is canonical, so the contract's validate accepts it.
    ab.validate_whole_state(&p, &bytes(&ab))
        .expect("merged state is a cleanup fixpoint");
}
