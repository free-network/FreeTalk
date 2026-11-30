//! Example data: a representative board index for the UI's sample board
//! (`ui/src/sample_board.rs`, example-data builds) and for tests. Keys come
//! from fixed bytes, so the index is the same on every build.

use std::collections::BTreeSet;

use ed25519_dalek::SigningKey;
use freenet_scaffold::util::FastHash;
use river_core::room_state::content::CategoryContentV1;
use river_core::room_state::message::MessageId;

use crate::record::{
    CategoryLayout, Frontier, GroupRole, IndexBody, IndexRecord, Key, Power, Principal, RecordId,
};
use crate::state::{IndexDelta, IndexState};

/// The example board's keys, records and the ids worth pointing at.
pub struct ExampleIndex {
    pub owner: SigningKey,
    /// Admin for the whole example.
    pub admin: SigningKey,
    /// Admin revoked by the owner with a frontier.
    pub revoked_admin: SigningKey,
    /// Member of "Moderators", and holder of a board-wide `EditPosts` grant.
    pub moderator: SigningKey,
    /// Member of "Helpers", which is a member of "Moderators" (nesting).
    pub helper: SigningKey,
    pub state: IndexState,
    pub moderators_group: RecordId,
    pub helpers_group: RecordId,
    /// `Moderators`: `ManageCategories`, `PinPosts`, `HidePosts` in "General".
    pub scoped_grant: RecordId,
    /// `moderator`: `EditPosts` on the whole board.
    pub board_grant: RecordId,
    pub general: MessageId,
    pub announcements: MessageId,
    pub off_topic: MessageId,
    /// A category `revoked_admin` wrote before the revocation; it stands.
    pub pre_revocation_record: RecordId,
    pub revocation: RecordId,
    /// A category `revoked_admin` wrote beside the revocation; ignored.
    pub backdated_record: RecordId,
    /// The edit of "Announcements" that supersedes its first version.
    pub edited_category_record: RecordId,
    /// "General" renamed by `helper` through the nested group's grant.
    pub nested_edit_record: RecordId,
    /// An owner record whose parent never arrived.
    pub pending_record: RecordId,
    /// Home-page group "Community" (order 1): News, then General chat.
    pub community_group: MessageId,
    /// Home-page group "Archive" (order 2): no category names it.
    pub archive_group: MessageId,
    /// "Retro computing", under Off-topic under General chat: three deep.
    pub retro: MessageId,
    /// "Orphaned", whose parent is a category no record ever applied: shown
    /// at the top level, in no group.
    pub orphan: MessageId,
}

pub fn example_category(name: &str, parent: Option<MessageId>) -> CategoryContentV1 {
    let mut c = CategoryContentV1::new(
        name.into(),
        Some(format!("{name} (example)")),
        "#6366f1".into(),
    );
    c.parent_category_id = parent;
    c
}

/// Who signs the example index's records.
pub struct ExampleKeys {
    pub owner: SigningKey,
    pub admin: SigningKey,
    pub revoked_admin: SigningKey,
    pub moderator: SigningKey,
    pub helper: SigningKey,
}

impl ExampleKeys {
    /// The fixed keys of [`example_index`].
    pub fn fixed() -> Self {
        ExampleKeys {
            owner: SigningKey::from_bytes(&[0xA0; 32]),
            admin: SigningKey::from_bytes(&[0xA1; 32]),
            revoked_admin: SigningKey::from_bytes(&[0xA2; 32]),
            moderator: SigningKey::from_bytes(&[0xA3; 32]),
            helper: SigningKey::from_bytes(&[0xA4; 32]),
        }
    }
}

/// The room categories the example index names: `general` and
/// `announcements` are meant to exist in the room as well, `off_topic` only
/// in the index (a category the room pruned).
pub struct ExampleCategories {
    pub general: MessageId,
    pub announcements: MessageId,
    pub off_topic: MessageId,
}

impl ExampleCategories {
    /// The fixed ids of [`example_index`].
    pub fn fixed() -> Self {
        ExampleCategories {
            general: MessageId(FastHash(1001)),
            announcements: MessageId(FastHash(1002)),
            off_topic: MessageId(FastHash(1003)),
        }
    }
}

/// The category of the example's pending owner record (never applied).
pub fn example_pending_category() -> MessageId {
    MessageId(FastHash(1004))
}

/// The ids of the example's index-only layout records (phase 1c): the two
/// home-page groups, the third nesting level and the orphan.
pub fn example_layout_ids() -> (MessageId, MessageId, MessageId, MessageId) {
    (
        MessageId(FastHash(1010)),
        MessageId(FastHash(1011)),
        MessageId(FastHash(1005)),
        MessageId(FastHash(1006)),
    )
}

/// A home-page group heading (an index-only record with `is_group`).
pub fn example_group(
    name: &str,
    description: &str,
    order: i32,
) -> (CategoryContentV1, CategoryLayout) {
    (
        CategoryContentV1::new(name.into(), Some(description.into()), "#64748b".into()),
        CategoryLayout {
            order: Some(order),
            is_group: true,
            ..Default::default()
        },
    )
}

/// Builds the example index. Every record kind appears, plus a nested
/// group, both grant scopes, a frontier revocation with a surviving and an
/// ignored record, an edited category, a subcategory and a pending record;
/// and the layout (phase 1c): two home-page groups, one of them empty, two
/// categories ordered inside a group, a category three levels deep and one
/// whose parent never existed.
pub fn example_index() -> ExampleIndex {
    example_index_with(ExampleKeys::fixed(), ExampleCategories::fixed())
}

/// [`example_index`] with other keys and category ids, so a sample board
/// (`ui/src/sample_board.rs`) can name its own owner, members and room
/// categories.
pub fn example_index_with(keys: ExampleKeys, categories: ExampleCategories) -> ExampleIndex {
    let ExampleKeys {
        owner,
        admin,
        revoked_admin,
        moderator,
        helper,
    } = keys;
    let ov = owner.verifying_key();
    let k = |s: &SigningKey| Key(s.verifying_key());
    let ExampleCategories {
        general,
        announcements,
        off_topic,
    } = categories;

    let mut state = IndexState::default();
    let write_on =
        |state: &mut IndexState, parents: BTreeSet<RecordId>, signer: &SigningKey, body| {
            let r = IndexRecord::sign(&ov, parents, body, signer).expect("example record");
            let id = r.id();
            state
                .apply_delta(&ov, &IndexDelta { records: vec![r] })
                .expect("example record applies");
            id
        };
    let write = |state: &mut IndexState, signer: &SigningKey, body| {
        let heads = state.heads();
        write_on(state, heads, signer, body)
    };

    write(&mut state, &owner, IndexBody::AdminAdd { key: k(&admin) });
    write(
        &mut state,
        &owner,
        IndexBody::AdminAdd {
            key: k(&revoked_admin),
        },
    );
    let (community_group, archive_group, retro, orphan) = example_layout_ids();
    for (id, (content, layout)) in [
        (
            community_group.clone(),
            example_group("Community", "Talk among members", 1),
        ),
        (
            archive_group.clone(),
            example_group("Archive", "Nothing filed here yet", 2),
        ),
    ] {
        write(
            &mut state,
            &owner,
            IndexBody::Category {
                category: id,
                content: Some(content),
                layout: Some(layout),
            },
        );
    }
    let in_community = |order: i32| {
        Some(CategoryLayout {
            group: Some(community_group.clone()),
            order: Some(order),
            ..Default::default()
        })
    };
    for (c, name, parent) in [
        (general.clone(), "General", None),
        (announcements.clone(), "Announcements", None),
    ] {
        write(
            &mut state,
            &owner,
            IndexBody::Category {
                category: c,
                content: Some(example_category(name, parent)),
                layout: None,
            },
        );
    }
    let moderators_group = write(
        &mut state,
        &admin,
        IndexBody::GroupCreate {
            name: "Moderators".into(),
            owners: [Principal::Key(k(&admin))].into(),
            members: [Principal::Key(k(&moderator))].into(),
        },
    );
    let helpers_group = write(
        &mut state,
        &admin,
        IndexBody::GroupCreate {
            name: "Helpers".into(),
            owners: BTreeSet::new(),
            members: [Principal::Key(k(&helper))].into(),
        },
    );
    write(
        &mut state,
        &admin,
        IndexBody::GroupAdd {
            group: moderators_group,
            principal: Principal::Group(helpers_group),
            role: GroupRole::Member,
        },
    );
    let scoped_grant = write(
        &mut state,
        &admin,
        IndexBody::Grant {
            principal: Principal::Group(moderators_group),
            powers: [Power::ManageCategories, Power::PinPosts, Power::HidePosts].into(),
            categories: [general.clone()].into(),
        },
    );
    let board_grant = write(
        &mut state,
        &owner,
        IndexBody::Grant {
            principal: Principal::Key(k(&moderator)),
            powers: [Power::EditPosts].into(),
            categories: BTreeSet::new(),
        },
    );
    let pre_revocation_record = write(
        &mut state,
        &revoked_admin,
        IndexBody::Category {
            category: off_topic.clone(),
            content: Some(example_category("Off-topic", Some(general.clone()))),
            layout: None,
        },
    );
    let before_revocation = state.heads();
    let revoked_heads = state.heads_by(&[k(&revoked_admin)].into());
    let revocation = write(
        &mut state,
        &owner,
        IndexBody::AdminRemove {
            key: k(&revoked_admin),
            frontier: Frontier {
                entries: revoked_heads,
                pages: BTreeSet::new(),
            },
        },
    );
    let backdated_record = write_on(
        &mut state,
        before_revocation,
        &revoked_admin,
        IndexBody::Category {
            category: off_topic.clone(),
            content: Some(example_category("Backdated spam", None)),
            layout: None,
        },
    );
    let edited_category_record = write(
        &mut state,
        &admin,
        IndexBody::Category {
            category: announcements.clone(),
            content: Some(example_category("News", None)),
            layout: in_community(1),
        },
    );
    let nested_edit_record = write(
        &mut state,
        &helper,
        IndexBody::Category {
            category: general.clone(),
            content: Some(example_category("General chat", None)),
            layout: in_community(2),
        },
    );
    write(
        &mut state,
        &owner,
        IndexBody::category(
            retro.clone(),
            Some(example_category("Retro computing", Some(off_topic.clone()))),
        ),
    );
    write(
        &mut state,
        &owner,
        IndexBody::category(
            orphan.clone(),
            Some(example_category(
                "Orphaned",
                Some(example_pending_category()),
            )),
        ),
    );
    // Signed on a parent this index never receives.
    let missing = IndexRecord::sign(
        &ov,
        state.heads(),
        IndexBody::Category {
            category: example_pending_category(),
            content: Some(example_category("Never arrived", None)),
            layout: None,
        },
        &owner,
    )
    .expect("example record");
    let pending_record = write_on(
        &mut state,
        [missing.id()].into(),
        &owner,
        IndexBody::Category {
            category: example_pending_category(),
            content: None,
            layout: None,
        },
    );

    ExampleIndex {
        owner,
        admin,
        revoked_admin,
        moderator,
        helper,
        state,
        moderators_group,
        helpers_group,
        scoped_grant,
        board_grant,
        general,
        announcements,
        off_topic,
        pre_revocation_record,
        revocation,
        backdated_record,
        edited_category_record,
        nested_edit_record,
        pending_record,
        community_group,
        archive_group,
        retro,
        orphan,
    }
}
