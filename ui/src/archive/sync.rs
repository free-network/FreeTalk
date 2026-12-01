//! Syncing a board's archives with the network.
//!
//! One [`SlotTrack`] per archive this client wants (`super::wanted_slots`):
//! every category index of every synced board (subscribed), and the
//! segments of the categories being read, or of every category on an
//! archivist's client. A timer ([`start`]) runs [`tick`] every [`TICK_MS`];
//! answers arrive through [`deliver`]. The machine mirrors the board index's
//! (`board_index::sync`), over its own [`Net`] so it is tested natively:
//!
//! - GET (subscribing for indexes), resent while unanswered; an explicit
//!   Subscribe for an index the network holds, until confirmed;
//! - NotFound (or the node's `missing contract` error): earlier generations
//!   (`freetalk/archive_contracts.toml`) are asked once and copied forward;
//! - push: what the held state has beyond `remote` (the union of what the
//!   network showed) goes out as an UPDATE delta, or a PUT when the network
//!   holds nothing, then a re-read confirms it, with backoff.
//!
//! Signal safety: the machine lives behind a `Mutex`; views read snapshots
//! in [`super::ARCHIVES`], written only from `defer`.

use std::collections::BTreeMap;
use std::sync::Mutex;

use dioxus::logger::tracing::warn;
use ed25519_dalek::VerifyingKey;
use freenet_stdlib::prelude::{ContractInstanceId, ContractKey};
use freetalk_archive_core::archivist::Slot;
use freetalk_archive_core::{ArchiveDelta, ArchiveState, BatchId, Ignored};

use crate::board_index::sync::{push_backoff_ms, REFETCH_MS, REQUEST_RETRY_MS};

#[cfg_attr(feature = "no-sync", allow(dead_code))]
pub const TICK_MS: u64 = 3_000;

#[cfg_attr(feature = "no-sync", allow(dead_code))]
pub trait Net {
    fn get(&mut self, id: ContractInstanceId, subscribe: bool);
    fn put(&mut self, owner: VerifyingKey, slot: Slot, state: Vec<u8>);
    fn update(&mut self, key: ContractKey, delta: Vec<u8>);
    fn subscribe(&mut self, id: ContractInstanceId);
}

pub enum Answer<'a> {
    State(&'a [u8]),
    Delta(&'a [u8]),
    NotFound,
    Put,
    Subscribed(bool),
}

/// One archive and its sync state.
#[cfg_attr(feature = "no-sync", allow(dead_code))]
pub struct SlotTrack {
    pub owner: VerifyingKey,
    pub slot: Slot,
    pub key: ContractKey,
    pub legacy: Vec<ContractKey>,
    pub state: ArchiveState,
    pub remote: ArchiveState,
    pub ignored: BTreeMap<BatchId, Ignored>,
    pub on_network: Option<bool>,
    pub subscribe: bool,
    pub subscribed: bool,
    requested_at: Option<f64>,
    subscribe_sent_at: Option<f64>,
    pushed_at: Option<f64>,
    pub push_failures: u32,
    refetch_at: Option<f64>,
    legacy_asked: bool,
}

#[cfg_attr(feature = "no-sync", allow(dead_code))]
impl SlotTrack {
    pub fn new(owner: VerifyingKey, slot: Slot) -> Self {
        SlotTrack {
            owner,
            key: super::protocol::archive_key(&owner, &slot),
            legacy: super::protocol::legacy_archive_keys(&owner, &slot),
            subscribe: slot.1 == 0,
            slot,
            state: ArchiveState::default(),
            remote: ArchiveState::default(),
            ignored: BTreeMap::new(),
            on_network: None,
            subscribed: false,
            requested_at: None,
            subscribe_sent_at: None,
            pushed_at: None,
            push_failures: 0,
            refetch_at: None,
            legacy_asked: false,
        }
    }

    fn params(&self) -> freetalk_archive_core::ArchiveParamsV1 {
        super::protocol::params(&self.owner, &self.slot, super::protocol::CURRENT_PROTOCOL)
    }

    pub fn claims(&self, id: &ContractInstanceId) -> bool {
        self.key.id() == id || self.legacy.iter().any(|k| k.id() == id)
    }

    pub fn disconnected(&mut self) {
        self.requested_at = None;
        self.subscribed = false;
        self.subscribe_sent_at = None;
        self.refetch_at = None;
    }

    /// What the views show of the sync: on the network, unconfirmed
    /// batches, retries.
    pub fn status(&self) -> (Option<bool>, usize, u32) {
        (self.on_network, self.unconfirmed(), self.push_failures)
    }

    /// Records this client wrote and the network has not shown back.
    pub fn unconfirmed(&self) -> usize {
        self.state
            .batches
            .keys()
            .filter(|id| !self.remote.batches.contains_key(*id))
            .count()
    }

    /// Applies a delta written by this client (the archivist).
    pub fn write(&mut self, delta: &ArchiveDelta) -> bool {
        let p = self.params();
        let before = self.state.clone();
        match self.state.apply_delta(&p, delta) {
            Ok(ignored) => {
                self.ignored.extend(ignored);
                self.state != before
            }
            Err(e) => {
                warn!("archive: own write refused: {e}");
                false
            }
        }
    }

    /// Applies an answer. Returns whether anything a view shows changed.
    pub fn answer(&mut self, id: &ContractInstanceId, answer: Answer) -> bool {
        let current = self.key.id() == id;
        let p = self.params();
        match answer {
            Answer::State(bytes) => {
                let before = self.on_network;
                if current {
                    self.on_network = Some(true);
                }
                if bytes.is_empty() {
                    return before != self.on_network;
                }
                let Ok(net) = ciborium::de::from_reader::<ArchiveState, _>(bytes) else {
                    warn!("archive: undecodable state");
                    return false;
                };
                let old = self.state.clone();
                match self.state.merge(&p, &net) {
                    Ok(ig) => self.ignored.extend(ig),
                    Err(e) => {
                        warn!("archive: state not merged: {e}");
                        return false;
                    }
                }
                if current {
                    let _ = self.remote.merge(&p, &net);
                }
                old != self.state || before != self.on_network
            }
            Answer::Delta(bytes) => {
                let Ok(d) = ciborium::de::from_reader::<ArchiveDelta, _>(bytes) else {
                    return false;
                };
                let old = self.state.clone();
                if let Ok(ig) = self.state.apply_delta(&p, &d) {
                    self.ignored.extend(ig);
                }
                if current {
                    let _ = self.remote.apply_delta(&p, &d);
                }
                old != self.state
            }
            Answer::NotFound => {
                if current && self.on_network.is_none() {
                    self.on_network = Some(false);
                    return true;
                }
                false
            }
            Answer::Put => {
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

    /// One connected tick.
    pub fn step(&mut self, now: f64, net: &mut dyn Net) {
        let unanswered = self.on_network.is_none();
        if self
            .requested_at
            .is_none_or(|at| unanswered && now - at >= REQUEST_RETRY_MS)
        {
            net.get(*self.key.id(), self.subscribe);
            self.requested_at = Some(now);
        }
        if self.refetch_at.is_some_and(|at| now >= at) {
            net.get(*self.key.id(), false);
            self.refetch_at = None;
        }
        if unanswered {
            return;
        }
        if self.subscribe
            && self.on_network == Some(true)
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
        match self.state.delta(&self.remote.summarize()) {
            Some(delta) => {
                if self
                    .pushed_at
                    .is_none_or(|at| now - at >= push_backoff_ms(self.push_failures))
                {
                    if self.on_network == Some(false) {
                        net.put(self.owner, self.slot.clone(), self.state.encode());
                    } else {
                        net.update(self.key, freetalk_archive_core::encode(&delta));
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
    }

    fn names_missing(&self, error_text: &str) -> Option<ContractInstanceId> {
        std::iter::once(&self.key)
            .chain(self.legacy.iter())
            .map(|k| *k.id())
            .find(|id| crate::board_index::sync::names_missing_contract(error_text, id))
    }
}

type Tracked = BTreeMap<([u8; 32], Slot), SlotTrack>;

static TRACKED: Mutex<Tracked> = Mutex::new(BTreeMap::new());

pub(crate) fn with_tracked<R>(f: impl FnOnce(&mut Tracked) -> R) -> R {
    f(&mut TRACKED.lock().unwrap_or_else(|e| e.into_inner()))
}

/// Publishes `owner`'s archives for the views.
pub(crate) fn publish(m: &Tracked, owner: &VerifyingKey) {
    let slots = m
        .iter()
        .filter(|((o, _), _)| o == owner.as_bytes())
        .map(|((_, slot), t)| {
            (
                slot.clone(),
                std::sync::Arc::new(super::SlotView::new(
                    t.state.clone(),
                    t.ignored.clone(),
                    super::SlotSource::Network {
                        on_network: t.on_network,
                        unconfirmed: t.unconfirmed(),
                        push_failures: t.push_failures,
                    },
                )),
            )
        })
        .collect();
    let owner = *owner;
    crate::util::defer(move || {
        let mut map = super::ARCHIVES.write();
        let rev = map.get(&owner).map_or(0, |b| b.revision) + 1;
        map.insert(
            owner,
            std::sync::Arc::new(super::BoardArchives {
                owner,
                slots,
                revision: rev,
            }),
        );
    });
}

pub fn claims(id: &ContractInstanceId) -> bool {
    with_tracked(|m| m.values().any(|t| t.claims(id)))
}

pub fn deliver(id: &ContractInstanceId, answer: Answer) -> bool {
    with_tracked(|m| {
        let Some((k, t)) = m.iter_mut().find(|(_, t)| t.claims(id)) else {
            return false;
        };
        let owner = t.owner;
        let _ = k;
        let before = t.status();
        if t.answer(id, answer) || t.status() != before {
            publish(m, &owner);
        }
        true
    })
}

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
        let id = t.names_missing(error_text).expect("found above");
        let owner = t.owner;
        let before = t.status();
        if t.answer(&id, Answer::NotFound) || t.status() != before {
            publish(m, &owner);
        }
        true
    })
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
                    warn!("archive: GET failed to send: {e}");
                }
            }
        });
    }

    fn put(&mut self, owner: VerifyingKey, slot: Slot, state: Vec<u8>) {
        use crate::components::app::WEB_API;
        use freenet_stdlib::client_api::{ClientRequest, ContractRequest};
        use freenet_stdlib::prelude::{
            ContractCode, ContractContainer, ContractWasmAPIVersion, Parameters, WrappedContract,
            WrappedState,
        };
        let params = super::protocol::params(&owner, &slot, super::protocol::CURRENT_PROTOCOL);
        let contract = ContractContainer::from(ContractWasmAPIVersion::V1(WrappedContract::new(
            std::sync::Arc::new(ContractCode::from(super::protocol::ARCHIVE_CONTRACT_WASM)),
            Parameters::from(params.encode()),
        )));
        let subscribe = slot.1 == 0;
        crate::util::safe_spawn_local(async move {
            let request = ClientRequest::ContractOp(ContractRequest::Put {
                contract,
                state: WrappedState::new(state),
                related_contracts: Default::default(),
                subscribe,
                blocking_subscribe: false,
            });
            if let Some(web_api) = WEB_API.write().as_mut() {
                if let Err(e) = web_api.send(request).await {
                    warn!("archive: PUT failed to send: {e}");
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
                    warn!("archive: SUBSCRIBE failed to send: {e}");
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
                    warn!("archive: UPDATE failed to send: {e}");
                }
            }
        });
    }
}

#[cfg_attr(feature = "no-sync", allow(dead_code))]
pub(crate) fn now_ms() -> f64 {
    crate::util::get_current_system_time()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as f64
}

/// Starts the sync timer once per page (nothing in `no-sync` builds).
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

/// One pass: track the wanted archives, drop the rest, step each, and run
/// the archivist where this client is one.
#[cfg(not(feature = "no-sync"))]
fn tick() {
    use crate::components::app::freenet_api::freenet_synchronizer::SynchronizerStatus;
    use crate::components::app::{ROOMS, SYNC_STATUS};
    use dioxus::prelude::ReadableExt;
    let connected = SYNC_STATUS
        .try_peek()
        .is_ok_and(|s| matches!(*s, SynchronizerStatus::Connected));
    if !connected {
        with_tracked(|m| m.values_mut().for_each(SlotTrack::disconnected));
        return;
    }
    let Ok(rooms) = ROOMS.try_peek() else {
        return;
    };
    let wanted = with_tracked(|m| super::wanted_slots(&rooms, m));
    let now = now_ms();
    let mut net = LiveNet;
    let jobs = super::runner::jobs(&rooms);
    drop(rooms);
    with_tracked(|m| {
        m.retain(|k, _| wanted.contains(k));
        for k in &wanted {
            let owner = VerifyingKey::from_bytes(&k.0).expect("a tracked owner key");
            m.entry(k.clone())
                .or_insert_with(|| SlotTrack::new(owner, k.1.clone()));
        }
        // The archivist writes into the tracked states, then they push.
        let mut changed: std::collections::BTreeSet<[u8; 32]> = Default::default();
        for job in &jobs {
            if super::runner::run(job, m, false) {
                changed.insert(job.board.to_bytes());
            }
        }
        for t in m.values_mut() {
            let before = t.status();
            t.step(now, &mut net);
            if t.status() != before {
                changed.insert(t.owner.to_bytes());
            }
        }
        for o in changed {
            if let Ok(vk) = VerifyingKey::from_bytes(&o) {
                publish(m, &vk);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct FakeNet {
        gets: Vec<(ContractInstanceId, bool)>,
        puts: usize,
        updates: usize,
        subscribes: usize,
    }
    impl Net for FakeNet {
        fn get(&mut self, id: ContractInstanceId, subscribe: bool) {
            self.gets.push((id, subscribe));
        }
        fn put(&mut self, _: VerifyingKey, _: Slot, _: Vec<u8>) {
            self.puts += 1;
        }
        fn update(&mut self, _: ContractKey, _: Vec<u8>) {
            self.updates += 1;
        }
        fn subscribe(&mut self, _: ContractInstanceId) {
            self.subscribes += 1;
        }
    }

    #[test]
    fn an_index_is_read_subscribed_and_a_write_is_put_then_updated() {
        let owner = ed25519_dalek::SigningKey::from_bytes(&[1; 32]);
        let mut t = SlotTrack::new(owner.verifying_key(), (None, 0));
        let mut net = FakeNet::default();
        t.step(0.0, &mut net);
        assert_eq!(net.gets.len(), 1);
        assert!(net.gets[0].1, "an index GET subscribes");
        // Nothing written before the answer.
        let id = *t.key.id();
        assert!(t.answer(&id, Answer::NotFound));
        t.step(1.0, &mut net);
        assert_eq!(net.puts, 0, "nothing to push");
        // A segment never subscribes.
        let s = SlotTrack::new(owner.verifying_key(), (None, 1));
        assert!(!s.subscribe);
        // An empty state from the network counts as found.
        let mut u = SlotTrack::new(owner.verifying_key(), (None, 0));
        let uid = *u.key.id();
        assert!(u.answer(&uid, Answer::State(&[])));
        assert_eq!(u.on_network, Some(true));
        u.step(2.0, &mut net);
        assert_eq!(net.subscribes, 1);
    }
}
