//! Syncing files with the network.
//!
//! One [`FileTrack`] per file this client wants: every file a shown post
//! references and this reader may see (never a denied one, never one whose
//! post is not allowed to show images), and every file this client uploaded
//! this session. A timer ([`start`]) runs [`tick`] every [`TICK_MS`]; answers
//! arrive through [`deliver`] (routed by `board_index`'s delivery functions,
//! so River's response handler is unchanged).
//!
//! - GET (never subscribing: a file never changes, only fills), resent while
//!   unanswered.
//! - NotFound (or the node's `missing contract` error): earlier generations
//!   (`freetalk/file_contracts.toml`) are asked once and copied forward.
//! - Push: what this client holds beyond `remote` goes out as a PUT when the
//!   network holds nothing (**re-PUT on a miss**: Freenet evicts contracts
//!   only when a node's store is full, so whoever holds a whole, verified
//!   copy (the uploader, or any reader) puts it back), else as UPDATE
//!   deltas, then a re-read confirms it, with the board index's backoff.
//! - A file this client uploaded is read again every [`RECHECK_MS`], so an
//!   eviction while the page is open is repaired too.
//!
//! Signal safety: the machine lives behind a `Mutex`; views read snapshots
//! in [`super::FILES`], written only from `defer`.

use std::collections::BTreeMap;
use std::sync::Mutex;

use dioxus::logger::tracing::warn;
use freenet_stdlib::prelude::{ContractInstanceId, ContractKey};
use freetalk_file_core::{FileDelta, FileId, FileParamsV1, FileState};

use crate::board_index::sync::{push_backoff_ms, REFETCH_MS, REQUEST_RETRY_MS};
use freetalk_client::protocol::file as protocol;

#[cfg_attr(feature = "no-sync", allow(dead_code))]
pub const TICK_MS: u64 = 3_000;
/// How often an uploaded file is read again, to repair an eviction.
pub const RECHECK_MS: f64 = 5.0 * 60_000.0;

#[cfg_attr(feature = "no-sync", allow(dead_code))]
pub trait Net {
    fn get(&mut self, id: ContractInstanceId);
    fn put(&mut self, file: FileId, state: Vec<u8>);
    fn update(&mut self, key: ContractKey, delta: Vec<u8>);
}

pub enum Answer<'a> {
    State(&'a [u8]),
    Delta(&'a [u8]),
    NotFound,
    Put,
}

/// One file and its sync state.
#[cfg_attr(feature = "no-sync", allow(dead_code))]
pub struct FileTrack {
    pub file: FileId,
    pub key: ContractKey,
    pub legacy: Vec<ContractKey>,
    pub state: FileState,
    /// What the network has shown (current key only).
    pub remote: FileState,
    pub on_network: Option<bool>,
    /// Uploaded by this client this session: read again now and then.
    pub uploaded: bool,
    /// Never synced (example files, `no-sync` builds, local boards).
    pub local: bool,
    requested_at: Option<f64>,
    pushed_at: Option<f64>,
    pub push_failures: u32,
    refetch_at: Option<f64>,
    legacy_asked: bool,
    pub re_puts: u32,
}

#[cfg_attr(feature = "no-sync", allow(dead_code))]
impl FileTrack {
    pub fn new(file: FileId) -> Self {
        FileTrack {
            file,
            key: protocol::file_key(&file),
            legacy: protocol::legacy_file_keys(&file),
            state: FileState::default(),
            remote: FileState::default(),
            on_network: None,
            uploaded: false,
            local: false,
            requested_at: None,
            pushed_at: None,
            push_failures: 0,
            refetch_at: None,
            legacy_asked: false,
            re_puts: 0,
        }
    }

    fn params(&self) -> FileParamsV1 {
        protocol::params(&self.file, protocol::CURRENT_PROTOCOL)
    }

    pub fn claims(&self, id: &ContractInstanceId) -> bool {
        self.key.id() == id || self.legacy.iter().any(|k| k.id() == id)
    }

    pub fn disconnected(&mut self) {
        self.requested_at = None;
        self.refetch_at = None;
    }

    /// What the views show: on the network, chunks the network has shown,
    /// retries.
    pub fn status(&self) -> super::NetStatus {
        super::NetStatus {
            local: self.local,
            on_network: self.on_network,
            remote_chunks: self.remote.chunks.len() as u32,
            push_failures: self.push_failures,
        }
    }

    /// Adds a state this client built or holds (an upload, an example).
    pub fn hold(&mut self, s: &FileState) -> bool {
        let p = self.params();
        let before = self.state.clone();
        if let Err(e) = self.state.merge(&p, s) {
            warn!("file: own state refused: {e}");
        }
        self.state != before
    }

    /// Applies an answer. Returns whether anything a view shows changed.
    pub fn answer(&mut self, id: &ContractInstanceId, answer: Answer) -> bool {
        let current = self.key.id() == id;
        let p = self.params();
        match answer {
            Answer::State(bytes) => {
                let before = (self.on_network, self.state.chunks.len());
                if current {
                    self.on_network = Some(true);
                }
                if !bytes.is_empty() {
                    match FileState::decode(bytes) {
                        Ok(net) => {
                            let _ = self.state.merge(&p, &net);
                            if current {
                                let _ = self.remote.merge(&p, &net);
                            }
                        }
                        Err(e) => warn!("file: undecodable state: {e}"),
                    }
                }
                before != (self.on_network, self.state.chunks.len())
            }
            Answer::Delta(bytes) => {
                let Ok(d) = freetalk_file_core::decode::<FileDelta>(bytes) else {
                    return false;
                };
                let before = self.state.chunks.len();
                let _ = self.state.apply_delta(&p, &d);
                if current {
                    let _ = self.remote.apply_delta(&p, &d);
                }
                before != self.state.chunks.len()
            }
            Answer::NotFound => {
                if current && self.on_network != Some(false) {
                    self.on_network = Some(false);
                    self.remote = FileState::default();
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
        }
    }

    /// One connected tick.
    pub fn step(&mut self, now: f64, net: &mut dyn Net) {
        if self.local {
            return;
        }
        let unanswered = self.on_network.is_none();
        if self
            .requested_at
            .is_none_or(|at| unanswered && now - at >= REQUEST_RETRY_MS)
        {
            net.get(*self.key.id());
            self.requested_at = Some(now);
        }
        if self.refetch_at.is_some_and(|at| now >= at) {
            net.get(*self.key.id());
            self.refetch_at = None;
        }
        if unanswered {
            return;
        }
        if self.on_network == Some(false) && !self.legacy_asked {
            for k in &self.legacy {
                net.get(*k.id());
            }
            self.legacy_asked = true;
        }
        match self.state.delta(&self.remote.summarize()) {
            Some(delta) => {
                if self
                    .pushed_at
                    .is_none_or(|at| now - at >= push_backoff_ms(self.push_failures))
                {
                    // A whole copy goes back on a miss; a partial copy
                    // cannot be PUT before the genesis is there, which the
                    // whole state always carries.
                    if self.on_network == Some(false) {
                        net.put(self.file, self.state.encode());
                        self.re_puts += u32::from(!self.uploaded);
                    } else {
                        net.update(self.key, freetalk_file_core::encode(&delta));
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
                if self.uploaded
                    && self.refetch_at.is_none()
                    && self.requested_at.is_some_and(|at| now - at >= RECHECK_MS)
                {
                    self.requested_at = Some(now);
                    net.get(*self.key.id());
                }
            }
        }
    }

    /// Retry now (the upload queue's Retry).
    pub fn retry(&mut self) {
        self.pushed_at = None;
        self.push_failures = 0;
        self.requested_at = None;
    }

    fn names_missing(&self, error_text: &str) -> Option<ContractInstanceId> {
        std::iter::once(&self.key)
            .chain(self.legacy.iter())
            .map(|k| *k.id())
            .find(|id| crate::board_index::sync::names_missing_contract(error_text, id))
    }
}

type Tracked = BTreeMap<FileId, FileTrack>;

static TRACKED: Mutex<Tracked> = Mutex::new(BTreeMap::new());

pub(crate) fn with_tracked<R>(f: impl FnOnce(&mut Tracked) -> R) -> R {
    f(&mut TRACKED.lock().unwrap_or_else(|e| e.into_inner()))
}

/// Publishes `file` for the views. Outside a Dioxus runtime (example data
/// built before the app runs, native tests) it publishes nothing; [`start`]
/// publishes everything held once the app runs.
pub(crate) fn publish(t: &FileTrack) {
    #[cfg(target_arch = "wasm32")]
    let runtime = crate::util::in_runtime(|| dioxus::dioxus_core::Runtime::try_current().is_some());
    #[cfg(not(target_arch = "wasm32"))]
    let runtime = dioxus::dioxus_core::Runtime::try_current().is_some();
    if !runtime {
        return;
    }
    let snap = std::sync::Arc::new(super::FileSnapshot {
        state: t.state.clone(),
        status: t.status(),
    });
    let file = t.file;
    crate::util::defer(move || {
        super::FILES.write().insert(file, snap);
    });
}

pub fn claims(id: &ContractInstanceId) -> bool {
    with_tracked(|m| m.values().any(|t| t.claims(id)))
}

pub fn deliver(id: &ContractInstanceId, answer: Answer) -> bool {
    with_tracked(|m| {
        let Some(t) = m.values_mut().find(|t| t.claims(id)) else {
            return false;
        };
        let before = t.status();
        if t.answer(id, answer) || t.status() != before {
            publish(t);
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
        let before = t.status();
        if t.answer(&id, Answer::NotFound) || t.status() != before {
            publish(t);
        }
        true
    })
}

/// Holds `state` (an upload or an example). `local`: never synced.
pub fn hold(state: &FileState, local: bool, uploaded: bool) {
    let Some(file) = state.genesis.as_ref().map(|g| g.id()) else {
        return;
    };
    with_tracked(|m| {
        let t = m.entry(file).or_insert_with(|| FileTrack::new(file));
        t.local |= local;
        t.uploaded |= uploaded;
        t.hold(state);
        publish(t);
    });
}

pub fn retry(file: &FileId) {
    with_tracked(|m| {
        if let Some(t) = m.get_mut(file) {
            t.retry();
            publish(t);
        }
    });
}

#[cfg(not(feature = "no-sync"))]
struct LiveNet;

#[cfg(not(feature = "no-sync"))]
impl Net for LiveNet {
    fn get(&mut self, id: ContractInstanceId) {
        use crate::components::app::WEB_API;
        use freenet_stdlib::client_api::{ClientRequest, ContractRequest};
        crate::util::safe_spawn_local(async move {
            let request = ClientRequest::ContractOp(ContractRequest::Get {
                key: id,
                return_contract_code: false,
                subscribe: false,
                blocking_subscribe: false,
            });
            if let Some(web_api) = WEB_API.write().as_mut() {
                if let Err(e) = web_api.send(request).await {
                    warn!("file: GET failed to send: {e}");
                }
            }
        });
    }

    fn put(&mut self, file: FileId, state: Vec<u8>) {
        use crate::components::app::WEB_API;
        use freenet_stdlib::client_api::{ClientRequest, ContractRequest};
        use freenet_stdlib::prelude::{
            ContractCode, ContractContainer, ContractWasmAPIVersion, Parameters, WrappedContract,
            WrappedState,
        };
        let params = protocol::params(&file, protocol::CURRENT_PROTOCOL);
        let contract = ContractContainer::from(ContractWasmAPIVersion::V1(WrappedContract::new(
            std::sync::Arc::new(ContractCode::from(protocol::FILE_CONTRACT_WASM)),
            Parameters::from(params.encode()),
        )));
        crate::util::safe_spawn_local(async move {
            let request = ClientRequest::ContractOp(ContractRequest::Put {
                contract,
                state: WrappedState::new(state),
                related_contracts: Default::default(),
                subscribe: false,
                blocking_subscribe: false,
            });
            if let Some(web_api) = WEB_API.write().as_mut() {
                if let Err(e) = web_api.send(request).await {
                    warn!("file: PUT failed to send: {e}");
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
                    warn!("file: UPDATE failed to send: {e}");
                }
            }
        });
    }
}

/// Starts the sync timer once per page (nothing in `no-sync` builds), and
/// holds the example files in example-data builds.
pub fn start() {
    #[cfg(feature = "example-data")]
    {
        use std::sync::atomic::{AtomicBool, Ordering};
        static EXAMPLES: AtomicBool = AtomicBool::new(false);
        if !EXAMPLES.swap(true, Ordering::SeqCst) {
            super::example::register_files();
        }
    }
    with_tracked(|m| m.values().for_each(publish));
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

/// One pass: track the wanted files (keeping uploads and local ones), step
/// each.
#[cfg(not(feature = "no-sync"))]
fn tick() {
    use crate::components::app::freenet_api::freenet_synchronizer::SynchronizerStatus;
    use crate::components::app::SYNC_STATUS;
    use dioxus::prelude::ReadableExt;
    let connected = SYNC_STATUS
        .try_peek()
        .is_ok_and(|s| matches!(*s, SynchronizerStatus::Connected));
    if !connected {
        with_tracked(|m| m.values_mut().for_each(FileTrack::disconnected));
        return;
    }
    let wanted = super::take_wanted();
    let now = crate::archive::sync::now_ms();
    let mut net = LiveNet;
    with_tracked(|m| {
        m.retain(|f, t| t.uploaded || t.local || wanted.contains(f));
        for f in &wanted {
            m.entry(*f).or_insert_with(|| FileTrack::new(*f));
        }
        for t in m.values_mut() {
            let before = t.status();
            t.step(now, &mut net);
            if t.status() != before {
                publish(t);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use freetalk_file_core::client::build_public;
    use freetalk_file_core::media::examples;

    #[derive(Default)]
    struct FakeNet {
        gets: usize,
        puts: Vec<Vec<u8>>,
        updates: Vec<Vec<u8>>,
    }
    impl Net for FakeNet {
        fn get(&mut self, _: ContractInstanceId) {
            self.gets += 1;
        }
        fn put(&mut self, _: FileId, s: Vec<u8>) {
            self.puts.push(s);
        }
        fn update(&mut self, _: ContractKey, d: Vec<u8>) {
            self.updates.push(d);
        }
    }

    #[test]
    fn a_held_file_is_put_on_a_miss_and_updated_when_partial() {
        let full = build_public(examples::NOISE_PNG).unwrap();
        let file = full.genesis.as_ref().unwrap().id();
        let mut t = FileTrack::new(file);
        t.hold(&full);
        let mut net = FakeNet::default();
        t.step(0.0, &mut net);
        assert_eq!(net.gets, 1);
        assert!(
            net.puts.is_empty(),
            "nothing is pushed before the network answers"
        );
        let id = *t.key.id();
        assert!(t.answer(&id, Answer::NotFound));
        t.step(1.0, &mut net);
        assert_eq!(net.puts.len(), 1, "re-PUT on a miss");
        assert_eq!(t.re_puts, 1, "a reader's copy, not an upload");
        assert_eq!(FileState::decode(&net.puts[0]).unwrap(), full);
        // The network shows half of it: the rest goes as a delta.
        let mut half = full.clone();
        half.chunks.remove(&1);
        t.answer(&id, Answer::State(&half.encode()));
        t.step(1.0 + REFETCH_MS + push_backoff_ms(1), &mut net);
        assert_eq!(net.updates.len(), 1);
        let d: FileDelta = freetalk_file_core::decode(&net.updates[0]).unwrap();
        assert_eq!(d.chunks.keys().copied().collect::<Vec<_>>(), vec![1]);
        assert!(d.genesis.is_none());
        // Confirmed: nothing more goes out.
        t.answer(&id, Answer::State(&full.encode()));
        let (puts, updates) = (net.puts.len(), net.updates.len());
        t.step(1e9, &mut net);
        assert_eq!((net.puts.len(), net.updates.len()), (puts, updates));
    }

    #[test]
    fn a_reader_fills_its_copy_from_the_network_and_local_files_never_sync() {
        let full = build_public(examples::PNG).unwrap();
        let file = full.genesis.as_ref().unwrap().id();
        let mut t = FileTrack::new(file);
        let id = *t.key.id();
        assert!(t.answer(&id, Answer::State(&full.encode())));
        assert!(t.state.is_complete());
        // A wrong state from a peer is ignored, not merged.
        let mut bad = full.clone();
        bad.chunks.get_mut(&0).unwrap().0[0] ^= 1;
        let mut u = FileTrack::new(file);
        u.answer(&id, Answer::State(&bad.encode()));
        assert!(u.state.chunks.is_empty());
        let mut l = FileTrack::new(file);
        l.local = true;
        let mut net = FakeNet::default();
        l.step(0.0, &mut net);
        assert_eq!(net.gets, 0);
    }
}
