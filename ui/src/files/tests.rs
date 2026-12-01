//! Who may show images, and what a reference shows.

use super::*;
use crate::components::forum::ForumMessage;
use freetalk_file_core::client::build_public;
use freetalk_file_core::media::examples;
use freetalk_index_core::{IndexBody, IndexDelta, IndexRecord, IndexState, Principal};
use river_core::room_state::member::MemberId;

fn sk(b: u8) -> ed25519_dalek::SigningKey {
    ed25519_dalek::SigningKey::from_bytes(&[b; 32])
}

fn msg(
    id: i64,
    author: &ed25519_dalek::SigningKey,
    parent: Option<i64>,
    text: &str,
    category: bool,
) -> ForumMessage {
    let mut m = crate::components::forum::tests::msg(id, parent, category);
    m.author_id = MemberId::from(&author.verifying_key());
    m.text = text.to_string();
    m
}

fn write(
    state: &mut IndexState,
    owner: &ed25519_dalek::SigningKey,
    signer: &ed25519_dalek::SigningKey,
    body: IndexBody,
) {
    let r = IndexRecord::sign(&owner.verifying_key(), state.heads(), body, signer).unwrap();
    state
        .apply_delta(&owner.verifying_key(), &IndexDelta { records: vec![r] })
        .unwrap();
}

#[test]
fn images_show_by_power_switch_and_denylist() {
    let (owner, granted, plain, scoped) = (sk(1), sk(2), sk(3), sk(4));
    let png = build_public(examples::PNG).unwrap();
    let file = png.genesis.as_ref().unwrap().id();
    let r = FileRef {
        alt: "a".into(),
        file,
        thumb: None,
    }
    .to_markdown();
    let cat_a = 10;
    let cat_b = 11;
    let messages = vec![
        msg(cat_a, &owner, None, "", true),
        msg(cat_b, &owner, None, "", true),
        msg(1, &owner, Some(cat_a), &r, false),
        msg(2, &granted, Some(cat_a), &r, false),
        msg(3, &plain, Some(cat_a), &r, false),
        // A reply in a thread in B, by the key scoped to A.
        msg(4, &scoped, Some(cat_b), "no image", false),
        msg(5, &scoped, Some(4), &r, false),
        msg(6, &scoped, Some(cat_a), &r, false),
    ];
    let mut state = IndexState::default();
    let cat = |n: i64| MessageId(freenet_scaffold::util::FastHash(n));
    write(
        &mut state,
        &owner,
        &owner,
        IndexBody::Grant {
            principal: Principal::Key(Key(granted.verifying_key())),
            powers: [Power::AttachImages].into(),
            categories: Default::default(),
        },
    );
    write(
        &mut state,
        &owner,
        &owner,
        IndexBody::Grant {
            principal: Principal::Key(Key(scoped.verifying_key())),
            powers: [Power::AttachImages].into(),
            categories: [cat(cat_a)].into(),
        },
    );
    let keys = [&owner, &granted, &plain, &scoped];
    let member_key = |id: MemberId| {
        keys.iter()
            .find(|k| MemberId::from(&k.verifying_key()) == id)
            .map(|k| Key(k.verifying_key()))
    };
    let run = |state: &IndexState| {
        let view = state.materialize(&owner.verifying_key());
        board_images(
            &messages,
            ImageInputs {
                owner: owner.verifying_key(),
                admins: &[],
                index: Some(&view),
                member_key: &member_key,
            },
        )
    };
    let im = run(&state);
    let allowed = |n: i64| {
        im.allowed
            .contains(&MessageId(freenet_scaffold::util::FastHash(n)))
    };
    assert!(allowed(1), "the owner");
    assert!(allowed(2), "a board-wide grant");
    assert!(!allowed(3), "no power");
    assert!(!allowed(5), "a grant for A does not reach a reply in B");
    assert!(allowed(6), "a grant for A");
    assert_eq!(
        im.category_of[&MessageId(freenet_scaffold::util::FastHash(5))],
        Some(cat(cat_b))
    );
    // Public uploads: every member.
    let mut open = state.clone();
    write(
        &mut open,
        &owner,
        &owner,
        IndexBody::FilePolicy {
            public_uploads: true,
        },
    );
    let im = run(&open);
    assert!(im.allowed.len() == 5 && im.public_uploads);
    // A denial: shown as denied, whoever posted it.
    write(
        &mut open,
        &owner,
        &owner,
        IndexBody::FileDeny {
            file: freetalk_index_core::RecordId(file.0),
            denied: true,
            reason: freetalk_index_core::ModReason::new(freetalk_index_core::ReasonCode::Spam, "x"),
        },
    );
    let im = run(&open);
    let post = MessageId(freenet_scaffold::util::FastHash(1));
    assert!(matches!(
        shown(&im, &post, &file, None, &|_| None),
        Shown::Denied(r) if r == "Spam: x"
    ));
    // Without an index: the owner and River's deputies only.
    let none = board_images(
        &messages,
        ImageInputs {
            owner: owner.verifying_key(),
            admins: &[MemberId::from(&granted.verifying_key())],
            index: None,
            member_key: &member_key,
        },
    );
    assert_eq!(none.allowed.len(), 2);
}

#[test]
fn a_reference_shows_loading_partial_blocked_or_ready() {
    let post = MessageId(freenet_scaffold::util::FastHash(1));
    let im = BoardImages {
        allowed: [post.clone()].into(),
        ..Default::default()
    };
    let full = build_public(examples::NOISE_PNG).unwrap();
    let file = full.genesis.as_ref().unwrap().id();
    assert!(matches!(
        shown(&im, &post, &file, None, &|_| None),
        Shown::Loading(None)
    ));
    let mut partial = full.clone();
    partial.chunks.remove(&1);
    let local = |state: FileState, local: bool, on: Option<bool>, remote: u32| FileSnapshot {
        state,
        status: NetStatus {
            local,
            on_network: on,
            remote_chunks: remote,
            push_failures: 0,
        },
    };
    assert!(matches!(
        shown(
            &im,
            &post,
            &file,
            Some(&local(partial.clone(), true, None, 0)),
            &|_| None
        ),
        Shown::Partial { have: 1, need: 2 }
    ));
    assert!(matches!(
        shown(
            &im,
            &post,
            &file,
            Some(&local(partial, false, None, 0)),
            &|_| None
        ),
        Shown::Loading(Some((1, 2)))
    ));
    assert!(matches!(
        shown(
            &im,
            &post,
            &file,
            Some(&local(full, false, Some(true), 2)),
            &|_| None
        ),
        Shown::Ready(_, "image/png")
    ));
    let other = MessageId(freenet_scaffold::util::FastHash(2));
    assert!(matches!(
        shown(&im, &other, &file, None, &|_| None),
        Shown::NotAllowed
    ));
    // A sealed file this device has no key for is blocked, and not cached
    // as such (the key may arrive).
    let sealed = freetalk_file_core::client::build_sealed(examples::GIF, 3, &[7; 32]).unwrap();
    let sid = sealed.genesis.as_ref().unwrap().id();
    let snap = local(sealed, true, None, 0);
    assert!(matches!(
        shown(&im, &post, &sid, Some(&snap), &|_| None),
        Shown::Blocked(_)
    ));
    assert!(matches!(
        shown(&im, &post, &sid, Some(&snap), &|v| (v == 3)
            .then_some([7; 32])),
        Shown::Ready(_, "image/gif")
    ));
}

#[test]
fn references_leave_the_text() {
    let (t, refs) = refs_of("Hello");
    assert_eq!((t.as_str(), refs.len()), ("Hello", 0));
    let f = freetalk_file_core::Hash32([9; 32]);
    let (t, refs) = refs_of(&format!(
        "Hi\n\n{}",
        FileRef {
            alt: "x".into(),
            file: f,
            thumb: None
        }
        .to_markdown()
    ));
    assert_eq!(t, "Hi");
    assert_eq!(refs[0].file, f);
}
