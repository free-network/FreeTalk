//! What a client writes to a board index, as a pure function of the room
//! and the index (`docs/freetalk-plaza-port.md`, phase 0b). Shared by the
//! UI (`ui/src/board_index/`) and riverctl's `freetalk sync`.
//!
//! - **Admins (owner only).** The index `admins` follow River's deputies of
//!   the owner: a deputy missing from the index gets an `AdminAdd`, an index
//!   admin who is no longer a deputy gets an `AdminRemove` whose frontier is
//!   the heads of their records this client holds.
//! - **Categories (owner, admins, `ManageCategories` holders).** A room
//!   category the index does not name gets a `Category` record with its
//!   current content. A room edit is mirrored only while the index still
//!   holds the category's ORIGINAL content: an index-native edit (an admin
//!   or a grant holder renaming it in the index) is newer than the room's
//!   version and is never reverted. A category deleted in the room is
//!   retired (`content: None`). A category the index has retired is never
//!   re-created from the room.
//! - **Private boards** mirror no categories: the index is a public
//!   contract and the category names are sealed in the room.
//! - **The moderators' key epoch (owner, admins; phase 3).** When the
//!   moderators changed since the current epoch (or there is none), a new
//!   epoch with a fresh key, wrapped to every moderator now and chained to
//!   the epochs this client can open ([`rotation`]). Reports are sealed to
//!   it, so a removed moderator cannot read reports sent after it.
//!
//! [`plan`] returns nothing when every effect is already present, so a
//! client running it on every tick never writes a record twice
//! ([`write_all`] loops it to a fixed point).

use std::collections::BTreeSet;

use ed25519_dalek::{SigningKey, VerifyingKey};
use freetalk_index_core::{AuthorityView, IndexBody, IndexRecord, IndexState, Key, Power};
use river_core::room_state::content::CategoryContentV1;
use river_core::room_state::message::MessageId;

/// A category as the room holds it.
#[derive(Clone, Debug, PartialEq)]
pub struct RoomCategory {
    pub id: MessageId,
    /// As first posted.
    pub original: CategoryContentV1,
    /// With the authorized River edit applied (`edited_category`), if any.
    pub current: CategoryContentV1,
    /// Deleted in the room (`actions_state.deleted`).
    pub deleted: bool,
}

/// What the writer needs to know about a board's room.
#[derive(Clone, Debug, PartialEq)]
pub struct RoomFacts {
    pub owner: VerifyingKey,
    /// River's deputies of the owner whose keys the room still holds.
    pub deputies: BTreeSet<Key>,
    /// Authorized categories (by the owner or a deputy).
    pub categories: Vec<RoomCategory>,
    /// Categories are sealed in the room: mirror none of them.
    pub private: bool,
}

/// The records `me` should write next, given the index's `state` and its
/// `view`. Empty when the index already says what the room says.
pub fn plan(
    facts: &RoomFacts,
    me: &VerifyingKey,
    state: &IndexState,
    view: &AuthorityView,
) -> Vec<IndexBody> {
    let me_key = Key(*me);
    let mut out = Vec::new();
    if *me == facts.owner {
        for d in facts.deputies.iter().filter(|d| !view.admins.contains(d)) {
            if d.0 != facts.owner {
                out.push(IndexBody::AdminAdd { key: *d });
            }
        }
        for a in view.admins.iter().filter(|a| !facts.deputies.contains(a)) {
            out.push(IndexBody::AdminRemove {
                key: *a,
                frontier: freetalk_index_core::Frontier {
                    entries: state.heads_by(&[*a].into()),
                    pages: BTreeSet::new(),
                },
            });
        }
    }
    if facts.private {
        return out;
    }
    for c in &facts.categories {
        if !view.has_power(&me_key, Power::ManageCategories, Some(&c.id))
            && !c
                .current
                .parent_category_id
                .as_ref()
                .is_some_and(|p| view.has_power(&me_key, Power::ManageCategories, Some(p)))
        {
            continue;
        }
        let want = match view.categories.get(&c.id) {
            None if c.deleted => None,
            None => Some(Some(c.current.clone())),
            Some(v) => match &v.content {
                Some(_) if c.deleted => Some(None),
                Some(held) if *held == c.original && c.current != c.original => {
                    Some(Some(c.current.clone()))
                }
                _ => None,
            },
        };
        if let Some(content) = want {
            // A mirrored edit keeps the place the index gave the category
            // (phase 1c); a retirement needs none.
            let layout = content
                .as_ref()
                .and_then(|_| view.categories.get(&c.id))
                .and_then(|v| v.layout.clone());
            out.push(IndexBody::Category {
                category: c.id.clone(),
                content,
                layout,
                sealed: None,
            });
        }
    }
    out
}

/// The moderators' next key epoch, when this key is the owner's or an
/// admin's and the current epoch does not reach exactly the moderators now.
/// `seed` is fresh randomness (the epoch key derives from it).
pub fn rotation(
    sk: &SigningKey,
    state: &IndexState,
    view: &AuthorityView,
    seed: [u8; 32],
) -> Option<IndexBody> {
    use freetalk_index_core::seal::{derive_epoch_key, next_epoch, Keyring};
    use freetalk_index_core::EpochScope;
    let me = Key(sk.verifying_key());
    if me != view.owner && !view.admins.contains(&me) {
        return None;
    }
    let scope = EpochScope::Moderators;
    if !view.needs_rotation(&scope) {
        return None;
    }
    let ring = Keyring::open(state, view, sk);
    let next = view.current_epoch(&scope).map_or(0, |(_, e)| e.epoch + 1);
    Some(next_epoch(
        view,
        scope,
        &derive_epoch_key(&seed, &scope, next),
        &ring,
    ))
}

/// Why [`write_all`] stopped early.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WriteStop {
    /// Signing refused (e.g. more than 64 heads: phase 0 writes no folds).
    Sign(String),
    /// The storage rule did not keep a record this client wrote (its kind's
    /// cap, or the signer has no standing): writing again would not help.
    NotKept,
}

/// Plans, signs and applies records to `state` until nothing is left to
/// write (each record's parents are the heads after the previous one).
/// Returns the new records in order, and why it stopped if it did early.
pub fn write_all(
    facts: &RoomFacts,
    sk: &SigningKey,
    state: &mut IndexState,
) -> (Vec<IndexRecord>, Option<WriteStop>) {
    let owner = facts.owner;
    let mut written = Vec::new();
    // Each pass writes at least one record or ends; the bound is a safety net.
    for _ in 0..64 {
        let view = state.materialize(&owner);
        let bodies = plan(facts, &sk.verifying_key(), state, &view);
        let Some(body) = bodies
            .into_iter()
            .next()
            .or_else(|| rotation(sk, state, &view, rand::random()))
        else {
            return (written, None);
        };
        // Folds first when the index holds more heads than one record
        // lists (leftovers: folds).
        match state.write(&owner, body, sk) {
            Ok((records, true)) => written.extend(records),
            Ok((records, false)) => {
                written.extend(records);
                return (written, Some(WriteStop::NotKept));
            }
            Err(e) => return (written, Some(WriteStop::Sign(e.to_string()))),
        }
    }
    (written, None)
}

/// What [`plan`] needs from a board's room (`owner`'s, holding `state`):
/// River's deputies (by key) and the categories the owner or a deputy
/// posted, with River edits applied. `private`: categories are sealed.
pub fn room_facts(
    owner: &VerifyingKey,
    state: &river_core::ChatRoomStateV1,
    private: bool,
) -> RoomFacts {
    use river_core::room_state::content::DecodedContent;
    use river_core::room_state::member::MemberId;
    let owner_id = MemberId::from(owner);
    let deputy_ids = state.member_info.deputies_of(owner_id).to_vec();
    let deputies: BTreeSet<Key> = deputy_ids
        .iter()
        .filter_map(|id| {
            state
                .members
                .members
                .iter()
                .find(|m| m.member.id() == *id)
                .map(|m| Key(m.member.member_vk))
        })
        .collect();
    let msgs = &state.recent_messages;
    let categories = if private {
        Vec::new()
    } else {
        msgs.messages
            .iter()
            .filter_map(|m| {
                let author = m.message.author;
                if author != owner_id && !deputy_ids.contains(&author) {
                    return None;
                }
                let DecodedContent::Category(original) = m.message.content.decode_content()? else {
                    return None;
                };
                let id = m.id();
                let current = match msgs.edited_category(&id, &deputy_ids) {
                    Some(e) => CategoryContentV1 {
                        name: e.new_name.clone(),
                        description: e.new_description.clone(),
                        icon: e.new_icon.clone(),
                        color: e.new_color.clone(),
                        parent_category_id: original.parent_category_id.clone(),
                    },
                    None => original.clone(),
                };
                Some(RoomCategory {
                    deleted: msgs.is_deleted(&id),
                    id,
                    original,
                    current,
                })
            })
            .collect()
    };
    RoomFacts {
        owner: *owner,
        deputies,
        categories,
        private,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use freenet_scaffold::util::FastHash;
    use freetalk_index_core::fixtures::example_category;
    use freetalk_index_core::IndexDelta;

    fn sk(b: u8) -> SigningKey {
        SigningKey::from_bytes(&[b; 32])
    }

    /// What `write_all` wrote besides the moderators' key epochs.
    fn without_epochs(written: Vec<IndexRecord>) -> Vec<IndexRecord> {
        written
            .into_iter()
            .filter(|r| !matches!(r.body, IndexBody::KeyEpoch { .. }))
            .collect()
    }

    fn cat(id: i64, name: &str) -> RoomCategory {
        let c = example_category(name, None);
        RoomCategory {
            id: MessageId(FastHash(id)),
            original: c.clone(),
            current: c,
            deleted: false,
        }
    }

    fn facts(
        owner: &SigningKey,
        deputies: &[&SigningKey],
        categories: Vec<RoomCategory>,
    ) -> RoomFacts {
        RoomFacts {
            owner: owner.verifying_key(),
            deputies: deputies.iter().map(|d| Key(d.verifying_key())).collect(),
            categories,
            private: false,
        }
    }

    #[test]
    fn the_owner_mirrors_deputies_and_categories_once() {
        let (owner, alice) = (sk(1), sk(2));
        let f = facts(&owner, &[&alice], vec![cat(10, "General"), cat(11, "Help")]);
        let mut state = IndexState::default();
        let (written, stop) = write_all(&f, &owner, &mut state);
        assert_eq!(stop, None);
        let written = without_epochs(written);
        assert_eq!(written.len(), 3, "one admin add, two categories");
        let view = state.materialize(&owner.verifying_key());
        assert!(view.admins.contains(&Key(alice.verifying_key())));
        assert_eq!(view.categories.len(), 2);
        assert!(view.ignored.is_empty());
        // Idempotent: a second run writes nothing.
        let before = state.clone();
        let (again, _) = write_all(&f, &owner, &mut state);
        assert!(again.is_empty());
        assert_eq!(state, before);
        assert!(plan(&f, &owner.verifying_key(), &state, &view).is_empty());
    }

    #[test]
    fn a_removed_deputy_is_removed_with_a_frontier_and_only_once() {
        let (owner, alice) = (sk(1), sk(2));
        let mut state = IndexState::default();
        write_all(&facts(&owner, &[&alice], vec![]), &owner, &mut state);
        // Alice, now an index admin, mirrors a category.
        let f_alice = facts(&owner, &[&alice], vec![cat(10, "General")]);
        let (by_alice, _) = write_all(&f_alice, &alice, &mut state);
        assert_eq!(by_alice.len(), 1);
        // The owner removes her as a deputy in River.
        let f = facts(&owner, &[], vec![cat(10, "General")]);
        let (written, _) = write_all(&f, &owner, &mut state);
        assert!(
            matches!(
                written.last().map(|r| &r.body),
                Some(IndexBody::KeyEpoch { .. })
            ),
            "the moderators' key rotates after the removal"
        );
        let written = without_epochs(written);
        assert_eq!(written.len(), 1);
        match &written[0].body {
            IndexBody::AdminRemove { key, frontier } => {
                assert_eq!(*key, Key(alice.verifying_key()));
                assert_eq!(frontier.entries, [by_alice[0].id()].into());
            }
            other => panic!("expected AdminRemove, got {other:?}"),
        }
        let view = state.materialize(&owner.verifying_key());
        assert!(view.admins.is_empty());
        assert!(
            view.categories.contains_key(&MessageId(FastHash(10))),
            "her record before the removal stands"
        );
        assert!(write_all(&f, &owner, &mut state).0.is_empty());
        // And she can no longer write.
        let f_alice = facts(&owner, &[], vec![cat(12, "Spam")]);
        assert!(plan(&f_alice, &alice.verifying_key(), &state, &view).is_empty());
    }

    #[test]
    fn room_edits_mirror_but_index_edits_are_never_reverted() {
        let owner = sk(1);
        let mut state = IndexState::default();
        let mut c = cat(10, "General");
        write_all(&facts(&owner, &[], vec![c.clone()]), &owner, &mut state);
        // A River edit while the index holds the original: mirrored.
        c.current = example_category("General discussion", None);
        let (w, _) = write_all(&facts(&owner, &[], vec![c.clone()]), &owner, &mut state);
        assert_eq!(w.len(), 1);
        let view = state.materialize(&owner.verifying_key());
        assert_eq!(
            view.categories[&c.id].content.as_ref().unwrap().name,
            "General discussion"
        );
        // An index-native edit: the room (still "General discussion") does not revert it.
        let native = IndexRecord::sign(
            &owner.verifying_key(),
            state.heads(),
            IndexBody::Category {
                category: c.id.clone(),
                content: Some(example_category("Chat", None)),
                layout: None,
                sealed: None,
            },
            &owner,
        )
        .unwrap();
        state
            .apply_delta(
                &owner.verifying_key(),
                &IndexDelta {
                    records: vec![native],
                },
            )
            .unwrap();
        assert!(
            write_all(&facts(&owner, &[], vec![c.clone()]), &owner, &mut state)
                .0
                .is_empty()
        );
        // Deleted in the room: retired once; never re-created.
        c.deleted = true;
        assert_eq!(
            write_all(&facts(&owner, &[], vec![c.clone()]), &owner, &mut state)
                .0
                .len(),
            1
        );
        c.deleted = false;
        assert!(
            write_all(&facts(&owner, &[], vec![c.clone()]), &owner, &mut state)
                .0
                .is_empty()
        );
        let view = state.materialize(&owner.verifying_key());
        assert_eq!(view.categories[&c.id].content, None);
    }

    #[test]
    fn non_admins_and_private_boards_mirror_no_categories() {
        let (owner, bob) = (sk(1), sk(3));
        let state = IndexState::default();
        let view = state.materialize(&owner.verifying_key());
        let f = facts(&owner, &[], vec![cat(10, "General")]);
        assert!(plan(&f, &bob.verifying_key(), &state, &view).is_empty());
        let private = RoomFacts { private: true, ..f };
        assert!(plan(&private, &owner.verifying_key(), &state, &view).is_empty());
    }

    #[test]
    fn the_moderators_key_rotates_when_they_change_and_only_then() {
        use freetalk_index_core::seal::Keyring;
        use freetalk_index_core::EpochScope;
        let (owner, alice) = (sk(1), sk(2));
        let ov = owner.verifying_key();
        let mut state = IndexState::default();
        let (w, _) = write_all(&facts(&owner, &[&alice], vec![]), &owner, &mut state);
        let view = state.materialize(&ov);
        let (e0, epoch) = view.current_epoch(&EpochScope::Moderators).unwrap();
        assert_eq!(
            epoch.recipients,
            [Key(ov), Key(alice.verifying_key())].into()
        );
        assert!(w.iter().any(|r| r.id() == e0));
        assert!(
            write_all(&facts(&owner, &[&alice], vec![]), &owner, &mut state)
                .0
                .is_empty()
        );
        assert!(rotation(&alice, &state, &view, [7; 32]).is_none(), "fresh");
        // A member who is not an admin never rotates.
        assert!(rotation(&sk(3), &state, &view, [7; 32]).is_none());
        // Alice stops being an admin: a new epoch she cannot open.
        let (w, _) = write_all(&facts(&owner, &[], vec![]), &owner, &mut state);
        let view = state.materialize(&ov);
        let (e1, _) = view.current_epoch(&EpochScope::Moderators).unwrap();
        assert_ne!(e0, e1);
        assert!(w.iter().any(|r| r.id() == e1));
        assert!(view.ignored.is_empty(), "{:?}", view.ignored);
        let hers = Keyring::open(&state, &view, &alice);
        assert!(hers.get(&e0).is_some() && hers.get(&e1).is_none());
        let owners = Keyring::open(&state, &view, &owner);
        assert!(owners.get(&e0).is_some() && owners.get(&e1).is_some());
    }

    #[test]
    fn the_writer_folds_an_index_wider_than_one_records_parents() {
        // 100 concurrent records by an admin, then the owner's mirror rule
        // writes a category: it folds first and the index has one head.
        let (owner, alice) = (sk(1), sk(2));
        let mut state = IndexState::default();
        write_all(&facts(&owner, &[&alice], vec![]), &owner, &mut state);
        let base = state.heads();
        let wide: Vec<IndexRecord> = (0..100)
            .map(|i| {
                IndexRecord::sign(
                    &owner.verifying_key(),
                    base.clone(),
                    IndexBody::category(
                        MessageId(FastHash(1000 + i)),
                        Some(example_category("w", None)),
                    ),
                    &alice,
                )
                .unwrap()
            })
            .collect();
        state
            .apply_delta(&owner.verifying_key(), &IndexDelta { records: wide })
            .unwrap();
        assert_eq!(state.heads().len(), 100);
        let (written, stop) = write_all(
            &facts(&owner, &[&alice], vec![cat(10, "General")]),
            &owner,
            &mut state,
        );
        assert_eq!(stop, None);
        assert!(written.iter().any(|r| matches!(r.body, IndexBody::Fold)));
        assert_eq!(state.heads().len(), 1);
    }
}
