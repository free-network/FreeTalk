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
#[cfg(feature = "example-data")]
pub fn register_example_board(
    owner: &ed25519_dalek::SigningKey,
    deputy: &ed25519_dalek::SigningKey,
) -> ExampleIndex {
    let fixed = ExampleKeys::fixed();
    let ids = ExampleCategories::fixed();
    register(
        ExampleKeys {
            owner: owner.clone(),
            admin: deputy.clone(),
            ..fixed
        },
        ids.general,
        ids.announcements,
    )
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
