//! Example board indexes for the sample board (`crate::sample_board`, debug
//! builds) and the example data's forum board (`feature = "example-data"`),
//! built from `freetalk_index_core::fixtures::example_index_with` with the
//! board's own owner and room categories, so every state shows in the UI:
//! an index-only category (pruned from the room), an edited category, a
//! subcategory, a nested group, both grant scopes, a revoked admin, an
//! ignored backdated record and a pending record.
//!
//! These indexes are local ([`super::set_local`]): never synced.

use freetalk_index_core::fixtures::{
    example_index_with, ExampleCategories, ExampleIndex, ExampleKeys,
};
use river_core::room_state::message::MessageId;

/// The index-only category's id: in the index, not in the room, as if the
/// room had pruned it. Room posts that name it as their category show under
/// it only through the index.
pub fn pruned_category_id() -> MessageId {
    ExampleCategories::fixed().off_topic
}

/// Builds the example index for a board owned by `keys.owner`, naming the
/// room's categories `general` and `announcements`, and registers it as the
/// board's local index. (The sample board builds its own, with its members'
/// keys, and registers it when injected.)
#[cfg_attr(not(feature = "example-data"), allow(dead_code))]
pub fn register(keys: ExampleKeys, general: MessageId, announcements: MessageId) -> ExampleIndex {
    let ex = example_index_with(
        keys,
        ExampleCategories {
            general,
            announcements,
            off_topic: pruned_category_id(),
        },
    );
    super::set_local(ex.owner.verifying_key(), ex.state.clone());
    ex
}

/// The example data's forum board: its owner and deputy are the index's
/// owner and admin; the other roles use the fixture's fixed keys (they are
/// not members of the room, so the Index panel shows their keys). The
/// categories keep the fixture's ids, so all of them are index-only there.
/// Phase 3: the moderators' key epochs (so you can report), "Introductions"
/// moderated with your own pending, approved and rejected threads, and a
/// warning addressed to you (`me`). Phase 5: "Moderators' lounge", a
/// restricted category you are not in, and the empty "Archive vault".
#[cfg(feature = "example-data")]
pub fn register_example_board(
    owner: &ed25519_dalek::SigningKey,
    deputy: &ed25519_dalek::SigningKey,
    me: freetalk_index_core::Key,
    threads: &crate::forum_fixture::ModeratedThreads,
) -> ExampleIndex {
    use freetalk_index_core::fixtures::*;
    let fixed = ExampleKeys::fixed();
    let ids = ExampleCategories::fixed();
    let mut ex = example_index_with(
        ExampleKeys {
            owner: owner.clone(),
            admin: deputy.clone(),
            ..fixed
        },
        ExampleCategories {
            general: ids.general,
            announcements: ids.announcements,
            off_topic: pruned_category_id(),
        },
    );
    let trash = example_trash_moderator();
    let rec = add_example_moderation(&mut ex, &trash, &ExamplePosts::fixed());
    add_example_epochs(&mut ex, &me);
    let now = crate::forum_fixture::now_ms() / 1000;
    let other = |b: u8| {
        freetalk_index_core::Key(ed25519_dalek::SigningKey::from_bytes(&[b; 32]).verifying_key())
    };
    add_example_phase3(
        &mut ex,
        &trash,
        &ExamplePhase3Input {
            moderated: threads.category.clone(),
            moderated_content: crate::forum_fixture::introductions_content(),
            pending: threads.pending.clone(),
            approved: threads.approved.clone(),
            rejected: threads.rejected.clone(),
            resolved_report: MessageId(freenet_scaffold::util::FastHash(4_301)),
            resolved_link: Some(rec.notice),
            open_report: MessageId(freenet_scaffold::util::FastHash(4_302)),
            warned: me,
            suspended_due: other(0xB1),
            due_until: now.saturating_sub(86_400),
            suspended_later: other(0xB2),
            later_until: now + 7 * 86_400,
        },
    );
    // Phase 5: a restricted category you are not in, and an empty one.
    crate::category_rooms::example::add_to_example_board(&mut ex, me);
    super::set_local(ex.owner.verifying_key(), ex.state.clone());
    ex
}

/// [`register`], plus the example moderation (phase 2) on `posts`, signed by
/// the index's keys and the fixed trash moderator.
#[cfg(feature = "example-data")]
pub fn register_with_moderation(
    keys: ExampleKeys,
    general: MessageId,
    announcements: MessageId,
    posts: &freetalk_index_core::fixtures::ExamplePosts,
) -> ExampleIndex {
    let mut ex = example_index_with(
        keys,
        ExampleCategories {
            general,
            announcements,
            off_topic: pruned_category_id(),
        },
    );
    freetalk_index_core::fixtures::add_example_moderation(
        &mut ex,
        &freetalk_index_core::fixtures::example_trash_moderator(),
        posts,
    );
    super::set_local(ex.owner.verifying_key(), ex.state.clone());
    ex
}
