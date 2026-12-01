//! Syncing board indexes with the network.
//!
//! One [`Tracked`] per board in `ROOMS` (local-only boards and boards with a
//! local index excluded). A timer ([`start`]) calls [`tick`] every
//! [`TICK_MS`]; answers arrive through [`deliver`]. The logic is a plain
//! state machine over a [`Net`] effect trait, so it is tested natively.
//!
//! - **Read.** While connected, each board's index is GET with `subscribe`.
//!   Unanswered, the GET is resent after [`REQUEST_RETRY_MS`]. Once the
//!   index exists, an explicit Subscribe follows until a `SubscribeResponse`
//!   confirms it: a node may answer a subscribing GET without subscribing
//!   (`freenet local` 0.2.168 does), and then no update ever arrives. A
//!   reconnect asks again (subscriptions die with the socket). States and deltas merge
//!   into the held state (set union, signatures checked by
//!   `freetalk-index-core`), and into `remote`, the union of everything the
//!   network has shown this client.
//! - **NotFound.** Earlier generations' keys
//!   (`freetalk/index_contracts.toml`) are asked once; what they hold merges
//!   in and is pushed to the current key, which any client may do (every
//!   record is self-authorizing).
//! - **Write.** Only once the index has answered (so this client knows what
//!   the network holds and writes nothing already there), the owner's or an
//!   admin's client runs [`super::writer`] and the UI's queued edits.
//! - **Push (outbox).** Whatever the held state has beyond `remote` goes out
//!   as an UPDATE delta, or a PUT of the whole state when the network holds
//!   no index yet, then a GET re-reads the index after [`REFETCH_MS`]. A
//!   push the re-read does not confirm is resent with backoff
//!   ([`push_backoff_ms`]). Anti-entropy rather than a queue of requests: a
//!   lost request, an error (the node's errors carry no request id) or a
//!   reload all end in the same resend.
//!
//! Signal safety: the machine lives behind a `Mutex`, never a signal. The
//! views read snapshots in [`super::BOARD_INDEXES`], written only from
//! `defer`; `tick` reads `ROOMS` and `SYNC_STATUS` with `try_peek`.

use std::collections::BTreeMap;
use std::sync::Mutex;

use dioxus::logger::tracing::{info, warn};
use ed25519_dalek::{SigningKey, VerifyingKey};
use freenet_stdlib::prelude::{ContractInstanceId, ContractKey};
use freetalk_index_core::{IndexBody, IndexDelta, IndexRecord, IndexState, Power};

use super::writer::{self, RoomFacts, WriteStop};
use super::{BoardIndex, Source};

#[cfg_attr(feature = "no-sync", allow(dead_code))]
pub const TICK_MS: u64 = 3_000;
/// An unanswered GET is sent again after this long.
pub const REQUEST_RETRY_MS: f64 = 30_000.0;
/// After a push, the index is read again this much later to confirm it.
pub const REFETCH_MS: f64 = 8_000.0;

/// How long to wait before pushing again after `failures` unconfirmed pushes:
/// 15 s doubling to 5 min.
pub fn push_backoff_ms(failures: u32) -> f64 {
    (15_000.0 * 2f64.powi(failures.min(5) as i32)).min(300_000.0)
}

/// The network side effects, so the machine is testable natively.
pub trait Net {
    fn get(&mut self, id: ContractInstanceId, subscribe: bool);
    /// PUT `state` as `owner`'s board index (and subscribe).
    fn put(&mut self, owner: VerifyingKey, state: Vec<u8>);
    fn update(&mut self, key: ContractKey, delta: Vec<u8>);
    fn subscribe(&mut self, id: ContractInstanceId);
}

/// An answer from the node.
pub enum Answer<'a> {
    State(&'a [u8]),
    Delta(&'a [u8]),
    NotFound,
    Put,
    Subscribed(bool),
}

/// One board's index and its sync state.
pub struct Tracked {
    pub owner: VerifyingKey,
    pub key: ContractKey,
    pub legacy: Vec<ContractKey>,
    /// Everything this client holds.
    pub state: IndexState,
    /// The union of what the network has shown this client.
    pub remote: IndexState,
    /// `None` until the current key answered.
    pub on_network: Option<bool>,
    requested_at: Option<f64>,
    pub subscribed: bool,
    subscribe_sent_at: Option<f64>,
    pushed_at: Option<f64>,
    push_failures: u32,
    refetch_at: Option<f64>,
    legacy_asked: bool,
    /// Explicit writes from the UI (category edits), applied once allowed.
    queued: Vec<IndexBody>,
    /// The writer stopped for good this session (`WriteStop`).
    writer_stopped: bool,
    /// Queued edits dropped because this client may not write them.
    refused: u32,
    /// What the writer last planned against: room fingerprint and index heads.
    last_plan: Option<(u64, Vec<[u8; 32]>)>,
}

impl Tracked {
    pub fn new(owner: VerifyingKey) -> Self {
        Tracked {
            owner,
            key: super::protocol::board_index_key(&owner),
            legacy: super::protocol::legacy_board_index_keys(&owner),
            state: IndexState::default(),
            remote: IndexState::default(),
            on_network: None,
            requested_at: None,
            subscribed: false,
            subscribe_sent_at: None,
            pushed_at: None,
            push_failures: 0,
            refetch_at: None,
            legacy_asked: false,
            queued: Vec::new(),
            writer_stopped: false,
            refused: 0,
            last_plan: None,
        }
    }

    /// How this index stands with the node (`super::IndexSync`).
    pub fn sync_status(&self) -> super::IndexSync {
        let remote = self.remote.records();
        let unconfirmed = self
            .state
            .records()
            .keys()
            .filter(|id| !remote.contains_key(*id))
            .count();
        super::IndexSync {
            answered: self.on_network.is_some(),
            on_network: self.on_network,
            subscribed: self.subscribed,
            unconfirmed: unconfirmed + self.queued.len(),
            push_failures: self.push_failures,
            refused: self.refused,
            writer_stopped: self.writer_stopped,
        }
    }

    /// Push again at the next tick, whatever the backoff says (the
    /// feedback layer's Retry).
    pub fn push_now(&mut self) {
        self.pushed_at = None;
        self.push_failures = 0;
    }

    fn claims(&self, id: &ContractInstanceId) -> bool {
        self.key.id() == id || self.legacy.iter().any(|k| k.id() == id)
    }

    pub fn snapshot(&self) -> BoardIndex {
        BoardIndex::new(
            self.owner,
            self.state.clone(),
            Source::Network {
                on_network: self.on_network,
            },
        )
    }

    /// The socket closed: subscriptions are gone, ask again when connected.
    pub fn disconnected(&mut self) {
        self.requested_at = None;
        self.subscribed = false;
        self.subscribe_sent_at = None;
        self.refetch_at = None;
    }

    fn merge_state(&mut self, bytes: &[u8], from_current: bool) -> bool {
        if bytes.is_empty() {
            return false;
        }
        let net: IndexState = match ciborium::de::from_reader(bytes) {
            Ok(s) => s,
            Err(e) => {
                warn!("board index: undecodable state: {e}");
                return false;
            }
        };
        let before = self.state.len();
        if let Err(e) = self.state.merge(&self.owner, &net) {
            warn!("board index: state not merged: {e}");
            return false;
        }
        if from_current {
            let _ = self.remote.merge(&self.owner, &net);
        }
        self.state.len() != before
    }

    /// Applies an answer for `id`. Returns whether the held state changed.
    pub fn answer(&mut self, id: &ContractInstanceId, answer: Answer) -> bool {
        let current = self.key.id() == id;
        match answer {
            Answer::State(bytes) => {
                if current {
                    self.on_network = Some(true);
                }
                self.merge_state(bytes, current)
            }
            Answer::Delta(bytes) => {
                if bytes.is_empty() {
                    return false;
                }
                let Ok(delta) = ciborium::de::from_reader::<IndexDelta, _>(bytes) else {
                    warn!("board index: undecodable delta");
                    return false;
                };
                let before = self.state.len();
                if self.state.apply_delta(&self.owner, &delta).is_err() {
                    return false;
                }
                if current {
                    let _ = self.remote.apply_delta(&self.owner, &delta);
                }
                self.state.len() != before
            }
            Answer::NotFound => {
                if current && self.on_network.is_none() {
                    self.on_network = Some(false);
                }
                false
            }
            Answer::Put => {
                // Not `subscribed`: a PutResponse does not say so, and the
                // explicit Subscribe in `step` confirms it.
                if current {
                    self.on_network = Some(true);
                }
                false
            }
            Answer::Subscribed(s) => {
                if current {
                    self.subscribed = s;
                }
                false
            }
        }
    }

    /// The key of this board's index (current or legacy) that `error_text`
    /// names as a missing contract.
    fn names_missing(&self, error_text: &str) -> Option<ContractInstanceId> {
        std::iter::once(&self.key)
            .chain(self.legacy.iter())
            .map(|k| *k.id())
            .find(|id| names_missing_contract(error_text, id))
    }

    /// Applies a `missing contract` error as that key's `NotFound`. Returns
    /// whether `on_network` changed.
    fn missing_contract(&mut self, error_text: &str) -> bool {
        let Some(id) = self.names_missing(error_text) else {
            return false;
        };
        let before = self.on_network;
        self.answer(&id, Answer::NotFound);
        self.on_network != before
    }

    /// Queues an explicit write; applied by [`Tracked::step`] once allowed.
    pub fn queue(&mut self, body: IndexBody) {
        self.queued.push(body);
    }

    /// One connected tick. `writer`: this client's room facts and key when it
    /// is the board owner or a deputy, with the room's fingerprint. Returns
    /// whether the held state changed.
    pub fn step(
        &mut self,
        now: f64,
        writer: Option<(u64, &dyn Fn() -> RoomFacts, &SigningKey)>,
        net: &mut dyn Net,
    ) -> bool {
        let unanswered = self.on_network.is_none();
        if self
            .requested_at
            .is_none_or(|at| unanswered && now - at >= REQUEST_RETRY_MS)
        {
            net.get(*self.key.id(), true);
            self.requested_at = Some(now);
        }
        if self.refetch_at.is_some_and(|at| now >= at) {
            net.get(*self.key.id(), false);
            self.refetch_at = None;
        }
        if unanswered {
            return false;
        }
        if self.on_network == Some(true)
            && !self.subscribed
            && self
                .subscribe_sent_at
                .is_none_or(|at| now - at >= REQUEST_RETRY_MS)
        {
            net.subscribe(*self.key.id());
            self.subscribe_sent_at = Some(now);
        }
        if self.on_network == Some(false) && !self.legacy_asked {
            for k in &self.legacy {
                net.get(*k.id(), false);
            }
            self.legacy_asked = true;
        }

        let mut changed = false;
        if let Some((fingerprint, facts, sk)) = writer {
            changed |= self.write(fingerprint, facts, sk);
        } else {
            self.refused += self.queued.len() as u32;
            self.queued.clear();
        }

        match self.state.delta(&self.remote.summarize()) {
            Some(delta) => {
                if self
                    .pushed_at
                    .is_none_or(|at| now - at >= push_backoff_ms(self.push_failures))
                {
                    if self.on_network == Some(false) {
                        net.put(self.owner, self.state.encode());
                    } else {
                        let mut bytes = Vec::new();
                        ciborium::ser::into_writer(&delta, &mut bytes)
                            .expect("CBOR encoding into a Vec cannot fail");
                        net.update(self.key, bytes);
                    }
                    if self.pushed_at.is_some() {
                        self.push_failures += 1;
                    }
                    self.pushed_at = Some(now);
                    self.refetch_at = Some(now + REFETCH_MS);
                }
            }
            None => {
                self.pushed_at = None;
                self.push_failures = 0;
            }
        }
        changed
    }

    fn write(&mut self, fingerprint: u64, facts: &dyn Fn() -> RoomFacts, sk: &SigningKey) -> bool {
        if self.writer_stopped {
            self.refused += self.queued.len() as u32;
            self.queued.clear();
            return false;
        }
        let mut changed = false;
        let me = freetalk_index_core::Key(sk.verifying_key());
        for mut body in std::mem::take(&mut self.queued) {
            let view = self.state.materialize(&self.owner);
            // An edit without a layout keeps the category's place (phase
            // 1c); an empty layout clears it.
            if let IndexBody::Category {
                category,
                content: Some(_),
                layout: layout @ None,
                ..
            } = &mut body
            {
                *layout = view.categories.get(category).and_then(|v| v.layout.clone());
            }
            let allowed = match &body {
                IndexBody::Category {
                    category, content, ..
                } => {
                    view.has_power(&me, Power::ManageCategories, Some(category))
                        || content
                            .as_ref()
                            .and_then(|c| c.parent_category_id.as_ref())
                            .is_some_and(|p| view.has_power(&me, Power::ManageCategories, Some(p)))
                }
                body => may_queue(&view, &me, body),
            };
            let effect_present = matches!(&body, IndexBody::Category { category, content, layout, .. }
                if view.categories.get(category).map(|v| (&v.content, &v.layout)) == Some((content, layout)));
            if !allowed {
                self.refused += 1;
                continue;
            }
            if effect_present {
                continue;
            }
            // Folds first past 64 heads, pages for a large close.
            match self.state.write(&self.owner, body, sk) {
                Ok((_, kept)) => changed |= kept,
                Err(e) => warn!("board index: edit not signed: {e}"),
            }
        }
        let heads: Vec<[u8; 32]> = self.state.heads().iter().map(|h| h.0).collect();
        let plan_key = (fingerprint, heads);
        if self.last_plan.as_ref() == Some(&plan_key) {
            return changed;
        }
        let facts = facts();
        let (written, stop) = writer::write_all(&facts, sk, &mut self.state);
        if !written.is_empty() {
            info!("board index: wrote {} record(s)", written.len());
            changed = true;
        }
        if let Some(stop) = stop {
            warn!("board index: writer stopped: {stop:?}");
            if stop == WriteStop::NotKept || matches!(stop, WriteStop::Sign(_)) {
                self.writer_stopped = true;
            }
        }
        let heads: Vec<[u8; 32]> = self.state.heads().iter().map(|h| h.0).collect();
        self.last_plan = Some((fingerprint, heads));
        changed
    }
}

/// Whether `me` may write a record from this client's UI other than a
/// category (phase 2): moderation when it holds a moderation power somewhere
/// (the materializer judges the post's category at the record's position),
/// roles (groups, grants and their removals) when it is the owner or an
/// admin, or a group's owner for its members.
fn may_queue(
    view: &freetalk_index_core::AuthorityView,
    me: &freetalk_index_core::Key,
    body: &IndexBody,
) -> bool {
    let privileged = *me == view.owner || view.admins.contains(me);
    match body {
        IndexBody::Moderate { .. } => {
            privileged
                || view.grants.values().any(|g| {
                    g.powers.iter().any(|p| {
                        matches!(
                            p,
                            Power::EditPosts
                                | Power::HidePosts
                                | Power::ClosePosts
                                | Power::PinPosts
                                | Power::MovePosts
                                | Power::ManageTrash
                        )
                    }) && view.contains(&g.principal, me, &mut Default::default())
                })
        }
        IndexBody::GroupAdd { group, role, .. } | IndexBody::GroupRemove { group, role, .. } => {
            privileged
                || (*role == freetalk_index_core::GroupRole::Member
                    && view.groups.get(group).is_some_and(|g| {
                        g.owners
                            .iter()
                            .any(|o| view.contains(o, me, &mut Default::default()))
                    }))
        }
        IndexBody::GroupCreate { .. } | IndexBody::Grant { .. } | IndexBody::GrantRevoke { .. } => {
            privileged
        }
        // Phase 3: warnings and resolutions by a moderator, suspensions
        // and the moderators' key epochs by the owner or an admin.
        IndexBody::Member {
            action: freetalk_index_core::MemberAction::Warn { .. },
            ..
        }
        | IndexBody::Resolve { .. } => view.is_moderator(me),
        IndexBody::Member { .. } | IndexBody::KeyEpoch { .. } => privileged,
        // Phase 7: the owner's switch; denials by a board-wide RetireImages.
        IndexBody::FilePolicy { .. } => *me == view.owner,
        IndexBody::FileDeny { .. } => view.has_power(me, Power::RetireImages, None),
        _ => false,
    }
}

static TRACKED: Mutex<BTreeMap<[u8; 32], Tracked>> = Mutex::new(BTreeMap::new());

fn with_tracked<R>(f: impl FnOnce(&mut BTreeMap<[u8; 32], Tracked>) -> R) -> R {
    f(&mut TRACKED.lock().unwrap_or_else(|e| e.into_inner()))
}

/// Publishes `t`'s state for the views.
fn publish(t: &Tracked) {
    let snapshot = std::sync::Arc::new(t.snapshot());
    crate::category_rooms::note_index(&t.owner, &snapshot.view);
    let owner = t.owner;
    crate::util::defer(move || {
        super::BOARD_INDEXES.write().insert(owner, snapshot);
    });
    publish_status(t);
}

/// Publishes `t`'s sync status when it changed.
fn publish_status(t: &Tracked) {
    use dioxus::prelude::ReadableExt;
    let status = t.sync_status();
    let owner = t.owner;
    crate::util::defer(move || {
        if super::INDEX_SYNC.peek().get(&owner) != Some(&status) {
            super::INDEX_SYNC.write().insert(owner, status);
        }
    });
}

/// Phase 6: `owner`'s synced index as this client holds it now, read
/// outside every signal (the archivist's timer).
#[cfg_attr(feature = "no-sync", allow(dead_code))]
pub fn snapshot_of(owner: &VerifyingKey) -> Option<BoardIndex> {
    with_tracked(|m| {
        m.get(&owner.to_bytes())
            .filter(|t| t.on_network.is_some())
            .map(Tracked::snapshot)
    })
}

/// Push `owner`'s index again now (the feedback layer's Retry).
pub fn push_now(owner: &VerifyingKey) {
    with_tracked(|m| {
        if let Some(t) = m.get_mut(&owner.to_bytes()) {
            t.push_now();
            publish_status(t);
        }
    });
}

pub fn claims(id: &ContractInstanceId) -> bool {
    with_tracked(|m| m.values().any(|t| t.claims(id)))
}

/// Routes an answer to the board whose index `id` is. `false` if none.
pub fn deliver(id: &ContractInstanceId, answer: Answer) -> bool {
    with_tracked(|m| {
        let Some(t) = m.values_mut().find(|t| t.claims(id)) else {
            return false;
        };
        let before = t.on_network;
        if t.answer(id, answer) || t.on_network != before {
            publish(t);
        }
        true
    })
}

/// Whether `error_text` is the node's `missing contract: <id>` for `id`
/// (and not for a longer id that starts with it).
pub(crate) fn names_missing_contract(error_text: &str, id: &ContractInstanceId) -> bool {
    let needle = format!("missing contract: {id}");
    error_text.match_indices(&needle).any(|(at, _)| {
        !error_text[at + needle.len()..]
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric())
    })
}

/// Routes an error the node sent. A node that has never seen a contract
/// answers its GET with the error `missing contract: <id>` instead of a
/// `NotFound` (`freenet local` does), so for a board index that error is its
/// `NotFound`: without it the index never counts as answered and nothing is
/// ever written. `false` if the error names no tracked index.
pub fn deliver_error(error_text: &str) -> bool {
    if !error_text.contains("missing contract: ") {
        return false;
    }
    with_tracked(|m| {
        let Some(t) = m
            .values_mut()
            .find(|t| t.names_missing(error_text).is_some())
        else {
            return false;
        };
        if t.missing_contract(error_text) {
            publish(t);
        }
        true
    })
}

/// Queues a category edit made in this client's UI, for `owner`'s board.
/// Written once the index has answered and only if this client may
/// (`ManageCategories`); nothing for local boards.
pub fn queue_category_edit(
    owner: VerifyingKey,
    category: river_core::room_state::message::MessageId,
    content: river_core::room_state::content::CategoryContentV1,
) {
    if crate::local_only::is_local_only(&owner) || super::local_index(&owner).is_some() {
        return;
    }
    with_tracked(|m| {
        let t = m
            .entry(owner.to_bytes())
            .or_insert_with(|| Tracked::new(owner));
        t.queue(IndexBody::category(category, Some(content)));
        publish_status(t);
    });
}

/// Queues a category record written in the admin view's category editor
/// (phase 1c: parent, group, order, group headings), for `owner`'s board.
/// Like [`queue_category_edit`]: written once the index has answered and
/// only if this client holds `ManageCategories`. Local indexes take it at
/// once ([`super::edit_local`]); returns whether it was queued or applied.
pub fn queue_category_record(
    owner: VerifyingKey,
    body: IndexBody,
    sk: Option<&SigningKey>,
) -> bool {
    if super::local_index(&owner).is_some() {
        return sk.is_some_and(|sk| super::edit_local(&owner, body, sk));
    }
    if crate::local_only::is_local_only(&owner) {
        return false;
    }
    with_tracked(|m| {
        let t = m
            .entry(owner.to_bytes())
            .or_insert_with(|| Tracked::new(owner));
        t.queue(body);
        publish_status(t);
    });
    true
}

/// Signs `body` onto `owner`'s synced index now (phase 5: the groups and
/// the `CategoryRoom` record of a restricted category, which name each
/// other's ids). Only once the index has answered, and only records this
/// key may write (`may_queue`, or the owner).
pub fn write_now(
    owner: &VerifyingKey,
    body: IndexBody,
    sk: &SigningKey,
) -> Result<freetalk_index_core::RecordId, String> {
    if crate::local_only::is_local_only(owner) {
        return Err("This board is local; its index is not synced.".into());
    }
    with_tracked(|m| {
        let t = m
            .entry(owner.to_bytes())
            .or_insert_with(|| Tracked::new(*owner));
        if t.on_network.is_none() {
            return Err("The board index has not answered yet; try again in a moment.".into());
        }
        let me = freetalk_index_core::Key(sk.verifying_key());
        let view = t.state.materialize(owner);
        if me.0 != *owner && !may_queue(&view, &me, &body) {
            return Err("You may not write this to the board index.".into());
        }
        let records = t
            .state
            .sign_next(owner, body, sk)
            .map_err(|e| e.to_string())?;
        let id = records
            .last()
            .map(IndexRecord::id)
            .ok_or("nothing signed")?;
        if !t
            .state
            .apply_written(owner, &records)
            .map_err(|e| e.to_string())?
        {
            return Err("The board index did not keep the record.".into());
        }
        publish(t);
        Ok(id)
    })
}

/// A cheap fingerprint of what the writer reads from a room: message count,
/// the newest message, the owner's deputies and the member count.
#[cfg_attr(feature = "no-sync", allow(dead_code))]
fn room_fingerprint(room: &crate::room_data::RoomData) -> u64 {
    use std::hash::{Hash, Hasher};
    let state = &room.room_state;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    state.recent_messages.messages.len().hash(&mut h);
    if let Some(m) = state.recent_messages.messages.last() {
        m.id().0 .0.hash(&mut h);
    }
    let owner_id = river_core::room_state::member::MemberId::from(&room.owner_vk);
    for d in state.member_info.deputies_of(owner_id).iter() {
        d.0 .0.hash(&mut h);
    }
    state.members.members.len().hash(&mut h);
    room.is_private().hash(&mut h);
    h.finish()
}

#[cfg(not(feature = "no-sync"))]
struct LiveNet;

#[cfg(not(feature = "no-sync"))]
impl Net for LiveNet {
    fn get(&mut self, id: ContractInstanceId, subscribe: bool) {
        use crate::components::app::WEB_API;
        use freenet_stdlib::client_api::{ClientRequest, ContractRequest};
        crate::util::safe_spawn_local(async move {
            let request = ClientRequest::ContractOp(ContractRequest::Get {
                key: id,
                return_contract_code: false,
                subscribe,
                blocking_subscribe: false,
            });
            if let Some(web_api) = WEB_API.write().as_mut() {
                if let Err(e) = web_api.send(request).await {
                    warn!("board index: GET failed to send: {e}");
                }
            }
        });
    }

    fn put(&mut self, owner: VerifyingKey, state: Vec<u8>) {
        use crate::components::app::WEB_API;
        use freenet_stdlib::client_api::{ClientRequest, ContractRequest};
        use freenet_stdlib::prelude::{
            ContractCode, ContractContainer, ContractWasmAPIVersion, Parameters, WrappedContract,
            WrappedState,
        };
        let params = super::protocol::board_params(&owner, super::protocol::CURRENT_PROTOCOL);
        let code = super::protocol::code_for(super::protocol::CURRENT_PROTOCOL)
            .expect("the current protocol is in PROTOCOLS");
        let contract = ContractContainer::from(ContractWasmAPIVersion::V1(WrappedContract::new(
            std::sync::Arc::new(ContractCode::from(code)),
            Parameters::from(params.encode()),
        )));
        crate::util::safe_spawn_local(async move {
            let request = ClientRequest::ContractOp(ContractRequest::Put {
                contract,
                state: WrappedState::new(state),
                related_contracts: Default::default(),
                subscribe: true,
                blocking_subscribe: false,
            });
            if let Some(web_api) = WEB_API.write().as_mut() {
                if let Err(e) = web_api.send(request).await {
                    warn!("board index: PUT failed to send: {e}");
                }
            }
        });
    }

    fn subscribe(&mut self, id: ContractInstanceId) {
        use crate::components::app::WEB_API;
        use freenet_stdlib::client_api::{ClientRequest, ContractRequest};
        crate::util::safe_spawn_local(async move {
            let request = ClientRequest::ContractOp(ContractRequest::Subscribe {
                key: id,
                summary: None,
            });
            if let Some(web_api) = WEB_API.write().as_mut() {
                if let Err(e) = web_api.send(request).await {
                    warn!("board index: SUBSCRIBE failed to send: {e}");
                }
            }
        });
    }

    fn update(&mut self, key: ContractKey, delta: Vec<u8>) {
        use crate::components::app::WEB_API;
        use freenet_stdlib::client_api::{ClientRequest, ContractRequest};
        use freenet_stdlib::prelude::UpdateData;
        crate::util::safe_spawn_local(async move {
            let request = ClientRequest::ContractOp(ContractRequest::Update {
                key,
                data: UpdateData::Delta(delta.into()),
            });
            if let Some(web_api) = WEB_API.write().as_mut() {
                if let Err(e) = web_api.send(request).await {
                    warn!("board index: UPDATE failed to send: {e}");
                }
            }
        });
    }
}

#[cfg_attr(feature = "no-sync", allow(dead_code))]
fn now_ms() -> f64 {
    crate::util::get_current_system_time()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as f64
}

/// Starts the sync timer once per page. Builds without a node (`no-sync`)
/// sync nothing.
pub fn start() {
    #[cfg(not(feature = "no-sync"))]
    {
        use std::sync::atomic::{AtomicBool, Ordering};
        static STARTED: AtomicBool = AtomicBool::new(false);
        if STARTED.swap(true, Ordering::SeqCst) {
            return;
        }
        crate::util::safe_spawn_local(async {
            loop {
                crate::util::sleep(std::time::Duration::from_millis(TICK_MS)).await;
                tick();
            }
        });
    }
}

/// One pass over every board in `ROOMS`.
#[cfg(not(feature = "no-sync"))]
fn tick() {
    use crate::components::app::freenet_api::freenet_synchronizer::SynchronizerStatus;
    use crate::components::app::{ROOMS, SYNC_STATUS};
    use dioxus::prelude::ReadableExt;

    let connected = SYNC_STATUS
        .try_peek()
        .is_ok_and(|s| matches!(*s, SynchronizerStatus::Connected));
    if !connected {
        with_tracked(|m| m.values_mut().for_each(Tracked::disconnected));
        return;
    }
    let Ok(rooms) = ROOMS.try_peek() else {
        return; // busy: the next tick tries again
    };
    let now = now_ms();
    let mut net = LiveNet;
    // Leftovers: a public board opened read-only by its link (not in
    // `ROOMS`) has its index read too, never written, so the visitor's
    // view applies its moderation and layout.
    let viewed = crate::components::forum::public_board::viewed_public_owner()
        .filter(|v| !rooms.map.contains_key(v));
    with_tracked(|m| {
        m.retain(|k, _| {
            VerifyingKey::from_bytes(k).is_ok_and(|vk| {
                viewed == Some(vk)
                    || rooms
                        .map
                        .get(&vk)
                        .is_some_and(|r| !crate::category_rooms::is_category_room(r))
            })
        });
        if let Some(v) = viewed {
            let t = m.entry(v.to_bytes()).or_insert_with(|| Tracked::new(v));
            if t.step(now, None, &mut net) {
                publish(t);
            } else {
                publish_status(t);
            }
        }
        for (owner, room) in rooms.map.iter() {
            if crate::local_only::is_local_only(owner)
                || super::local_index(owner).is_some()
                || crate::category_rooms::is_category_room(room)
            {
                continue;
            }
            let t = m
                .entry(owner.to_bytes())
                .or_insert_with(|| Tracked::new(*owner));
            let self_vk = room.self_verifying_key();
            let may_write =
                self_vk.is_some_and(|vk| vk == *owner || super::room_facts_deputy(room, &vk));
            let changed = match (may_write, room.self_sk.as_ref()) {
                (true, Some(sk)) => {
                    let facts = || super::room_facts(room);
                    t.step(now, Some((room_fingerprint(room), &facts, sk)), &mut net)
                }
                _ => t.step(now, None, &mut net),
            };
            if changed {
                publish(t);
            } else {
                publish_status(t);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use freetalk_index_core::fixtures::example_category;
    use freetalk_index_core::Key;
    use river_core::room_state::message::MessageId;

    #[derive(Default)]
    struct FakeNet {
        gets: Vec<(ContractInstanceId, bool)>,
        puts: Vec<Vec<u8>>,
        updates: Vec<Vec<u8>>,
        subscribes: Vec<ContractInstanceId>,
    }

    impl Net for FakeNet {
        fn get(&mut self, id: ContractInstanceId, subscribe: bool) {
            self.gets.push((id, subscribe));
        }
        fn put(&mut self, _owner: VerifyingKey, state: Vec<u8>) {
            self.puts.push(state);
        }
        fn update(&mut self, _key: ContractKey, delta: Vec<u8>) {
            self.updates.push(delta);
        }
        fn subscribe(&mut self, id: ContractInstanceId) {
            self.subscribes.push(id);
        }
    }

    fn sk(b: u8) -> SigningKey {
        SigningKey::from_bytes(&[b; 32])
    }

    fn facts(owner: &SigningKey) -> RoomFacts {
        let c = example_category("General", None);
        RoomFacts {
            owner: owner.verifying_key(),
            deputies: [Key(sk(2).verifying_key())].into(),
            categories: vec![freetalk_client::writer::RoomCategory {
                id: MessageId(freenet_scaffold::util::FastHash(10)),
                original: c.clone(),
                current: c,
                deleted: false,
            }],
            private: false,
        }
    }

    #[test]
    fn nothing_is_written_before_the_index_answers_then_it_is_put_once() {
        let owner = sk(1);
        let mut t = Tracked::new(owner.verifying_key());
        let mut net = FakeNet::default();
        let f = facts(&owner);
        let facts_fn = || f.clone();
        assert!(!t.step(0.0, Some((1, &facts_fn, &owner)), &mut net));
        assert_eq!(net.gets, vec![(*t.key.id(), true)], "GET with subscribe");
        assert!(t.state.is_empty(), "no write before the answer");
        // Unanswered: asked again after the retry interval only.
        t.step(1_000.0, Some((1, &facts_fn, &owner)), &mut net);
        assert_eq!(net.gets.len(), 1);
        t.step(REQUEST_RETRY_MS, Some((1, &facts_fn, &owner)), &mut net);
        assert_eq!(net.gets.len(), 2);

        // Not on the network: the owner writes and PUTs the whole state.
        let id = *t.key.id();
        t.answer(&id, Answer::NotFound);
        assert!(t.step(40_000.0, Some((1, &facts_fn, &owner)), &mut net));
        assert_eq!(
            t.state.len(),
            3,
            "admin add, category and the moderators' key epoch"
        );
        assert_eq!(net.puts.len(), 1);
        assert!(net.updates.is_empty());
        // Idempotent: the next tick writes nothing and waits for the backoff.
        assert!(!t.step(41_000.0, Some((1, &facts_fn, &owner)), &mut net));
        assert_eq!(net.puts.len(), 1);
        // The re-read confirms it: nothing more is pushed, ever.
        t.step(40_000.0 + REFETCH_MS, None, &mut net);
        assert!(
            net.gets.iter().any(|(g, sub)| *g == id && !sub),
            "re-read after a push"
        );
        let held = t.state.encode();
        t.answer(&id, Answer::State(&held));
        t.step(400_000.0, Some((1, &facts_fn, &owner)), &mut net);
        assert_eq!(net.puts.len(), 1);
        assert!(net.updates.is_empty());
    }

    #[test]
    fn a_new_record_goes_out_as_a_delta_and_is_resent_until_confirmed() {
        let owner = sk(1);
        let mut t = Tracked::new(owner.verifying_key());
        let mut net = FakeNet::default();
        let id = *t.key.id();
        t.step(0.0, None, &mut net);
        t.answer(&id, Answer::State(&[]));
        assert_eq!(t.on_network, Some(true));
        let f = facts(&owner);
        let facts_fn = || f.clone();
        t.step(1_000.0, Some((1, &facts_fn, &owner)), &mut net);
        assert_eq!(net.updates.len(), 1);
        assert!(net.puts.is_empty());
        let delta: IndexDelta = ciborium::de::from_reader(net.updates[0].as_slice()).unwrap();
        assert_eq!(delta.records.len(), 3, "with the moderators' key epoch");
        // Unconfirmed: resent after the backoff, not before.
        t.step(1_000.0 + push_backoff_ms(0) - 1.0, None, &mut net);
        assert_eq!(net.updates.len(), 1);
        t.step(1_000.0 + push_backoff_ms(0), None, &mut net);
        assert_eq!(net.updates.len(), 2);
        // The network echoes it back: done.
        t.answer(&id, Answer::Delta(&net.updates[0].clone()));
        t.step(1_000_000.0, None, &mut net);
        assert_eq!(net.updates.len(), 2);
    }

    #[test]
    fn readers_merge_what_arrives_and_a_reconnect_asks_again() {
        let ex = freetalk_index_core::fixtures::example_index();
        let mut t = Tracked::new(ex.owner.verifying_key());
        let mut net = FakeNet::default();
        let id = *t.key.id();
        t.step(0.0, None, &mut net);
        assert!(t.answer(&id, Answer::State(&ex.state.encode())));
        assert_eq!(t.state, ex.state);
        assert!(
            !t.answer(&id, Answer::State(&ex.state.encode())),
            "idempotent"
        );
        // A reader pushes nothing.
        t.step(1.0, None, &mut net);
        assert!(net.updates.is_empty() && net.puts.is_empty());
        t.disconnected();
        t.step(2.0, None, &mut net);
        assert_eq!(net.gets.iter().filter(|(g, s)| *g == id && *s).count(), 2);
        // Garbage is ignored, not fatal.
        assert!(!t.answer(&id, Answer::State(b"not cbor")));
        assert!(!t.answer(&id, Answer::Delta(b"not cbor")));
    }

    #[test]
    fn an_existing_index_is_subscribed_explicitly_until_confirmed() {
        let mut t = Tracked::new(sk(1).verifying_key());
        let mut net = FakeNet::default();
        let id = *t.key.id();
        t.step(0.0, None, &mut net);
        assert!(net.subscribes.is_empty(), "not before the index answered");
        t.answer(&id, Answer::NotFound);
        t.step(1.0, None, &mut net);
        assert!(net.subscribes.is_empty(), "nothing to subscribe to");
        t.answer(&id, Answer::Put);
        t.step(2.0, None, &mut net);
        assert_eq!(
            net.subscribes,
            vec![id],
            "a PUT is subscribed explicitly too"
        );
        // Unconfirmed: asked again after the retry interval only.
        t.step(3.0, None, &mut net);
        assert_eq!(net.subscribes.len(), 1);
        t.step(2.0 + REQUEST_RETRY_MS, None, &mut net);
        assert_eq!(net.subscribes.len(), 2);
        t.answer(&id, Answer::Subscribed(true));
        t.step(1_000_000.0, None, &mut net);
        assert_eq!(net.subscribes.len(), 2);
        // A reconnect subscribes again.
        t.disconnected();
        t.step(1_000_001.0, None, &mut net);
        assert_eq!(net.subscribes.len(), 3);
    }

    #[test]
    fn a_missing_contract_error_for_the_index_reads_as_not_found() {
        let t = Tracked::new(sk(1).verifying_key());
        let id = *t.key.id();
        let text = format!("client error: missing contract: {id}");
        assert!(names_missing_contract(&text, &id));
        assert!(!names_missing_contract(
            &format!("client error: missing contract: {id}X"),
            &id
        ));
        assert!(!names_missing_contract("missing contract parameters", &id));
        assert!(!names_missing_contract(
            &format!(
                "client error: missing contract: {}",
                *Tracked::new(sk(2).verifying_key()).key.id()
            ),
            &id
        ));
        let mut t = t;
        assert!(!t.missing_contract("client error: missing delegate abc"));
        assert!(t.missing_contract(&text));
        assert_eq!(t.on_network, Some(false));
        assert!(!t.missing_contract(&text), "already answered");
    }

    #[test]
    fn queued_roles_and_moderation_need_standing() {
        use freetalk_index_core::{ModAction, ModReason, Principal, ReasonCode};
        let owner = sk(1);
        let bob = sk(3);
        let mut t = Tracked::new(owner.verifying_key());
        let mut net = FakeNet::default();
        t.answer(&t.key.id().clone(), Answer::State(&[]));
        let f = facts(&owner);
        let facts_fn = || f.clone();
        let hide = IndexBody::Moderate {
            action: ModAction::Hide {
                post: MessageId(freenet_scaffold::util::FastHash(77)),
            },
            reason: ModReason::new(ReasonCode::Spam, ""),
        };
        let role = IndexBody::GroupCreate {
            name: "Mods".into(),
            owners: Default::default(),
            members: [Principal::Key(Key(bob.verifying_key()))].into(),
        };
        // Bob holds nothing: neither is written.
        t.queue(hide.clone());
        t.queue(role.clone());
        t.step(0.0, Some((1, &facts_fn, &bob)), &mut net);
        assert!(t.state.is_empty());
        assert_eq!(t.sync_status().refused, 2);
        // The owner may write both.
        t.queue(role);
        t.queue(hide);
        t.step(1.0, Some((1, &facts_fn, &owner)), &mut net);
        let kinds: Vec<_> = t.state.records().values().map(|r| r.body.kind()).collect();
        assert!(kinds.contains(&freetalk_index_core::Kind::Group));
        assert!(kinds.contains(&freetalk_index_core::Kind::Moderation));
    }

    #[test]
    fn queued_edits_need_the_power_and_are_written_once() {
        let owner = sk(1);
        let bob = sk(3);
        let category = MessageId(freenet_scaffold::util::FastHash(10));
        let edit = IndexBody::Category {
            category: category.clone(),
            content: Some(example_category("Renamed", None)),
            layout: None,
            sealed: None,
        };
        let mut t = Tracked::new(owner.verifying_key());
        let mut net = FakeNet::default();
        t.answer(&t.key.id().clone(), Answer::State(&[]));
        let f = facts(&owner);
        let facts_fn = || f.clone();
        // Bob (no power) queues: nothing.
        t.queue(edit.clone());
        t.step(0.0, Some((1, &facts_fn, &bob)), &mut net);
        assert!(t.state.is_empty());
        // The owner queues twice: one record.
        t.queue(edit.clone());
        t.queue(edit);
        t.step(1.0, Some((1, &facts_fn, &owner)), &mut net);
        let view = t.state.materialize(&owner.verifying_key());
        assert_eq!(
            view.categories[&category].content.as_ref().unwrap().name,
            "Renamed"
        );
        let n = t.state.len();
        t.step(2.0, Some((1, &facts_fn, &owner)), &mut net);
        assert_eq!(t.state.len(), n);

        // A layout (phase 1c), then a content-only edit: the place stays.
        let layout = freetalk_index_core::CategoryLayout {
            order: Some(3),
            ..Default::default()
        };
        t.queue(IndexBody::Category {
            category: category.clone(),
            content: Some(example_category("Renamed", None)),
            layout: Some(layout.clone()),
            sealed: None,
        });
        t.queue(IndexBody::category(
            category.clone(),
            Some(example_category("Renamed again", None)),
        ));
        t.step(3.0, Some((1, &facts_fn, &owner)), &mut net);
        let view = t.state.materialize(&owner.verifying_key());
        assert_eq!(
            view.categories[&category].content.as_ref().unwrap().name,
            "Renamed again"
        );
        assert_eq!(view.categories[&category].layout, Some(layout));
        // An empty layout clears it.
        t.queue(IndexBody::Category {
            category: category.clone(),
            content: Some(example_category("Renamed again", None)),
            layout: Some(Default::default()),
            sealed: None,
        });
        t.step(4.0, Some((1, &facts_fn, &owner)), &mut net);
        let view = t.state.materialize(&owner.verifying_key());
        assert!(view.categories[&category]
            .layout
            .as_ref()
            .is_some_and(|l| l.is_empty()));
    }
}
