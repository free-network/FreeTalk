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
