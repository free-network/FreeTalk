//! FreeTalk: the board index in the app (`docs/freetalk-plaza-port.md`,
//! phase 0b).
//!
//! Every board has a board index, a control-plane contract next to its River
//! room (`freetalk/index-core`). Its key is derived from the board owner's
//! key and the committed index contract WASM ([`protocol`]), so nobody has to
//! announce it. This module:
//!
//! - holds each board's index (`IndexState`) and its materialized
//!   `AuthorityView` ([`BOARD_INDEXES`], [`index_for`]), which
//!   `forum::current_board()` folds into the board's categories, so a
//!   category the room pruned still shows;
//! - GETs, subscribes, merges updates and pushes this client's records
//!   ([`sync`]), with the answers routed here from River's response handler
//!   the way `discover_index` and `public_room` claim theirs
//!   ([`deliver_state`], [`deliver_update`], [`deliver_not_found`],
//!   [`claims`]);
//! - mirrors room categories and River deputies into index records when
//!   this client is the owner or an admin ([`writer`]);
//! - holds the sample board's and the example data's index, built from
//!   `freetalk_index_core::fixtures` ([`example`]); those are local and
//!   never synced.

pub mod example;
pub mod protocol;
pub mod sync;
pub mod writer;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use dioxus::prelude::*;
use ed25519_dalek::VerifyingKey;
use freetalk_index_core::{AuthorityView, IndexState, Key};
use river_core::room_state::member::MemberId;

use crate::room_data::RoomData;
use writer::RoomFacts;

/// Where a board's index came from.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Source {
    /// Synced with the network. `on_network`: `None` until the first answer,
    /// then whether the network holds the index at all.
    Network { on_network: Option<bool> },
    /// The sample board's or the example data's: built locally, never synced.
    Local,
}

/// One board's index as the views read it.
#[derive(Clone, PartialEq, Debug)]
pub struct BoardIndex {
    pub owner: VerifyingKey,
    pub state: IndexState,
    pub view: AuthorityView,
    pub source: Source,
}

impl BoardIndex {
    pub fn new(owner: VerifyingKey, state: IndexState, source: Source) -> Self {
        let view = state.materialize(&owner);
        BoardIndex {
            owner,
            state,
            view,
            source,
        }
    }

    /// The signer of a held record.
    pub fn signer_of(&self, id: &freetalk_index_core::RecordId) -> Option<VerifyingKey> {
        self.state.records().get(id).map(|r| r.signer.0)
    }
}

thread_local! {
    /// The last moderation view per board, keyed by a hash of the index's
    /// records and the room's posts: `board_view` runs on every render.
    static MODERATION: std::cell::RefCell<
        HashMap<VerifyingKey, (u64, Arc<freetalk_index_core::ModerationView>)>,
    > = std::cell::RefCell::new(HashMap::new());
}

/// What `ix`'s moderation records do to `posts` (phase 2), memoized per
/// board: a pure function of the record set and the posts.
pub fn moderation_for(
    ix: &BoardIndex,
    posts: &freetalk_index_core::BoardPosts,
) -> Arc<freetalk_index_core::ModerationView> {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    ix.state.len().hash(&mut h);
    for id in ix.state.records().keys() {
        id.0.hash(&mut h);
    }
    posts.hash(&mut h);
    let key = h.finish();
    if let Some(v) = MODERATION.with(|m| {
        m.borrow()
            .get(&ix.owner)
            .filter(|(k, _)| *k == key)
            .map(|(_, v)| v.clone())
    }) {
        return v;
    }
    let v = Arc::new(ix.state.moderate(&ix.owner, posts));
    MODERATION.with(|m| m.borrow_mut().insert(ix.owner, (key, v.clone())));
    v
}

/// The synced boards' indexes, as last published by [`sync`]. Written only
/// from `defer`.
pub static BOARD_INDEXES: GlobalSignal<HashMap<VerifyingKey, Arc<BoardIndex>>> =
    Global::new(HashMap::new);

/// How a synced board's index stands with the node, for the board sync
/// chip and the feedback layer (`forum::feedback`).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct IndexSync {
    /// The current key answered a GET (found or not found)
    pub answered: bool,
    /// The network holds the index (`None` until answered)
    pub on_network: Option<bool>,
    /// A SubscribeResponse confirmed the subscription
    pub subscribed: bool,
    /// Records this client holds that the network has not shown back yet,
    /// plus edits queued for writing
    pub unconfirmed: usize,
    /// Pushes the network has not confirmed in a row
    pub push_failures: u32,
    /// Queued edits dropped because this client may not write them
    pub refused: u32,
    /// The writer stopped for this session (`sync::Tracked`)
    pub writer_stopped: bool,
}

/// The synced boards' index sync status, as last published by [`sync`].
/// Written only from `defer`.
pub static INDEX_SYNC: GlobalSignal<HashMap<VerifyingKey, IndexSync>> = Global::new(HashMap::new);

/// Local indexes (sample board, example data). Set before the board enters
/// `ROOMS`; changed after only by [`edit_local`], which bumps
/// [`LOCAL_REVISION`] for the views.
static LOCAL: Mutex<Vec<Arc<BoardIndex>>> = Mutex::new(Vec::new());

/// Registers a local, never-synced index for `owner`'s board.
pub fn set_local(owner: VerifyingKey, state: IndexState) {
    let ix = Arc::new(BoardIndex::new(owner, state, Source::Local));
    crate::category_rooms::note_index(&owner, &ix.view);
    let mut local = LOCAL.lock().unwrap_or_else(|e| e.into_inner());
    local.retain(|i| i.owner != owner);
    local.push(ix);
}

/// Bumped when a local index changes ([`edit_local`]), so the views that
/// read it through [`index_for`] render again. Written only from `defer`.
pub static LOCAL_REVISION: GlobalSignal<u64> = Global::new(|| 0);

/// Signs `body` with `sk` onto `owner`'s local index (the example boards'
/// category editor: never synced). `false` when there is no local index, the
/// record cannot be signed, or the index did not keep it.
pub fn edit_local(
    owner: &VerifyingKey,
    body: freetalk_index_core::IndexBody,
    sk: &ed25519_dalek::SigningKey,
) -> bool {
    let Some(ix) = local_index(owner) else {
        return false;
    };
    let mut state = ix.state.clone();
    // Folds first past 64 heads, pages for a large close (leftovers).
    if !matches!(state.write(owner, body, sk), Ok((_, true))) {
        return false;
    }
    set_local(*owner, state);
    crate::util::defer(|| *LOCAL_REVISION.write() += 1);
    true
}

/// [`edit_local`], returning the new record's id (phase 5: a restricted
/// category's records name the groups written just before).
pub fn edit_local_id(
    owner: &VerifyingKey,
    body: freetalk_index_core::IndexBody,
    sk: &ed25519_dalek::SigningKey,
) -> Option<freetalk_index_core::RecordId> {
    let ix = local_index(owner)?;
    let id = ix
        .state
        .sign_next(owner, body.clone(), sk)
        .ok()?
        .last()?
        .id();
    edit_local(owner, body, sk).then_some(id)
}

/// Signs `body` onto `owner`'s index now, local or synced, and returns its
/// id. Refused before a synced index has answered, or when the index does
/// not keep the record.
pub fn write_now(
    owner: &VerifyingKey,
    body: freetalk_index_core::IndexBody,
    sk: &ed25519_dalek::SigningKey,
) -> Result<freetalk_index_core::RecordId, String> {
    if local_index(owner).is_some() {
        return edit_local_id(owner, body, sk)
            .ok_or_else(|| "The board index did not keep the record.".into());
    }
    sync::write_now(owner, body, sk)
}

/// The local index of `owner`'s board, if it has one.
pub fn local_index(owner: &VerifyingKey) -> Option<Arc<BoardIndex>> {
    LOCAL
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find(|i| i.owner == *owner)
        .cloned()
}

/// `owner`'s board index for a render: the local one, else the synced one.
/// A contended read nudges a re-render (dioxus-signal-safety.md) and reads
/// as no index this time.
pub fn index_for(owner: &VerifyingKey) -> Option<Arc<BoardIndex>> {
    // Subscribes the caller to local edits.
    if LOCAL_REVISION.try_read().is_err() {
        crate::util::signal_guard::schedule_nudge();
    }
    if let Some(ix) = local_index(owner) {
        return Some(ix);
    }
    match BOARD_INDEXES.try_read() {
        Ok(map) => map.get(owner).cloned(),
        Err(_) => {
            crate::util::signal_guard::schedule_nudge();
            None
        }
    }
}

/// What [`writer`] needs from a board's room: River's deputies (by key) and
/// the categories the owner or a deputy posted, with River edits applied.
#[cfg_attr(feature = "no-sync", allow(dead_code))]
pub fn room_facts(room: &RoomData) -> RoomFacts {
    freetalk_client::writer::room_facts(&room.owner_vk, &room.room_state, room.is_private())
}

/// Whether `vk` is one of River's deputies of the board owner (an admin).
#[cfg_attr(feature = "no-sync", allow(dead_code))]
pub fn room_facts_deputy(room: &RoomData, vk: &VerifyingKey) -> bool {
    let owner_id = MemberId::from(&room.owner_vk);
    room.room_state
        .member_info
        .deputies_of(owner_id)
        .contains(&MemberId::from(vk))
}

/// Whether `id` is a board index (current or legacy key) or, from phase 6,
/// an archive this client syncs (`crate::archive`).
pub fn claims(id: &freenet_stdlib::prelude::ContractInstanceId) -> bool {
    sync::claims(id) || crate::archive::sync::claims(id) || crate::files::sync::claims(id)
}

/// Route a GET response. `true` if it was a board index's or an archive's.
pub fn deliver_state(id: &freenet_stdlib::prelude::ContractInstanceId, bytes: &[u8]) -> bool {
    sync::deliver(id, sync::Answer::State(bytes))
        || crate::archive::sync::deliver(id, crate::archive::sync::Answer::State(bytes))
        || crate::files::sync::deliver(id, crate::files::sync::Answer::State(bytes))
}

/// Route a `NotFound`. `true` if it was a board index's or an archive's.
pub fn deliver_not_found(id: &freenet_stdlib::prelude::ContractInstanceId) -> bool {
    sync::deliver(id, sync::Answer::NotFound)
        || crate::archive::sync::deliver(id, crate::archive::sync::Answer::NotFound)
        || crate::files::sync::deliver(id, crate::files::sync::Answer::NotFound)
}

/// Route an error the node sent. `true` if it named a board index's or an
/// archive's contract as missing, which counts as its `NotFound`.
pub fn deliver_error(error_text: &str) -> bool {
    sync::deliver_error(error_text)
        || crate::archive::sync::deliver_error(error_text)
        || crate::files::sync::deliver_error(error_text)
}

/// Route an update notification. `true` if it was a board index's or an
/// archive's.
pub fn deliver_update(
    id: &freenet_stdlib::prelude::ContractInstanceId,
    update: &freenet_stdlib::prelude::UpdateData,
) -> bool {
    use crate::archive::sync::Answer as A;
    use crate::files::sync::Answer as F;
    use freenet_stdlib::prelude::UpdateData;
    match update {
        UpdateData::State(s) => {
            sync::deliver(id, sync::Answer::State(s.as_ref()))
                || crate::archive::sync::deliver(id, A::State(s.as_ref()))
                || crate::files::sync::deliver(id, F::State(s.as_ref()))
        }
        UpdateData::Delta(d) => {
            sync::deliver(id, sync::Answer::Delta(d.as_ref()))
                || crate::archive::sync::deliver(id, A::Delta(d.as_ref()))
                || crate::files::sync::deliver(id, F::Delta(d.as_ref()))
        }
        UpdateData::StateAndDelta { state, .. } => {
            sync::deliver(id, sync::Answer::State(state.as_ref()))
                || crate::archive::sync::deliver(id, A::State(state.as_ref()))
                || crate::files::sync::deliver(id, F::State(state.as_ref()))
        }
        _ => claims(id),
    }
}

/// Route a `PutResponse`. `true` if it was a board index's or an archive's.
pub fn deliver_put(id: &freenet_stdlib::prelude::ContractInstanceId) -> bool {
    sync::deliver(id, sync::Answer::Put)
        || crate::archive::sync::deliver(id, crate::archive::sync::Answer::Put)
        || crate::files::sync::deliver(id, crate::files::sync::Answer::Put)
}

/// Route a `SubscribeResponse`. `true` if it was a board index's or an
/// archive's (River then neither re-PUTs nor GETs it as a room).
pub fn deliver_subscribed(
    id: &freenet_stdlib::prelude::ContractInstanceId,
    subscribed: bool,
) -> bool {
    sync::deliver(id, sync::Answer::Subscribed(subscribed))
        || crate::archive::sync::deliver(id, crate::archive::sync::Answer::Subscribed(subscribed))
}

#[cfg(all(test, debug_assertions))]
mod tests {
    use super::*;

    #[test]
    fn room_facts_read_deputies_and_authorized_categories() {
        let (room, ex) = crate::sample_board::build_sample_board_and_index();
        let facts = room_facts(&room);
        assert_eq!(facts.owner, room.owner_vk);
        assert_eq!(facts.deputies, [Key(ex.admin.verifying_key())].into());
        assert!(!facts.private);
        let general = facts
            .categories
            .iter()
            .find(|c| c.id == ex.general)
            .unwrap();
        assert_eq!(general.original.name, "General");
        assert_eq!(general.current.name, "General discussion");
        // Announcements, General, Help, Build problems, Long threads,
        // Introductions (phase 3), Staff room and Vault (phase 5).
        assert_eq!(facts.categories.len(), 8);
        assert!(room_facts_deputy(&room, &ex.admin.verifying_key()));
        assert!(!room_facts_deputy(&room, &ex.revoked_admin.verifying_key()));
    }

    /// The example index's layout reaches the board: two groups in order
    /// (Archive empty), News then General chat in Community, Orphaned (its
    /// parent never existed) at the top level in no group, three levels
    /// under General chat, and a group is never a category.
    #[test]
    fn the_sample_board_shows_the_index_layout() {
        let (room, ex) = crate::sample_board::build_sample_board_and_index();
        let ix = BoardIndex::new(room.owner_vk, ex.state.clone(), Source::Local);
        // board_view reads the avatar salt signal: it needs a runtime.
        let dom = VirtualDom::new(|| rsx! {});
        let b = dom.in_scope(ScopeId::ROOT, || {
            crate::components::forum::board_view(&room, Some(&ix))
        });
        let names: Vec<&str> = b.groups.iter().map(|g| g.name.as_str()).collect();
        assert_eq!(names, ["Community", "Archive"]);
        assert!(
            b.find(&ex.community_group).is_none(),
            "a group is no category"
        );
        let grouped = b.grouped_top_level();
        let titles = |v: &[crate::components::forum::ForumMessage]| {
            v.iter().map(|m| m.title.clone()).collect::<Vec<_>>()
        };
        assert_eq!(titles(&grouped[0].1), ["News", "General chat"]);
        assert!(grouped[1].1.is_empty());
        assert!(grouped[2].0.is_none());
        assert!(titles(&grouped[2].1).contains(&"Orphaned".to_string()));
        let path: Vec<String> = b
            .category_path(&ex.retro)
            .iter()
            .map(|c| c.title.clone())
            .collect();
        assert_eq!(path, ["General chat", "Off-topic", "Retro computing"]);
    }

    /// The sample board's moderation (phase 2) reaches the forum: every
    /// action shows, and the ignored records change nothing.
    #[test]
    fn the_sample_board_shows_its_moderation() {
        let (room, ex) = crate::sample_board::build_sample_board_and_index();
        let ix = BoardIndex::new(room.owner_vk, ex.state.clone(), Source::Local);
        let dom = VirtualDom::new(|| rsx! {});
        let b = dom.in_scope(ScopeId::ROOT, || {
            crate::components::forum::board_view(&room, Some(&ix))
        });
        let by_title = |t: &str| b.messages.iter().find(|m| m.title == t).cloned();
        let thread = |t: &str| by_title(t).unwrap_or_else(|| panic!("{t} shows"));
        let pinned = thread("Board rules (pinned)");
        assert!(b.is_pinned(&pinned.id));
        assert_eq!(
            b.posts_in(pinned.parent.as_ref())[0].id,
            pinned.id,
            "a pinned thread heads its list"
        );
        let announced = thread("Read me first (announced)");
        assert_eq!(b.announcements(), vec![announced]);
        let closed = thread("Release schedule (closed)");
        assert!(b.is_closed(&closed.id));
        assert_eq!(b.replies_to(&closed.id).len(), 1, "the counted reply");
        assert_eq!(b.moderation.late_replies.get(&closed.id), Some(&1));
        assert!(!b.messages.iter().any(|m| m.text.starts_with("Backdated")));
        assert!(!b.is_closed(&thread("Feedback wanted (reopened)").id));
        let moving = thread("Moving day");
        assert!(
            moving.parent.is_some(),
            "filed by one of the concurrent moves"
        );
        assert!(by_title("Duplicate: how do I build it?").is_some_and(|m| {
            b.find(m.parent.as_ref().unwrap())
                .is_some_and(|t| t.title == "Build tips (merged)")
        }));
        let split = thread("A tangent (split off)");
        assert!(b
            .find(split.parent.as_ref().unwrap())
            .is_some_and(|c| c.is_category()));
        thread("Reported, then restored");
        assert!(by_title("Trashed thread").is_none());
        assert!(b
            .moderation
            .removed
            .iter()
            .any(|r| r.trashed && r.message.title == "Trashed thread"));
        thread("Still here (ignored records)");
        thread("Outside the helpers' category");
        assert_eq!(b.notices_in(None).len(), 1, "the purged spam's notice");
        let v = b.moderation.view.as_ref().unwrap();
        let ignored = v.verdicts.values().filter(|r| r.is_err()).count();
        // Phase 2's four, phase 3's unauthorized approval, and the
        // leftovers' burst past its signer's bound (six).
        let capped = v
            .verdicts
            .values()
            .filter(|r| **r == Err(freetalk_index_core::Reason::SignerCap))
            .count();
        assert_eq!(capped, 6);
        assert_eq!(ignored, 5 + 6);
        // The big thread is closed with every reply, on pages.
        let big = by_title("Megathread (closed with 1,100+ replies)").expect("the big thread");
        assert_eq!(v.closed[&big.id].1.len(), 1112);
    }

    /// Phase 3 on the sample board, as its owner (a moderator) sees it.
    #[test]
    fn the_sample_board_shows_phase3() {
        let (room, ex) = crate::sample_board::build_sample_board_and_index();
        let ix = BoardIndex::new(room.owner_vk, ex.state.clone(), Source::Local);
        let dom = VirtualDom::new(|| rsx! {});
        let b = dom.in_scope(ScopeId::ROOT, || {
            crate::components::forum::board_view(&room, Some(&ix))
        });
        let q = &b.queue;
        assert!(q.is_moderator);
        assert!(q.report_epoch.is_some(), "a member can report");
        let shown = |t: &str| b.messages.iter().any(|m| m.title == t);
        // Approval: the approved thread shows, the others wait in the queue.
        assert!(shown("Hello, I build things (approved)"));
        assert!(!shown("Hi, I'm new (waiting for approval)"));
        assert!(!shown("Cheap tokens here (rejected)"));
        assert_eq!(q.pending.len(), 1);
        assert_eq!(q.pending[0].title, "Hi, I'm new (waiting for approval)");
        assert_eq!(q.rejected.len(), 1);
        assert!(q.own.is_empty(), "none of them is yours");
        // Reports: three open with this key, one sealed to an ignored epoch.
        assert_eq!(q.reports.len(), 4);
        let opened: Vec<_> = q.reports.iter().filter_map(|r| r.body.as_ref()).collect();
        assert_eq!(opened.len(), 3, "{:?}", q.reports);
        assert!(opened
            .iter()
            .any(|r| r.text.starts_with("Sealed to the old key")));
        let resolved: Vec<_> = q.reports.iter().filter(|r| !r.is_open()).collect();
        assert_eq!(resolved.len(), 1);
        assert_eq!(
            resolved[0].resolution.as_ref().unwrap().action,
            freetalk_index_core::ReportAction::Banned
        );
        assert_eq!(q.open_reports(), 3);
        // The helper, removed from the moderators, opens the old report only.
        let hers = freetalk_index_core::seal::Keyring::open(&ex.state, &ix.view, &ex.helper);
        let records = crate::components::forum::room_records::collect(&room);
        let readable = records
            .reports
            .iter()
            .filter(|r| {
                hers.get(&r.content.epoch)
                    .and_then(|k| r.content.open(k))
                    .is_some()
            })
            .count();
        assert_eq!(readable, 1, "only the one sealed before her removal");
        // A warning, and two suspensions: one due for lift, one not.
        assert_eq!(q.warnings.len(), 1);
        assert_eq!(q.warnings[0].member_name, "Dave Newcomer");
        assert_eq!(q.suspensions.len(), 2);
        let now = chrono::Utc::now().timestamp() as u64;
        assert_eq!(q.suspensions.iter().filter(|s| s.due(now)).count(), 1);
        assert!(q.suspensions.iter().all(|s| s.banned));
        // The thread author hid one reply; Dave's hide of Bob's is ignored.
        let ama = b
            .messages
            .iter()
            .find(|m| m.title == "Ask me anything (author-moderated)")
            .unwrap();
        assert!(q.author_moderated.contains(&ama.id));
        assert_eq!(q.author_hidden[&ama.id].len(), 1);
        assert!(q.author_hidden[&ama.id][0]
            .text
            .starts_with("Off-topic rant"));
        assert_eq!(b.replies_to(&ama.id).len(), 1, "Bob's reply stays");
        // River's views skip the records.
        assert!(room.room_state.recent_messages.messages.iter().any(|m| {
            crate::components::forum::room_records::is_freetalk_record(&m.message.content)
        }));
    }

    /// A member who is not a moderator sees none of the reports, and their
    /// own threads in a moderated category with their state.
    #[test]
    fn a_member_sees_their_own_pending_thread_and_no_reports() {
        let (mut room, ex) = crate::sample_board::build_sample_board_and_index();
        let ix = BoardIndex::new(room.owner_vk, ex.state.clone(), Source::Local);
        // Look through Carol's eyes (she wrote the approved thread).
        room.self_sk = Some(ex.helper.clone());
        room.self_vk = Some(ex.helper.verifying_key());
        let dom = VirtualDom::new(|| rsx! {});
        let b = dom.in_scope(ScopeId::ROOT, || {
            crate::components::forum::board_view(&room, Some(&ix))
        });
        assert!(!b.queue.is_moderator);
        assert!(b.queue.reports.is_empty() && b.queue.pending.is_empty());
        assert!(b
            .messages
            .iter()
            .any(|m| m.title == "Hello, I build things (approved)"));
    }

    /// Phase 5 on the sample board, as its owner sees it: the Staff room's
    /// posts from its own room (the repost credits Carol), the moved
    /// original hidden, the empty Vault, and the sync's pending changes.
    #[test]
    fn the_sample_board_shows_its_restricted_categories() {
        use crate::category_rooms::example::{MOVED_TITLE, STAFF_ROOM, VAULT};
        use crate::category_rooms::reconcile::{plan, SyncAction};
        use crate::category_rooms::Restricted;
        let (room, ex, rooms) = crate::sample_board::build_sample_board_full();
        let ix = BoardIndex::new(room.owner_vk, ex.state.clone(), Source::Local);
        let extra: Vec<&RoomData> = rooms.iter().collect();
        let dom = VirtualDom::new(|| rsx! {});
        let b = dom.in_scope(ScopeId::ROOT, || {
            crate::components::forum::board_view_merged(&room, Some(&ix), &extra)
        });
        let cat = |name: &str| {
            b.messages
                .iter()
                .find(|m| m.is_category() && m.title == name)
                .unwrap_or_else(|| panic!("{name}"))
                .id
                .clone()
        };
        let (staff, vault) = (cat(STAFF_ROOM), cat(VAULT));
        assert_eq!(b.restricted.get(&staff), Some(&Restricted::Readable));
        assert_eq!(b.restricted.get(&vault), Some(&Restricted::Readable));
        let titles: Vec<String> = b
            .posts_in(Some(&staff))
            .iter()
            .map(|m| m.title.clone())
            .collect();
        for t in ["Staff meeting notes", "Moderation rota", MOVED_TITLE] {
            assert!(titles.contains(&t.to_string()), "{t} in {titles:?}");
        }
        assert!(b.posts_in(Some(&vault)).is_empty());
        let notes = b
            .messages
            .iter()
            .find(|m| m.title == "Staff meeting notes")
            .unwrap();
        assert!(notes.is_self, "the derived room owner posts as you");
        assert_eq!(notes.author_name, "Sample Owner");
        assert_eq!(b.replies_to(&notes.id).len(), 1);
        assert_eq!(b.replies_to(&notes.id)[0].author_name, "Bob Builder");
        assert_eq!(b.room_for(Some(&notes.id)), rooms[0].owner_vk);
        assert_eq!(b.room_for(Some(&staff)), rooms[0].owner_vk);
        assert_eq!(b.room_for(None), room.owner_vk);
        let repost = b.messages.iter().find(|m| m.title == MOVED_TITLE).unwrap();
        let r = &b.reposts[&repost.id];
        assert_eq!(r.author_name, "Carol Writer");
        assert_eq!(repost.author_name, "Alice Admin", "signed by the moderator");
        assert_eq!(repost.parent.as_ref(), Some(&staff));
        assert!(
            b.moderation
                .removed
                .iter()
                .any(|x| x.message.id == r.original),
            "the original is hidden"
        );
        // Leftovers: the Staff room's own FreeTalk records are read with
        // the board's: Carol hid Bob's off-topic reply in her thread, and
        // her report about it opens for the owner, a moderator.
        let rota = b
            .messages
            .iter()
            .find(|m| m.title == "Moderation rota")
            .unwrap();
        assert!(b.replies_to(&rota.id).is_empty(), "hidden by its author");
        assert_eq!(b.queue.author_hidden.get(&rota.id).map(Vec::len), Some(1));
        let report = b
            .queue
            .reports
            .iter()
            .find(|r| {
                r.body
                    .as_ref()
                    .is_some_and(|x| x.text == crate::category_rooms::example::STAFF_REPORT)
            })
            .expect("the Staff room's report opens for the owner");
        assert_eq!(report.author_name, "Carol Writer");
        assert!(report.is_open());
        // The ignored record by the admin.
        assert!(ix.view.ignored.contains_key(&ex_ignored(&ix)));
        // The sync: Dave waits for removal; the Vault would invite Alice.
        let bans = crate::category_rooms::reconcile::board_bans(&room);
        let staff_room = &rooms[0];
        let p = plan(
            &ix.view,
            &staff,
            &staff_room.owner_vk,
            &staff_room.room_state,
            &bans,
        );
        assert_eq!(p.actions.len(), 1, "{:?}", p.actions);
        assert!(matches!(p.actions[0], SyncAction::Remove(_)));
        let banned: Vec<_> = staff_room
            .room_state
            .bans
            .0
            .iter()
            .map(|b| b.ban.banned_user)
            .collect();
        assert_eq!(banned.len(), bans.len(), "the board's bans were copied");
        let v = &rooms[1];
        let p = plan(&ix.view, &vault, &v.owner_vk, &v.room_state, &bans);
        let invites: Vec<_> = p
            .actions
            .iter()
            .filter(|a| matches!(a, SyncAction::Invite(_)))
            .collect();
        assert_eq!(
            invites,
            vec![&SyncAction::Invite(ex_admin(&ix))],
            "only the admin"
        );
        assert!(p
            .actions
            .iter()
            .any(|a| matches!(a, SyncAction::CopyBan(_))));
        // Through Dave's eyes: removed, still in the room until the sync.
        let mut daves = room.clone();
        let dave = staff_room
            .room_state
            .members
            .members
            .iter()
            .map(|m| m.member.member_vk)
            .find(|vk| matches!(&plan(&ix.view, &staff, &staff_room.owner_vk, &staff_room.room_state, &bans).actions[0], SyncAction::Remove(k) if k.0 == *vk))
            .unwrap();
        daves.self_sk = None;
        daves.self_vk = Some(dave);
        let mut his = staff_room.clone();
        his.self_sk = None;
        his.self_vk = Some(dave);
        let b = dom.in_scope(ScopeId::ROOT, || {
            crate::components::forum::board_view_merged(&daves, Some(&ix), &[&his])
        });
        assert_eq!(
            b.restricted.get(&staff),
            Some(&Restricted::RemovedPendingSync)
        );
        assert_eq!(b.restricted.get(&vault), Some(&Restricted::NotMember));
        assert!(b.restricted_block(Some(&vault)).is_some());
    }

    /// Leftovers: the board list's badge counts the board's room and the
    /// category rooms this client holds, and counts reports only for the
    /// board's moderators; a restricted category's room follows its
    /// board's notification mode.
    #[test]
    fn the_board_badge_merges_category_rooms_and_skips_reports_for_members() {
        let dom = VirtualDom::new(|| rsx! {});
        dom.in_scope(ScopeId::ROOT, || {
            use crate::components::forum::board_list::board_unread;
            use crate::components::forum::room_records::{is_freetalk_record, CONTENT_TYPE_REPORT};
            use crate::room_data::{NotificationMode, Rooms};
            let (room, ex, crooms) = crate::sample_board::build_sample_board_full();
            set_local(room.owner_vk, ex.state.clone());
            let mut rooms = Rooms {
                map: Default::default(),
                current_room_key: None,
                removed_rooms: Default::default(),
                notification_modes: Default::default(),
                migrated_rooms: Vec::new(),
                room_order: Vec::new(),
            };
            rooms.map.insert(room.owner_vk, room.clone());
            for r in &crooms {
                rooms.map.insert(r.owner_vk, r.clone());
            }
            let staff = &crooms[0];
            let unread = |r: &RoomData, reports: bool| {
                crate::components::app::document_title::unread_candidate_messages(r)
                    .filter(|m| {
                        let ty = m.message.content.content_type();
                        !is_freetalk_record(&m.message.content)
                            || ty == crate::components::forum::polls::CONTENT_TYPE_POLL
                            || ty == crate::components::forum::repost::CONTENT_TYPE_REPOST
                            || (reports && ty == CONTENT_TYPE_REPORT)
                    })
                    .count()
            };
            let owner_count = board_unread(&rooms, &room, NotificationMode::All);
            assert!(unread(staff, true) > 0, "the Staff room has unread posts");
            assert_eq!(
                owner_count,
                unread(&room, true) + unread(staff, true),
                "the owner (a moderator) counts both rooms and the reports"
            );
            // A member who moderates nothing: no reports.
            let view = ex.state.materialize(&room.owner_vk);
            let member = room
                .room_state
                .members
                .members
                .iter()
                .map(|m| m.member.member_vk)
                .find(|vk| !view.is_moderator(&freetalk_index_core::Key(*vk)))
                .expect("a member who moderates nothing");
            let mut theirs = room.clone();
            theirs.self_sk = None;
            theirs.self_vk = Some(member);
            assert_eq!(
                board_unread(&rooms, &theirs, NotificationMode::All),
                unread(&theirs, false) + unread(staff, false)
            );
            assert!(
                unread(&theirs, true) > unread(&theirs, false),
                "reports exist"
            );
            assert_eq!(board_unread(&rooms, &room, NotificationMode::Muted), 0);
            // The Staff room follows the board's mode.
            rooms
                .notification_modes
                .insert(room.owner_vk, NotificationMode::Muted);
            assert_eq!(
                rooms.notification_mode(&staff.owner_vk),
                NotificationMode::Muted
            );
        });
    }

    fn ex_ignored(ix: &BoardIndex) -> freetalk_index_core::RecordId {
        ix.state
            .records()
            .iter()
            .find(|(_, r)| {
                matches!(r.body, freetalk_index_core::IndexBody::CategoryRoom { .. })
                    && r.signer.0 != ix.owner
            })
            .map(|(id, _)| *id)
            .expect("the ignored CategoryRoom")
    }

    fn ex_admin(ix: &BoardIndex) -> Key {
        *ix.view.admins.iter().next().expect("an admin")
    }

    #[test]
    fn the_owner_mirrors_the_sample_board_once_and_keeps_index_edits() {
        let (room, ex) = crate::sample_board::build_sample_board_and_index();
        let facts = room_facts(&room);
        let mut state = ex.state.clone();
        let (written, stop) = writer::write_all(&facts, &ex.owner, &mut state);
        assert_eq!(stop, None);
        // Help, Build problems, Long threads, Staff room and Vault are not
        // in the index yet;
        // General and Announcements are, with index edits that the room must
        // not revert; Alice is already an admin.
        assert_eq!(written.len(), 5, "{written:?}");
        let view = state.materialize(&room.owner_vk);
        assert_eq!(
            view.categories[&ex.general].content.as_ref().unwrap().name,
            "General chat"
        );
        assert_eq!(
            view.categories[&ex.announcements]
                .content
                .as_ref()
                .unwrap()
                .name,
            "News"
        );
        assert!(writer::write_all(&facts, &ex.owner, &mut state)
            .0
            .is_empty());
        // Alice (an admin) has nothing left to write either.
        let mut again = state.clone();
        assert!(writer::write_all(&facts, &ex.admin, &mut again)
            .0
            .is_empty());
        assert_eq!(again, state);
    }
}
