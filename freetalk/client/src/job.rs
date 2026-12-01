//! One archivist run over a board, independent of where the rooms and the
//! archives come from: the UI's archivist (`ui/src/archive/runner.rs`)
//! builds it from its signals, riverctl's headless one from the node.
//!
//! [`build_job`] gathers what the planner needs (the board's room and each
//! restricted category's room the client holds, the owner-signed index
//! records each archive must carry, the categories, the posts to purge);
//! [`plan`] runs `freetalk_archive_core::archivist` over each room against
//! the archives held and returns the writes per archive. On the owner's
//! client, [`grant_records`] says which archivist grants the index needs.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use ed25519_dalek::{SigningKey, VerifyingKey};
use freetalk_archive_core::archivist::{Archivist, Limits, Slot};
use freetalk_archive_core::{ArchiveDelta, ArchiveState};
use freetalk_index_core::{
    ArchiveHead, AuthorityView, IndexBody, IndexRecord, IndexState, Key, ModAction, RecordId,
};
use river_core::room_state::content::CONTENT_TYPE_CATEGORY;
use river_core::room_state::member::MemberId;
use river_core::room_state::message::MessageId;
use river_core::room_state::privacy::PrivacyMode;
use river_core::ChatRoomStateV1;

/// A room as the archivist reads it.
#[derive(Clone, Debug)]
pub struct RoomInput {
    pub owner_vk: VerifyingKey,
    pub state: ChatRoomStateV1,
    /// The room secrets this client holds, by version (empty when public).
    pub secrets: HashMap<u32, [u8; 32]>,
    /// The version new content is sealed under, when this client holds it.
    pub current_version: Option<u32>,
}

impl RoomInput {
    pub fn is_private(&self) -> bool {
        self.state.configuration.configuration.privacy_mode == PrivacyMode::Private
    }

    /// The current secret and its version, if held.
    pub fn current(&self) -> Option<(&[u8; 32], u32)> {
        let v = self.current_version?;
        self.secrets.get(&v).map(|s| (s, v))
    }
}

/// What a run did, for the admin view and riverctl's report.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RunStatus {
    pub last_run_ms: Option<f64>,
    pub threads: usize,
    pub messages: usize,
    pub tombstones: usize,
    pub sealed: usize,
    pub error: Option<String>,
}

/// One run's inputs, owned.
pub struct Job {
    pub board: VerifyingKey,
    /// The board's room (`None`) and each restricted category's room
    /// (`Some(category)`) this client holds.
    pub rooms: Vec<(Option<MessageId>, RoomInput)>,
    pub signer: SigningKey,
    pub grant: Option<RecordId>,
    /// Owner-signed index records the archives must carry, per room.
    pub authority: BTreeMap<Option<MessageId>, Vec<IndexRecord>>,
    pub categories: BTreeSet<MessageId>,
    pub purged: BTreeSet<MessageId>,
    pub banned: BTreeSet<MemberId>,
    pub force: bool,
    pub limits: Limits,
    /// On the owner's client: the index's view, whose archivist grants the
    /// owner keeps in step with the admins ([`grant_records`]).
    pub owner_view: Option<AuthorityView>,
}

/// Whether `me` archives `board`: the owner, or a key with a standing
/// archivist grant in the board index.
pub fn may_archive(me: &VerifyingKey, board: &VerifyingKey, view: Option<&AuthorityView>) -> bool {
    me == board || view.is_some_and(|v| v.archivist_grant(&Key(*me)).is_some())
}

/// The category ids a room holds (content type 5, sealed or not).
pub fn room_categories(state: &ChatRoomStateV1) -> BTreeSet<MessageId> {
    state
        .recent_messages
        .messages
        .iter()
        .filter(|m| m.message.content.content_type() == CONTENT_TYPE_CATEGORY)
        .map(|m| m.id())
        .collect()
}

/// The posts a purge notice names, by the owner or an admin.
pub fn purged_by_notices(
    state: &IndexState,
    view: &AuthorityView,
    owner: &VerifyingKey,
) -> BTreeSet<MessageId> {
    state
        .records()
        .values()
        .filter(|r| r.signer.0 == *owner || view.admins.contains(&r.signer))
        .filter_map(|r| match &r.body {
            IndexBody::Moderate {
                action: ModAction::Notice { post, text, .. },
                ..
            } if !text.is_empty() => Some(post.clone()),
            _ => None,
        })
        .collect()
}

/// A job for `board`, signed by `signer`. `board_room`: the board's room;
/// `category_room`: the category room with this owner key, if the client
/// holds it (and it has synced); `index`: the board index, if known.
/// The caller checks [`may_archive`] first.
pub fn build_job(
    board: VerifyingKey,
    signer: SigningKey,
    board_room: RoomInput,
    category_room: &dyn Fn(&VerifyingKey) -> Option<RoomInput>,
    index: Option<(&IndexState, &AuthorityView)>,
    force: bool,
) -> Job {
    let me = Key(signer.verifying_key());
    let grant = if me.0 == board {
        None
    } else {
        index.and_then(|(_, v)| v.archivist_grant(&me))
    };
    let grant_record = grant.and_then(|g| index.and_then(|(s, _)| s.records().get(&g).cloned()));
    let mut authority: BTreeMap<Option<MessageId>, Vec<IndexRecord>> = BTreeMap::new();
    authority.insert(None, grant_record.clone().into_iter().collect());
    let mut categories = room_categories(&board_room.state);
    let banned = board_room
        .state
        .bans
        .0
        .iter()
        .map(|b| b.ban.banned_user)
        .collect();
    let mut rooms = vec![(None, board_room)];
    if let Some((state, view)) = index {
        categories.extend(view.categories.keys().cloned());
        for (cat, c) in &view.category_rooms {
            if let Some(croom) = category_room(&c.room_owner.0) {
                let mut auth: Vec<IndexRecord> = grant_record.clone().into_iter().collect();
                auth.extend(state.records().get(&c.record).cloned());
                authority.insert(Some(cat.clone()), auth);
                rooms.push((Some(cat.clone()), croom));
            }
        }
    }
    Job {
        board,
        rooms,
        signer,
        grant,
        authority,
        categories,
        purged: index
            .map(|(s, v)| purged_by_notices(s, v, &board))
            .unwrap_or_default(),
        banned,
        force,
        limits: Limits::default(),
        owner_view: index.filter(|_| me.0 == board).map(|(_, v)| v.clone()),
    }
}

/// Plans `job` against `states` (the board's archives this client holds)
/// and returns the writes per archive, with the run's status. `now_ms`
/// stamps the status only.
pub fn plan(
    job: &Job,
    states: &BTreeMap<Slot, ArchiveState>,
    now_ms: f64,
) -> (Vec<(Slot, ArchiveDelta)>, RunStatus) {
    let mut status = RunStatus {
        last_run_ms: Some(now_ms),
        ..Default::default()
    };
    let mut writes = Vec::new();
    let mut work = states.clone();
    // Archived posts by members the room bans are purged too.
    let mut purged = job.purged.clone();
    for s in states.values() {
        for (id, m) in &s.messages {
            if job.banned.contains(&m.message.author) {
                purged.insert(id.clone());
            }
        }
    }
    for (fixed, room) in &job.rooms {
        let reader = crate::reader::RoomReader {
            secrets: &room.secrets,
            private: room.is_private(),
            current: room.current(),
        };
        let a = Archivist {
            board_owner: job.board,
            room_owner: room.owner_vk,
            fixed_category: fixed.clone(),
            signer: &job.signer,
            grant: job.grant,
            authority: job.authority.get(fixed).cloned().unwrap_or_default(),
            categories: job.categories.clone(),
            limits: job.limits,
        };
        // A category room's archive is its category's alone; the board's
        // room never writes there.
        let mine: BTreeMap<Slot, ArchiveState> = work
            .iter()
            .filter(|((c, _), _)| match fixed {
                Some(f) => c.as_ref() == Some(f),
                None => true,
            })
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let p = a.plan(&room.state, &mine, &reader, &purged, job.force);
        status.threads += p.threads.len();
        status.messages += p.messages;
        status.tombstones += p.tombstones;
        status.sealed += p.sealed;
        for (slot, d) in p.writes {
            let params = crate::protocol::archive::current_params(&job.board, &slot);
            let _ = work
                .entry(slot.clone())
                .or_default()
                .apply_delta(&params, &d);
            writes.push((slot, d));
        }
    }
    (writes, status)
}

/// The owner's client: index records that bring the archivist grants in
/// step with the admins. `heads`: each key's batch chain heads per archive
/// this client holds (a revocation's frontier).
pub fn grant_records(
    view: &AuthorityView,
    heads: &BTreeMap<Key, BTreeSet<ArchiveHead>>,
) -> Vec<IndexBody> {
    let mut out = Vec::new();
    for admin in &view.admins {
        if view.archivist_grant(admin).is_none() {
            out.push(IndexBody::ArchivistGrant { key: *admin });
        }
    }
    for (id, a) in &view.archivists {
        if a.revoked.is_empty() && !view.admins.contains(&a.key) && a.key != view.owner {
            out.push(IndexBody::ArchivistRevoke {
                grant: *id,
                frontier: heads.get(&a.key).cloned().unwrap_or_default(),
            });
        }
    }
    out
}

/// Each signer's batch chain heads in `states`.
pub fn chain_heads(states: &BTreeMap<Slot, ArchiveState>) -> BTreeMap<Key, BTreeSet<ArchiveHead>> {
    let mut out: BTreeMap<Key, BTreeSet<ArchiveHead>> = BTreeMap::new();
    for ((cat, seg), s) in states {
        for (k, st) in s.view().archivists {
            for h in st.heads {
                out.entry(k).or_default().insert(ArchiveHead {
                    category: cat.clone(),
                    segment: *seg,
                    batch: h,
                });
            }
        }
    }
    out
}
