//! Example data: a representative board index for the UI's sample board
//! (`ui/src/sample_board.rs`, example-data builds) and for tests. Keys come
//! from fixed bytes, so the index is the same on every build.

use std::collections::BTreeSet;

use ed25519_dalek::SigningKey;
use freenet_scaffold::util::FastHash;
use river_core::room_state::content::CategoryContentV1;
use river_core::room_state::message::MessageId;

use crate::record::{Frontier, GroupRole, IndexBody, IndexRecord, Key, Power, Principal, RecordId};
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

/// Builds the example index. Every record kind appears, plus a nested
/// group, both grant scopes, a frontier revocation with a surviving and an
/// ignored record, an edited category, a subcategory and a pending record.
pub fn example_index() -> ExampleIndex {
    let owner = SigningKey::from_bytes(&[0xA0; 32]);
    let admin = SigningKey::from_bytes(&[0xA1; 32]);
    let revoked_admin = SigningKey::from_bytes(&[0xA2; 32]);
    let moderator = SigningKey::from_bytes(&[0xA3; 32]);
    let helper = SigningKey::from_bytes(&[0xA4; 32]);
    let ov = owner.verifying_key();
    let k = |s: &SigningKey| Key(s.verifying_key());
    let (general, announcements, off_topic) = (
        MessageId(FastHash(1001)),
        MessageId(FastHash(1002)),
        MessageId(FastHash(1003)),
    );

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
        },
    );
    let edited_category_record = write(
        &mut state,
        &admin,
        IndexBody::Category {
            category: announcements.clone(),
            content: Some(example_category("News", None)),
        },
    );
    let nested_edit_record = write(
        &mut state,
        &helper,
        IndexBody::Category {
            category: general.clone(),
            content: Some(example_category("General chat", None)),
        },
    );
    // Signed on a parent this index never receives.
    let missing = IndexRecord::sign(
        &ov,
        state.heads(),
        IndexBody::Category {
            category: MessageId(FastHash(1004)),
            content: Some(example_category("Never arrived", None)),
        },
        &owner,
    )
    .expect("example record");
    let pending_record = write_on(
        &mut state,
        [missing.id()].into(),
        &owner,
        IndexBody::Category {
            category: MessageId(FastHash(1004)),
            content: None,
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
    }
}
