//! A post's signed edit history.
//!
//! River keeps every edit as its own signed action message in the room
//! (`MessagesV1::rebuild_actions_state` applies the newest). [`revisions`]
//! replays them per post, under the same rules (only the post's author, not
//! after a delete, titles held to the contract's title rule), so a post's
//! versions can be shown with the signature that carries each one.
//! Edits pruned from the room's recent window are gone from it, so the
//! history covers what the board still holds.

use super::ForumMessage;
use crate::room_data::RoomData;
use chrono::{DateTime, Utc};
use dioxus::prelude::*;
use ed25519_dalek::VerifyingKey;
use river_core::room_state::content::{
    ActionContentV1, DecodedContent, ACTION_TYPE_DELETE, ACTION_TYPE_EDIT, CONTENT_TYPE_ACTION,
};
use river_core::room_state::member::MemberId;
use river_core::room_state::message::{AuthorizedMessageV1, MessageId, RoomMessageBody};
use std::collections::HashMap;

/// One version of a post.
#[derive(Clone, PartialEq, Debug)]
pub struct Revision {
    pub time: DateTime<Utc>,
    pub title: String,
    pub text: String,
    /// The signed message that carries this version: the post itself for
    /// the original, else the edit action.
    pub signed: AuthorizedMessageV1,
    /// The author's key, when the board still lists them
    pub author_vk: Option<VerifyingKey>,
}

impl Revision {
    /// Whether the signature verifies against the author's key.
    pub fn verified(&self) -> bool {
        self.author_vk
            .is_some_and(|vk| self.signed.validate(&vk).is_ok())
    }

    /// The signature's first bytes in hex, to tell versions apart.
    pub fn signature_short(&self) -> String {
        self.signed.signature.to_bytes()[..8]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }
}

/// An action message's content: public, or opened with the room's secrets.
fn action_of(body: &RoomMessageBody, secrets: &HashMap<u32, [u8; 32]>) -> Option<ActionContentV1> {
    match body {
        RoomMessageBody::Public { .. } => match body.decode_content()? {
            DecodedContent::Action(a) => Some(a),
            _ => None,
        },
        RoomMessageBody::Private {
            content_type,
            ciphertext,
            nonce,
            secret_version,
            ..
        } if *content_type == CONTENT_TYPE_ACTION => {
            let secret = secrets.get(secret_version)?;
            let plain =
                crate::util::ecies::decrypt_with_symmetric_key(secret, ciphertext, nonce).ok()?;
            ActionContentV1::decode(&plain).ok()
        }
        _ => None,
    }
}

/// Every edited post's or reply's versions, oldest first (the original, then
/// each edit). Posts never edited are absent.
pub fn revisions(room: &RoomData) -> HashMap<MessageId, Vec<Revision>> {
    let state = &room.room_state;
    // River's own replay says which posts have an edit that applies; only
    // those are decoded again here (this runs on every board render).
    let edited = &state.recent_messages.actions_state.edited_content;
    if edited.is_empty() {
        return HashMap::new();
    }
    let max_title = state.configuration.configuration.effective_max_title_size();
    // The room's order (time, then id), whatever order the list is in.
    let mut messages: Vec<&AuthorizedMessageV1> = state.recent_messages.messages.iter().collect();
    messages.sort_by_key(|m| m.order_key());

    let mut originals: HashMap<MessageId, (MemberId, Revision)> = HashMap::new();
    for m in &messages {
        if m.message.content.is_action() || !edited.contains_key(&m.id()) {
            continue;
        }
        let (title, text) = match super::open_content(&m.message.content, &room.secrets) {
            Some(DecodedContent::Text(t)) => (t.title, t.text),
            Some(DecodedContent::Reply(r)) => (r.title, r.text),
            _ => continue,
        };
        let author = m.message.author;
        let author_vk =
            crate::components::conversation::avatar::member_vk_bytes(state, &room.owner_vk, author)
                .and_then(|b| VerifyingKey::from_bytes(&b).ok());
        originals.insert(
            m.id(),
            (
                author,
                Revision {
                    time: crate::util::utc_datetime(m.message.time),
                    title,
                    text,
                    signed: (*m).clone(),
                    author_vk,
                },
            ),
        );
    }

    let mut out: HashMap<MessageId, Vec<Revision>> = HashMap::new();
    let mut deleted = std::collections::HashSet::new();
    for m in &messages {
        if !m.message.content.is_action() {
            continue;
        }
        let Some(action) = action_of(&m.message.content, &room.secrets) else {
            continue;
        };
        let Some((author, original)) = originals.get(&action.target) else {
            continue;
        };
        // Only the author edits or deletes their own post.
        if m.message.author != *author {
            continue;
        }
        match action.action_type {
            ACTION_TYPE_DELETE => {
                deleted.insert(action.target.clone());
            }
            ACTION_TYPE_EDIT if !deleted.contains(&action.target) => {
                let Some(payload) = action.edit_payload() else {
                    continue;
                };
                let history = out
                    .entry(action.target.clone())
                    .or_insert_with(|| vec![original.clone()]);
                let previous = history.last().map(|r| r.title.clone()).unwrap_or_default();
                let title = if !payload.new_title.is_empty()
                    && super::title_is_valid(&payload.new_title, max_title)
                {
                    payload.new_title
                } else {
                    previous
                };
                history.push(Revision {
                    time: crate::util::utc_datetime(m.message.time),
                    title,
                    text: payload.new_text,
                    signed: (*m).clone(),
                    author_vk: original.author_vk,
                });
            }
            _ => {}
        }
    }
    out.retain(|id, _| !deleted.contains(id));
    out
}

/// The label of version `i` (0 is the original).
pub fn revision_label(i: usize) -> String {
    if i == 0 {
        "Original".to_string()
    } else {
        format!("Edit {i}")
    }
}

/// The edit history of `message`, in a modal.
#[component]
pub fn EditHistoryModal(
    message: ForumMessage,
    revisions: Vec<Revision>,
    on_close: EventHandler<()>,
) -> Element {
    rsx! {
        div {
            class: "fixed inset-0 bg-black/50 flex items-center justify-center z-50",
            onclick: move |e| {
                e.stop_propagation();
                on_close.call(());
            },
            onkeydown: move |e: KeyboardEvent| {
                if e.key() == Key::Escape {
                    on_close.call(());
                }
            },
            div {
                "data-testid": "edit-history-modal",
                class: "bg-panel rounded-xl shadow-xl w-full max-w-2xl mx-4 max-h-[90vh] flex flex-col cursor-auto",
                onclick: move |e| e.stop_propagation(),
                div { class: "flex items-center justify-between px-6 py-4 border-b border-border",
                    h2 { class: "text-lg font-semibold text-text", "Edit history" }
                    button {
                        "data-testid": "edit-history-close",
                        class: "p-2 rounded-lg text-text-muted hover:text-text",
                        onmounted: move |cx| {
                            let element = cx.data();
                            crate::util::safe_spawn_local(async move {
                                let _ = element.set_focus(true).await;
                            });
                        },
                        onclick: move |_| on_close.call(()),
                        "✕"
                    }
                }
                div { class: "flex-1 overflow-y-auto px-6 py-4 space-y-4",
                    p { class: "text-sm text-text-muted",
                        "Every version below is a message signed by {message.author_name}. Edits the board has pruned from its recent messages are no longer listed."
                    }
                    for (i, rev) in revisions.iter().enumerate().rev() {
                        {
                            let verified = rev.verified();
                            let time = crate::util::format_utc_as_full_datetime(rev.time.timestamp_millis());
                            let html = super::render::post_to_html(&rev.text);
                            rsx! {
                                div {
                                    key: "{i}",
                                    "data-testid": "edit-history-item-{i}",
                                    class: "border border-border rounded-lg p-4",
                                    div { class: "flex flex-wrap items-center gap-2 mb-2 text-xs text-text-muted",
                                        span { class: "font-semibold text-text", "{revision_label(i)}" }
                                        span { "{time}" }
                                        span {
                                            "data-testid": "edit-history-signature-{i}",
                                            "data-verified": "{verified}",
                                            class: if verified { "text-green-600 dark:text-green-400" } else { "text-red-500" },
                                            title: "Signature {rev.signature_short()}…",
                                            if verified {
                                                "✓ signature verified"
                                            } else {
                                                "✗ signature not verified"
                                            }
                                        }
                                    }
                                    if !rev.title.is_empty() {
                                        h3 { class: "font-semibold text-text mb-1", "{rev.title}" }
                                    }
                                    div {
                                        class: "prose dark:prose-invert max-w-none text-text",
                                        "data-forum-body": "true",
                                        dangerous_inner_html: "{html}",
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::forum_fixture::{edit_post, titled_reply, ForumWriter};
    use ed25519_dalek::SigningKey;
    use river_core::room_state::member::{AuthorizedMember, Member};

    /// A board owned by `owner` with member `bob`, and messages from `build`.
    fn room_with(build: impl FnOnce(&mut ForumWriter, &SigningKey, &SigningKey)) -> RoomData {
        let owner = SigningKey::from_bytes(&[1; 32]);
        let bob = SigningKey::from_bytes(&[2; 32]);
        let mut rooms = crate::room_data::Rooms {
            map: Default::default(),
            current_room_key: None,
            removed_rooms: Default::default(),
            notification_modes: Default::default(),
            migrated_rooms: Vec::new(),
            room_order: Vec::new(),
        };
        rooms.create_new_room_with_name(owner.clone(), "b".into(), "o".into(), false);
        let mut room = rooms.map.remove(&owner.verifying_key()).unwrap();
        let owner_id = MemberId::from(&owner.verifying_key());
        room.room_state.members.members.push(AuthorizedMember::new(
            Member {
                owner_member_id: owner_id,
                invited_by: owner_id,
                member_vk: bob.verifying_key(),
            },
            &owner,
        ));
        let mut w = ForumWriter::new(owner_id, &mut room.room_state.recent_messages, 1_000, 1_000);
        build(&mut w, &owner, &bob);
        w.finish();
        room
    }

    #[test]
    fn every_signed_edit_is_a_version_with_its_title() {
        let mut post = None;
        let room = room_with(|w, _owner, bob| {
            let p = w.add(
                bob,
                RoomMessageBody::public_post("First title".into(), "v0".into()),
            );
            w.add(bob, edit_post(&p, "", "v1"));
            w.add(bob, edit_post(&p, "Second title", "v2"));
            post = Some(p);
        });
        let post = post.unwrap();
        let h = revisions(&room);
        let v = &h[&post];
        let seen: Vec<(&str, &str)> = v
            .iter()
            .map(|r| (r.title.as_str(), r.text.as_str()))
            .collect();
        assert_eq!(
            seen,
            vec![
                ("First title", "v0"),
                ("First title", "v1"),
                ("Second title", "v2")
            ]
        );
        assert!(v.iter().all(Revision::verified), "each version verifies");
        assert_eq!(v[0].signed.id(), post);
        assert!(v.windows(2).all(|w| w[0].time < w[1].time));
        assert_eq!(v[1].signature_short().len(), 16);
    }

    #[test]
    fn edits_by_others_after_a_delete_or_to_unedited_posts_are_not_history() {
        let (mut edited_by_other, mut deleted, mut untouched) = (None, None, None);
        let room = room_with(|w, owner, bob| {
            let a = w.add(bob, RoomMessageBody::public_post("a".into(), "a0".into()));
            w.add(owner, edit_post(&a, "", "not bob's"));
            let d = w.add(bob, RoomMessageBody::public_post("d".into(), "d0".into()));
            w.add(bob, edit_post(&d, "", "d1"));
            w.add(bob, RoomMessageBody::delete(d.clone()));
            let u = w.add(bob, titled_reply(&a, "", "a reply"));
            edited_by_other = Some(a);
            deleted = Some(d);
            untouched = Some(u);
        });
        let h = revisions(&room);
        assert!(!h.contains_key(&edited_by_other.unwrap()));
        assert!(!h.contains_key(&deleted.unwrap()));
        assert!(!h.contains_key(&untouched.unwrap()));
    }

    #[test]
    fn a_forged_signature_does_not_verify() {
        let mut post = None;
        let room = room_with(|w, _owner, bob| {
            let p = w.add(bob, RoomMessageBody::public_post("t".into(), "v0".into()));
            w.add(bob, edit_post(&p, "", "v1"));
            post = Some(p);
        });
        let mut rev = revisions(&room)[&post.unwrap()][1].clone();
        rev.author_vk = Some(SigningKey::from_bytes(&[3; 32]).verifying_key());
        assert!(!rev.verified());
        rev.author_vk = None;
        assert!(!rev.verified(), "no key, no claim");
    }

    #[test]
    fn labels() {
        assert_eq!(revision_label(0), "Original");
        assert_eq!(revision_label(2), "Edit 2");
    }
}
