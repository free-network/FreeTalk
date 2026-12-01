//! Example data: a representative board index for the UI's sample board
//! (`ui/src/sample_board.rs`, example-data builds) and for tests. Keys come
//! from fixed bytes, so the index is the same on every build.

use std::collections::BTreeSet;

use ed25519_dalek::SigningKey;
use freenet_scaffold::util::FastHash;
use river_core::room_state::content::CategoryContentV1;
use river_core::room_state::message::MessageId;

pub use crate::moderation::BoardPosts;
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
                sealed: None,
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
                sealed: None,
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
            sealed: None,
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
            sealed: None,
        },
    );
    let edited_category_record = write(
        &mut state,
        &admin,
        IndexBody::Category {
            category: announcements.clone(),
            content: Some(example_category("News", None)),
            layout: in_community(1),
            sealed: None,
        },
    );
    let nested_edit_record = write(
        &mut state,
        &helper,
        IndexBody::Category {
            category: general.clone(),
            content: Some(example_category("General chat", None)),
            layout: in_community(2),
            sealed: None,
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
            sealed: None,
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
            sealed: None,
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

/// The room posts the example moderation (phase 2) acts on. A sample board
/// passes its own message ids; [`ExamplePosts::fixed`] has ids for tests.
#[derive(Clone, Debug)]
pub struct ExamplePosts {
    /// Pinned by the owner.
    pub pinned: MessageId,
    /// Announced by the admin.
    pub announced: MessageId,
    /// Closed by the admin; `closed_frontier` are its replies at the time.
    pub closed: MessageId,
    pub closed_frontier: BTreeSet<MessageId>,
    /// Closed, then reopened.
    pub reopened: MessageId,
    /// Moved concurrently by the owner to `move_a` and the admin to
    /// `move_b`; the higher record id wins.
    pub moving: MessageId,
    pub move_a: Option<MessageId>,
    pub move_b: Option<MessageId>,
    /// Merged into `merge_target`, which the moderator then retitles.
    pub merged: MessageId,
    pub merge_target: MessageId,
    /// A reply split into a thread of its own under `split_to`.
    pub split_reply: MessageId,
    pub split_to: Option<MessageId>,
    /// Hidden by the helper (scoped to General), restored by the admin; in
    /// General or below.
    pub hidden_restored: MessageId,
    /// Trashed by the trash moderator before their grant was revoked.
    pub trashed: MessageId,
    /// Target of the ignored records: stays as it is. In General or below.
    pub untouched: MessageId,
    /// A post outside General (in Announcements) the helper tries to hide.
    pub outside_scope: MessageId,
    /// A purged post (its author banned, gone from the room), and the
    /// category its replacement notice shows under.
    pub purged: MessageId,
    pub purged_category: Option<MessageId>,
}

impl ExamplePosts {
    /// Fixed ids for tests, in [`ExampleCategories::fixed`]'s categories
    /// (see [`example_board_posts`]).
    pub fn fixed() -> Self {
        let m = |n| MessageId(FastHash(n));
        let cats = ExampleCategories::fixed();
        ExamplePosts {
            pinned: m(2001),
            announced: m(2002),
            closed: m(2003),
            closed_frontier: [m(2101), m(2102)].into(),
            reopened: m(2004),
            moving: m(2005),
            move_a: Some(cats.general.clone()),
            move_b: Some(cats.off_topic.clone()),
            merged: m(2006),
            merge_target: m(2007),
            split_reply: m(2103),
            split_to: Some(cats.general.clone()),
            hidden_restored: m(2008),
            trashed: m(2009),
            untouched: m(2010),
            outside_scope: m(2011),
            purged: m(2012),
            purged_category: None,
        }
    }
}

/// The room the fixed [`ExamplePosts`] live in: General holds most threads,
/// Announcements the pinned, announced and out-of-scope ones; the closed
/// thread has its two counted replies and a backdated one (2104) outside the
/// frontier; the split reply answers the merge target; the purged post is
/// absent.
pub fn example_board_posts() -> crate::moderation::BoardPosts {
    use crate::moderation::Place;
    let m = |n| MessageId(FastHash(n));
    let cats = ExampleCategories::fixed();
    let (_, _, retro, _) = example_layout_ids();
    let mut b = crate::moderation::BoardPosts::default();
    b.categories.insert(cats.general.clone(), None);
    b.categories.insert(cats.announcements.clone(), None);
    b.categories
        .insert(cats.off_topic.clone(), Some(cats.general.clone()));
    b.categories.insert(retro, Some(cats.off_topic.clone()));
    let in_cat = |c: &MessageId| Place::Category(Some(c.clone()));
    for n in [2003, 2004, 2006, 2007, 2008, 2009, 2010] {
        b.posts.insert(m(n), in_cat(&cats.general));
    }
    for n in [2001, 2002, 2011] {
        b.posts.insert(m(n), in_cat(&cats.announcements));
    }
    b.posts.insert(m(2005), Place::Category(None));
    for n in [2101, 2102, 2104] {
        b.posts.insert(m(n), Place::Reply(m(2003)));
    }
    b.posts.insert(m(2103), Place::Reply(m(2007)));
    b
}

/// The extra key the example moderation needs: a moderator with a
/// board-wide `ManageTrash` and `HidePosts` grant, revoked after their
/// first trash.
pub fn example_trash_moderator() -> SigningKey {
    SigningKey::from_bytes(&[0xA5; 32])
}

/// The example moderation's records, by what they show.
#[derive(Clone, Debug)]
pub struct ExampleModeration {
    pub pin: RecordId,
    pub announce: RecordId,
    pub close: RecordId,
    pub reopen: RecordId,
    /// The two concurrent moves of `moving`.
    pub move_by_owner: RecordId,
    pub move_by_admin: RecordId,
    pub merge: RecordId,
    pub retitle: RecordId,
    pub split: RecordId,
    pub hide: RecordId,
    pub restore: RecordId,
    pub trash: RecordId,
    pub trash_grant: RecordId,
    pub trash_revocation: RecordId,
    pub notice: RecordId,
    /// Ignored: the moderator (no `ManageTrash`) trashes `untouched`.
    pub unauthorized: RecordId,
    /// Ignored: the trash moderator hides `untouched` after the revocation.
    pub revoked_later: RecordId,
    /// Ignored: the revoked admin hides `untouched` after her revocation.
    pub revoked_admin_later: RecordId,
    /// Ignored: the helper (scoped to General) hides `outside_scope`.
    pub out_of_scope: RecordId,
}

/// Appends the example moderation to `ex`'s index: every action with a
/// reason, two concurrent moves, a merge then a retitle, a split, a hide
/// undone by a restore, a trash, a purge notice, and four ignored records
/// (a missing power, a revoked moderator's later record, a revoked admin's
/// later record, a scoped moderator outside their scope).
pub fn add_example_moderation(
    ex: &mut ExampleIndex,
    trash_moderator: &SigningKey,
    posts: &ExamplePosts,
) -> ExampleModeration {
    use crate::record::{ModAction, ModReason, ReasonCode};
    let ov = ex.owner.verifying_key();
    let act = |action: ModAction, code: ReasonCode, text: &str| IndexBody::Moderate {
        action,
        reason: ModReason::new(code, text),
    };
    let write_on = |state: &mut IndexState,
                    parents: BTreeSet<RecordId>,
                    signer: &SigningKey,
                    body: IndexBody| {
        let r = IndexRecord::sign(&ov, parents, body, signer).expect("example record");
        let id = r.id();
        state
            .apply_delta(&ov, &IndexDelta { records: vec![r] })
            .expect("example record applies");
        id
    };
    let w = |state: &mut IndexState, signer: &SigningKey, body: IndexBody| {
        let h = state.heads();
        write_on(state, h, signer, body)
    };
    let s = &mut ex.state;
    let (owner, admin, moderator, helper, revoked_admin) = (
        &ex.owner,
        &ex.admin,
        &ex.moderator,
        &ex.helper,
        &ex.revoked_admin,
    );

    let pin = w(
        s,
        owner,
        act(
            ModAction::Pin {
                post: posts.pinned.clone(),
            },
            ReasonCode::Housekeeping,
            "Read this first",
        ),
    );
    let announce = w(
        s,
        admin,
        act(
            ModAction::Announce {
                post: posts.announced.clone(),
            },
            ReasonCode::Housekeeping,
            "Board-wide pointer for newcomers",
        ),
    );
    let close = w(
        s,
        admin,
        act(
            ModAction::Close {
                post: posts.closed.clone(),
                frontier: posts.closed_frontier.clone(),
                pages: Default::default(),
            },
            ReasonCode::Resolved,
            "Answered",
        ),
    );
    w(
        s,
        admin,
        act(
            ModAction::Close {
                post: posts.reopened.clone(),
                frontier: BTreeSet::new(),
                pages: Default::default(),
            },
            ReasonCode::OffTopic,
            "",
        ),
    );
    let reopen = w(
        s,
        admin,
        act(
            ModAction::Reopen {
                post: posts.reopened.clone(),
            },
            ReasonCode::Other,
            "Closed by mistake",
        ),
    );
    let before_moves = s.heads();
    let move_by_owner = write_on(
        s,
        before_moves.clone(),
        owner,
        act(
            ModAction::Move {
                post: posts.moving.clone(),
                to: posts.move_a.clone(),
            },
            ReasonCode::Housekeeping,
            "Filing it",
        ),
    );
    let move_by_admin = write_on(
        s,
        before_moves,
        admin,
        act(
            ModAction::Move {
                post: posts.moving.clone(),
                to: posts.move_b.clone(),
            },
            ReasonCode::Housekeeping,
            "Filing it elsewhere, at the same time",
        ),
    );
    let merge = w(
        s,
        admin,
        act(
            ModAction::Merge {
                post: posts.merged.clone(),
                into: posts.merge_target.clone(),
            },
            ReasonCode::Duplicate,
            "Same question",
        ),
    );
    let retitle = w(
        s,
        moderator,
        act(
            ModAction::Retitle {
                post: posts.merge_target.clone(),
                title: "Build tips (merged)".into(),
                sealed_title: None,
            },
            ReasonCode::Housekeeping,
            "",
        ),
    );
    let split = w(
        s,
        owner,
        act(
            ModAction::Split {
                post: posts.split_reply.clone(),
                to: posts.split_to.clone(),
                title: "A tangent (split off)".into(),
                sealed_title: None,
            },
            ReasonCode::OffTopic,
            "Worth its own thread",
        ),
    );
    let hide = w(
        s,
        helper,
        act(
            ModAction::Hide {
                post: posts.hidden_restored.clone(),
            },
            ReasonCode::Abuse,
            "Reported",
        ),
    );
    let restore = w(
        s,
        admin,
        act(
            ModAction::Restore {
                post: posts.hidden_restored.clone(),
            },
            ReasonCode::Other,
            "Report was wrong",
        ),
    );
    let trash_grant = w(
        s,
        owner,
        IndexBody::Grant {
            principal: Principal::Key(Key(trash_moderator.verifying_key())),
            powers: [Power::ManageTrash, Power::HidePosts].into(),
            categories: BTreeSet::new(),
        },
    );
    let trash = w(
        s,
        trash_moderator,
        act(
            ModAction::Trash {
                post: posts.trashed.clone(),
            },
            ReasonCode::Spam,
            "",
        ),
    );
    let trash_revocation = {
        let entries = s.heads_by(&[Key(trash_moderator.verifying_key())].into());
        w(
            s,
            owner,
            IndexBody::GrantRevoke {
                grant: trash_grant,
                frontier: Frontier {
                    entries,
                    pages: BTreeSet::new(),
                },
            },
        )
    };
    let notice = w(
        s,
        owner,
        act(
            ModAction::Notice {
                post: posts.purged.clone(),
                category: posts.purged_category.clone(),
                text: "A post here was removed: its author was banned for spam.".into(),
                sealed_text: None,
            },
            ReasonCode::Spam,
            "Purged",
        ),
    );
    let unauthorized = w(
        s,
        moderator,
        act(
            ModAction::Trash {
                post: posts.untouched.clone(),
            },
            ReasonCode::Spam,
            "Bob has no trash power",
        ),
    );
    let revoked_later = w(
        s,
        trash_moderator,
        act(
            ModAction::Hide {
                post: posts.untouched.clone(),
            },
            ReasonCode::Abuse,
            "After my grant was revoked",
        ),
    );
    let revoked_admin_later = w(
        s,
        revoked_admin,
        act(
            ModAction::Hide {
                post: posts.untouched.clone(),
            },
            ReasonCode::Abuse,
            "After my admin was revoked",
        ),
    );
    let out_of_scope = w(
        s,
        helper,
        act(
            ModAction::Hide {
                post: posts.outside_scope.clone(),
            },
            ReasonCode::OffTopic,
            "Outside my category",
        ),
    );
    ExampleModeration {
        pin,
        announce,
        close,
        reopen,
        move_by_owner,
        move_by_admin,
        merge,
        retitle,
        split,
        hide,
        restore,
        trash,
        trash_grant,
        trash_revocation,
        notice,
        unauthorized,
        revoked_later,
        revoked_admin_later,
        out_of_scope,
    }
}

/// The example key epochs (phase 3): the moderators' epoch 0, a rotation
/// after the helper leaves the moderators, epoch 1, and two ignored epochs.
#[cfg(feature = "seal")]
#[derive(Clone, Debug)]
pub struct ExampleEpochs {
    /// Epoch 0 of the moderators, by the owner: wrapped to the owner, the
    /// admin, the moderator and the helper.
    pub old_epoch: RecordId,
    pub old_key: crate::seal::EpochKey,
    /// The admin removes the helper from "Helpers": she is no longer a
    /// moderator.
    pub removal: RecordId,
    /// Epoch 1, by the admin: wrapped to the owner, the admin and the
    /// moderator, chained to epoch 0. The helper cannot open it.
    pub new_epoch: RecordId,
    pub new_key: crate::seal::EpochKey,
    /// Ignored: the moderator (not an admin) publishes an epoch.
    pub unauthorized_epoch: RecordId,
    /// Ignored (`BadEpoch`): the admin wraps an epoch to a non-moderator.
    pub bad_epoch: RecordId,
}

fn example_write(ex: &mut ExampleIndex, signer: &SigningKey, body: IndexBody) -> RecordId {
    let ov = ex.owner.verifying_key();
    let r = IndexRecord::sign(&ov, ex.state.heads(), body, signer).expect("example record");
    let id = r.id();
    ex.state
        .apply_delta(&ov, &IndexDelta { records: vec![r] })
        .expect("example record applies");
    id
}

/// Appends the example key epochs to `ex` (after [`add_example_moderation`]):
/// see [`ExampleEpochs`]. `outsider` is a board member who moderates
/// nothing. Keys derive from fixed seeds, so the records are the same on
/// every build with the same keys.
#[cfg(feature = "seal")]
pub fn add_example_epochs(ex: &mut ExampleIndex, outsider: &Key) -> ExampleEpochs {
    use crate::record::EpochScope;
    use crate::seal::{derive_epoch_key, next_epoch, wrap, Keyring};
    let ov = ex.owner.verifying_key();
    let scope = EpochScope::Moderators;
    let owner = ex.owner.clone();
    let admin = ex.admin.clone();
    let moderator = ex.moderator.clone();

    let old_key = derive_epoch_key(&[0xE0; 32], &scope, 0);
    let view = ex.state.materialize(&ov);
    let body = next_epoch(&view, scope, &old_key, &Keyring::default());
    let old_epoch = example_write(ex, &owner, body);

    let helper = Key(ex.helper.verifying_key());
    let entries = ex.state.heads_by(&[helper].into());
    let removal = example_write(
        ex,
        &admin,
        IndexBody::GroupRemove {
            group: ex.helpers_group,
            principal: Principal::Key(helper),
            role: GroupRole::Member,
            frontier: Frontier {
                entries,
                pages: BTreeSet::new(),
            },
        },
    );

    let new_key = derive_epoch_key(&[0xE1; 32], &scope, 1);
    let view = ex.state.materialize(&ov);
    let admins_ring = Keyring::open(&ex.state, &view, &admin);
    let body = next_epoch(&view, scope, &new_key, &admins_ring);
    let new_epoch = example_write(ex, &admin, body);

    let stray = derive_epoch_key(&[0xE2; 32], &scope, 2);
    let unauthorized_epoch = example_write(
        ex,
        &moderator,
        IndexBody::KeyEpoch {
            scope,
            epoch: 0,
            public: crate::record::Bytes(crate::seal::epoch_public(&stray).to_vec()),
            wraps: [(
                Key(moderator.verifying_key()),
                wrap(&stray, &Key(moderator.verifying_key())),
            )]
            .into(),
            chain: Default::default(),
        },
    );
    let bad_epoch = example_write(
        ex,
        &admin,
        IndexBody::KeyEpoch {
            scope,
            epoch: 0,
            public: crate::record::Bytes(crate::seal::epoch_public(&stray).to_vec()),
            wraps: [(*outsider, wrap(&stray, outsider))].into(),
            chain: Default::default(),
        },
    );
    ExampleEpochs {
        old_epoch,
        old_key,
        removal,
        new_epoch,
        new_key,
        unauthorized_epoch,
        bad_epoch,
    }
}

/// What the phase 3 example acts on: room ids and member keys a sample
/// board passes in.
#[cfg(feature = "seal")]
#[derive(Clone, Debug)]
pub struct ExamplePhase3Input {
    /// A room category the index marks moderated.
    pub moderated: MessageId,
    pub moderated_content: CategoryContentV1,
    /// Threads in it: left pending (and an unauthorized approval of it),
    /// approved, rejected.
    pub pending: MessageId,
    pub approved: MessageId,
    pub rejected: MessageId,
    /// A report the admin resolves (action: banned, linking `resolved_link`),
    /// and one the revoked trash moderator tries to resolve.
    pub resolved_report: MessageId,
    pub resolved_link: Option<RecordId>,
    pub open_report: MessageId,
    /// Warned by the admin.
    pub warned: Key,
    /// Suspended by the owner until `due_until` (in the past) and
    /// `later_until` (in the future); unix seconds.
    pub suspended_due: Key,
    pub due_until: u64,
    pub suspended_later: Key,
    pub later_until: u64,
}

/// The phase 3 example's records.
#[cfg(feature = "seal")]
#[derive(Clone, Debug)]
pub struct ExamplePhase3 {
    pub moderated_category: RecordId,
    pub approve: RecordId,
    pub reject: RecordId,
    /// Ignored: the moderator (no `ManageTrash`) approves the pending thread.
    pub unauthorized_approve: RecordId,
    pub warning: RecordId,
    /// Ignored: the revoked admin warns.
    pub unauthorized_warning: RecordId,
    pub suspension_due: RecordId,
    pub suspension_later: RecordId,
    /// Ignored: the moderator (not an admin) suspends.
    pub unauthorized_suspension: RecordId,
    pub resolution: RecordId,
    /// Ignored: the trash moderator, revoked, resolves the open report.
    pub unauthorized_resolution: RecordId,
}

/// Appends the phase 3 example to `ex`: a moderated category with an
/// approved, a rejected and a pending thread, a warning, two suspensions
/// (one due for lift), a resolved report, and one ignored record of each
/// new kind.
#[cfg(feature = "seal")]
pub fn add_example_phase3(
    ex: &mut ExampleIndex,
    trash_moderator: &SigningKey,
    input: &ExamplePhase3Input,
) -> ExamplePhase3 {
    use crate::record::{MemberAction, ModAction, ModReason, ReasonCode, ReportAction};
    let owner = ex.owner.clone();
    let admin = ex.admin.clone();
    let moderator = ex.moderator.clone();
    let revoked_admin = ex.revoked_admin.clone();
    let act = |action: ModAction, code: ReasonCode, text: &str| IndexBody::Moderate {
        action,
        reason: ModReason::new(code, text),
    };
    let moderated_category = example_write(
        ex,
        &owner,
        IndexBody::Category {
            category: input.moderated.clone(),
            content: Some(input.moderated_content.clone()),
            layout: Some(CategoryLayout {
                moderated: true,
                ..Default::default()
            }),
            sealed: None,
        },
    );
    let approve = example_write(
        ex,
        &admin,
        act(
            ModAction::Approve {
                post: input.approved.clone(),
            },
            ReasonCode::Other,
            "Welcome!",
        ),
    );
    let reject = example_write(
        ex,
        &owner,
        act(
            ModAction::Reject {
                post: input.rejected.clone(),
            },
            ReasonCode::Spam,
            "Advertising",
        ),
    );
    let unauthorized_approve = example_write(
        ex,
        &moderator,
        act(
            ModAction::Approve {
                post: input.pending.clone(),
            },
            ReasonCode::Other,
            "Bob cannot approve here",
        ),
    );
    let note = |action: MemberAction, code: ReasonCode, text: &str| IndexBody::Member {
        action,
        reason: ModReason::new(code, text),
    };
    let warning = example_write(
        ex,
        &admin,
        note(
            MemberAction::Warn {
                member: input.warned,
            },
            ReasonCode::OffTopic,
            "Please keep introductions in Introductions.",
        ),
    );
    let unauthorized_warning = example_write(
        ex,
        &revoked_admin,
        note(
            MemberAction::Warn {
                member: input.warned,
            },
            ReasonCode::Abuse,
            "After my admin was revoked",
        ),
    );
    let suspension_due = example_write(
        ex,
        &owner,
        note(
            MemberAction::Suspend {
                member: input.suspended_due,
                until: input.due_until,
            },
            ReasonCode::Spam,
            "Token spam, one week",
        ),
    );
    let suspension_later = example_write(
        ex,
        &owner,
        note(
            MemberAction::Suspend {
                member: input.suspended_later,
                until: input.later_until,
            },
            ReasonCode::Abuse,
            "Cooling off",
        ),
    );
    let unauthorized_suspension = example_write(
        ex,
        &moderator,
        note(
            MemberAction::Suspend {
                member: input.warned,
                until: input.later_until,
            },
            ReasonCode::Other,
            "Bob is not an admin",
        ),
    );
    let resolution = example_write(
        ex,
        &admin,
        IndexBody::Resolve {
            report: input.resolved_report.clone(),
            resolved: true,
            action: ReportAction::Banned,
            links: input.resolved_link.into_iter().collect(),
            reason: ModReason::new(ReasonCode::Spam, "Author banned, post purged"),
        },
    );
    let unauthorized_resolution = example_write(
        ex,
        trash_moderator,
        IndexBody::Resolve {
            report: input.open_report.clone(),
            resolved: true,
            action: ReportAction::NoAction,
            links: BTreeSet::new(),
            reason: ModReason::new(ReasonCode::Other, "After my grant was revoked"),
        },
    );
    ExamplePhase3 {
        moderated_category,
        approve,
        reject,
        unauthorized_approve,
        warning,
        unauthorized_warning,
        suspension_due,
        suspension_later,
        unauthorized_suspension,
        resolution,
        unauthorized_resolution,
    }
}

/// What the example restricted categories (phase 5) name.
#[cfg(feature = "seal")]
pub struct ExampleCategoryRoomsInput {
    /// A restricted category with posts in its room.
    pub restricted: MessageId,
    /// A restricted category whose room holds nothing yet.
    pub empty: MessageId,
    /// Its access group's members (besides `removed`).
    pub access: BTreeSet<Key>,
    /// Its moderator group's members.
    pub moderators: BTreeSet<Key>,
    /// In the access group at first; the admin removes them, so the room
    /// still holds them until a sync bans them.
    pub removed: Key,
}

/// The example restricted categories' records (phase 5).
#[cfg(feature = "seal")]
#[derive(Clone, Debug)]
pub struct ExampleCategoryRooms {
    pub access_group: RecordId,
    pub moderator_group: RecordId,
    /// The owner's `CategoryRoom` for `restricted`.
    pub room_record: RecordId,
    /// The room's derived owner key (the owner's client holds it).
    pub room_key: SigningKey,
    /// The admin's removal of `removed` from the access group.
    pub removal: RecordId,
    pub empty_access_group: RecordId,
    pub empty_room_record: RecordId,
    pub empty_room_key: SigningKey,
    /// Ignored: the admin (not the owner) names a room for `restricted`.
    pub ignored_record: RecordId,
}

/// Appends the example restricted categories to `ex` (phase 5): an access
/// group and a moderator group for `restricted`, its owner-signed
/// `CategoryRoom`, the admin removing `removed` from its access group, an
/// empty restricted category with its own access group, and an ignored
/// `CategoryRoom` by the admin. Room keys derive from the owner's key, so
/// they are the same on every build with the same keys.
#[cfg(feature = "seal")]
pub fn add_example_category_rooms(
    ex: &mut ExampleIndex,
    input: &ExampleCategoryRoomsInput,
) -> ExampleCategoryRooms {
    use crate::category_room::category_room_key;
    let owner = ex.owner.clone();
    let admin = ex.admin.clone();
    let mut access: BTreeSet<Principal> = input.access.iter().map(|k| Principal::Key(*k)).collect();
    access.insert(Principal::Key(input.removed));
    let access_group = example_write(
        ex,
        &owner,
        IndexBody::GroupCreate {
            name: "Staff room access".into(),
            owners: [Principal::Key(Key(admin.verifying_key()))].into(),
            members: access,
        },
    );
    let moderator_group = example_write(
        ex,
        &owner,
        IndexBody::GroupCreate {
            name: "Staff room moderators".into(),
            owners: BTreeSet::new(),
            members: input
                .moderators
                .iter()
                .map(|k| Principal::Key(*k))
                .collect(),
        },
    );
    let room_key = category_room_key(&owner, &input.restricted);
    let room_record = example_write(
        ex,
        &owner,
        IndexBody::CategoryRoom {
            category: input.restricted.clone(),
            room_owner_vk: Key(room_key.verifying_key()),
            access: access_group,
            moderators: Some(moderator_group),
        },
    );
    let frontier = Frontier {
        entries: ex.state.heads_by(&[input.removed].into()),
        pages: BTreeSet::new(),
    };
    let removal = example_write(
        ex,
        &admin,
        IndexBody::GroupRemove {
            group: access_group,
            principal: Principal::Key(input.removed),
            role: GroupRole::Member,
            frontier,
        },
    );
    let empty_access_group = example_write(
        ex,
        &owner,
        IndexBody::GroupCreate {
            name: "Vault access".into(),
            owners: BTreeSet::new(),
            members: BTreeSet::new(),
        },
    );
    let empty_room_key = category_room_key(&owner, &input.empty);
    let empty_room_record = example_write(
        ex,
        &owner,
        IndexBody::CategoryRoom {
            category: input.empty.clone(),
            room_owner_vk: Key(empty_room_key.verifying_key()),
            access: empty_access_group,
            moderators: None,
        },
    );
    let ignored_record = example_write(
        ex,
        &admin,
        IndexBody::CategoryRoom {
            category: input.restricted.clone(),
            room_owner_vk: Key(admin.verifying_key()),
            access: access_group,
            moderators: None,
        },
    );
    ExampleCategoryRooms {
        access_group,
        moderator_group,
        room_record,
        room_key,
        removal,
        empty_access_group,
        empty_room_record,
        empty_room_key,
        ignored_record,
    }
}

/// Leftovers: the big thread the example's paged close names.
#[derive(Clone, Debug)]
pub struct ExampleBigThread {
    pub thread: MessageId,
    /// Every reply the close counts: the ones the room holds and more the
    /// room has pruned, past one frontier's 1024.
    pub replies: BTreeSet<MessageId>,
}

/// The leftovers example's records, by what they show.
#[derive(Clone, Debug)]
pub struct ExampleLeftovers {
    /// The owner's `PinPosts` grant to the burst key.
    pub burst_grant: RecordId,
    /// The burst: concurrent `Unpin`s of the big thread by one key, all on
    /// the same parents, so the index is far wider than 64 heads.
    pub burst: Vec<RecordId>,
    /// Burst records past the key's bound (`Reason::SignerCap`): the
    /// highest ids, when the burst is longer than `MAX_SIGNER_RECORDS`.
    pub capped: Vec<RecordId>,
    /// The folds the owner's next write needed.
    pub folds: Vec<RecordId>,
    /// The close's reply pages and the close itself.
    pub pages: Vec<RecordId>,
    pub close: RecordId,
}

/// The burst key of [`add_example_leftovers`]: a moderator whose client
/// wrote far too many records at once.
pub fn example_burst_key() -> SigningKey {
    SigningKey::from_bytes(&[0xA6; 32])
}

/// Appends the leftovers example to `ex` (last, after every other example):
/// the owner grants [`example_burst_key`] `PinPosts` on the board; that key
/// writes `burst` concurrent `Unpin`s of the big thread (no effect; past
/// `MAX_SIGNER_RECORDS` they are ignored as `SignerCap`); then the owner
/// closes the big thread counting every reply of `big`, which folds the
/// burst's heads first and puts the frontier on pages.
pub fn add_example_leftovers(
    ex: &mut ExampleIndex,
    big: &ExampleBigThread,
    burst: usize,
) -> ExampleLeftovers {
    use crate::record::{ModAction, ModReason, ReasonCode};
    let ov = ex.owner.verifying_key();
    let owner = ex.owner.clone();
    let sam = example_burst_key();
    let write = |ex: &mut ExampleIndex, signer: &SigningKey, body: IndexBody| {
        let (rs, kept) = ex
            .state
            .write(&ov, body, signer)
            .expect("example record signs");
        assert!(kept, "example record kept");
        rs
    };
    let burst_grant = write(
        ex,
        &owner,
        IndexBody::Grant {
            principal: Principal::Key(Key(sam.verifying_key())),
            powers: [Power::PinPosts].into(),
            categories: BTreeSet::new(),
        },
    )
    .last()
    .expect("a record")
    .id();
    let base = ex.state.heads();
    let records: Vec<IndexRecord> = (0..burst)
        .map(|n| {
            IndexRecord::sign(
                &ov,
                base.clone(),
                IndexBody::Moderate {
                    action: ModAction::Unpin {
                        post: big.thread.clone(),
                    },
                    reason: ModReason::new(ReasonCode::Other, format!("Burst {n}")),
                },
                &sam,
            )
            .expect("burst record signs")
        })
        .collect();
    for chunk in records.chunks(crate::state::MAX_DELTA_RECORDS) {
        ex.state
            .apply_delta(
                &ov,
                &IndexDelta {
                    records: chunk.to_vec(),
                },
            )
            .expect("burst applies");
    }
    let mut ids: Vec<RecordId> = records.iter().map(IndexRecord::id).collect();
    ids.sort();
    let capped = ids
        .iter()
        .skip(crate::state::MAX_SIGNER_RECORDS)
        .copied()
        .collect();
    let written = write(
        ex,
        &owner,
        IndexBody::Moderate {
            action: ModAction::Close {
                post: big.thread.clone(),
                frontier: big.replies.clone(),
                pages: BTreeSet::new(),
            },
            reason: ModReason::new(
                ReasonCode::Resolved,
                "Closed with every reply it ever had, on pages.",
            ),
        },
    );
    let close = written.last().expect("the close").id();
    let folds = written
        .iter()
        .filter(|r| matches!(r.body, IndexBody::Fold))
        .map(IndexRecord::id)
        .collect();
    let pages = written
        .iter()
        .filter(|r| matches!(r.body, IndexBody::ReplyPage { .. }))
        .map(IndexRecord::id)
        .collect();
    ExampleLeftovers {
        burst_grant,
        burst: ids,
        capped,
        folds,
        pages,
        close,
    }
}

/// A big thread for tests: `present` replies the room holds (ids 3001..)
/// and `pruned` more it no longer does (ids 4001..).
pub fn example_big_thread(present: usize, pruned: usize) -> ExampleBigThread {
    let m = |n: usize| MessageId(FastHash(n as i64));
    ExampleBigThread {
        thread: m(3000),
        replies: (0..present)
            .map(|i| m(3001 + i))
            .chain((0..pruned).map(|i| m(40_001 + i)))
            .collect(),
    }
}

/// Phase 7: the example's image records.
#[derive(Clone, Debug)]
pub struct ExampleFiles {
    /// `attacher`'s board-wide `AttachImages` grant.
    pub attach_grant: RecordId,
    /// The moderator's board-wide `RetireImages` grant.
    pub retire_grant: RecordId,
    /// The moderator's denial of `denied`.
    pub denial: RecordId,
    /// The admin's public-uploads switch: ignored (owner only).
    pub ignored_policy: RecordId,
}

/// Appends the example image records to `ex`: `attacher` may attach images
/// on the whole board, the example's moderator may retire them and denies
/// `denied`, a public-uploads switch by the admin is ignored, and public uploads stay off (so a member without the
/// power has a post whose image does not show).
pub fn add_example_files(ex: &mut ExampleIndex, attacher: &Key, denied: RecordId) -> ExampleFiles {
    let owner = ex.owner.clone();
    let moderator = ex.moderator.clone();
    let admin = ex.admin.clone();
    let attach_grant = example_write(
        ex,
        &owner,
        IndexBody::Grant {
            principal: crate::Principal::Key(*attacher),
            powers: [crate::Power::AttachImages].into(),
            categories: BTreeSet::new(),
        },
    );
    let retire_grant = example_write(
        ex,
        &owner,
        IndexBody::Grant {
            principal: crate::Principal::Key(Key(moderator.verifying_key())),
            powers: [crate::Power::RetireImages, crate::Power::AttachImages].into(),
            categories: BTreeSet::new(),
        },
    );
    let denial = example_write(
        ex,
        &moderator,
        IndexBody::FileDeny {
            file: denied,
            denied: true,
            reason: crate::ModReason::new(crate::ReasonCode::Abuse, "Not suitable for this board"),
        },
    );
    let ignored_policy = example_write(
        ex,
        &admin,
        IndexBody::FilePolicy {
            public_uploads: true,
        },
    );
    ExampleFiles {
        attach_grant,
        retire_grant,
        denial,
        ignored_policy,
    }
}
