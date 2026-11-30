//! FreeTalk's device-local records: drafts, read marks and category follows
//! (FREETALK.md, "Local storage").
//!
//! Every key is `freetalk:<name>:v<n>` ([`key`]) and holds one JSON value.
//! A value over [`MAX_VALUE_BYTES`] is not written: each record type bounds
//! itself well below that (`drafts.rs`, `unread.rs`, `notify.rs`), so the cap
//! only stops a bug from filling the store.
//!
//! # Where values live
//!
//! Reads always come from memory ([`MEMORY`]); a [`Backend`] makes them
//! last:
//!
//! - **The chat delegate** (synced builds). The Freenet gateway serves the
//!   app in a sandboxed iframe whose `localStorage` throws, so the browser
//!   cannot keep anything there. River's chat delegate has a generic
//!   key-value store (`StoreRequest`/`GetRequest`, the same requests River
//!   keeps its own markers with), which needs no delegate change: FreeTalk
//!   stores its keys there, under their own names. When River's code reports
//!   the delegate present ([`delegate_present`], called beside the avatar
//!   seed's read in `chat_delegate.rs`) the keys are read once and merged
//!   with whatever this session wrote before; afterwards every write is
//!   stored, debounced ([`FLUSH_DELAY_MS`]).
//! - **`localStorage`**, only where there is no delegate: `no-sync` and
//!   example builds, or a synced build whose delegate did not answer within
//!   [`DELEGATE_WAIT_MS`] (a node that is not running). The fallback is
//!   logged when it fires. A delegate that turns up later still takes over.
//! - **Memory only**, when neither exists (natively, in tests, and in the
//!   gateway before its delegate answers): values last for the page's life.
//!
//! The delegate is re-keyed whenever its WASM changes, and River's migration
//! carries only River's own keys. So when the current delegate holds none of
//! these keys (no [`MARKER`]), the newest legacy delegates are asked for them
//! once and what they hold is carried over.
//!
//! Plain functions, no signals: callers keep their own signal and write it
//! from `defer` (dioxus-signal-safety.md); a load that changes values reloads
//! them through each record type's `reload_now`, deferred.

// The delegate side is compiled only into synced WASM builds.
#![cfg_attr(
    not(all(target_arch = "wasm32", not(feature = "no-sync"))),
    allow(dead_code)
)]

use dioxus::logger::tracing::{info, warn};
use serde::de::DeserializeOwned;
use serde::Serialize;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// The prefix of every FreeTalk key.
pub const PREFIX: &str = "freetalk:";

/// The largest value written to one key (bytes of JSON).
pub const MAX_VALUE_BYTES: usize = 512 * 1024;

/// Written to the delegate once its keys have been loaded, so later loads do
/// not ask legacy delegates again.
pub const MARKER: &str = "freetalk:store:v1";

/// How long a burst of writes is collected before it is stored.
pub const FLUSH_DELAY_MS: u64 = 400;

/// How long a synced build waits for the delegate before it falls back to
/// `localStorage`.
pub const DELEGATE_WAIT_MS: u64 = 20_000;

/// How long after a failed load the delegate is asked again.
pub const RETRY_HYDRATE_MS: u64 = 30_000;

/// How many of the newest legacy delegates are asked for FreeTalk's keys.
pub const LEGACY_PROBES: usize = 2;

/// Where values are made to last.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Backend {
    /// A synced build before its delegate answered: values are in memory and
    /// are stored once it does.
    Pending,
    Delegate,
    LocalStorage,
    Memory,
}

/// The record types this module persists: (name, version). Their merge and
/// reload functions are in [`merge_value`] and [`reload_all`].
pub const RECORDS: [(&str, u32); 3] = [("drafts", 1), ("read", 1), ("notify", 1)];

struct Store {
    backend: Backend,
    initialised: bool,
    /// Keys written (or removed) since they were last stored.
    dirty: BTreeSet<String>,
    flush_scheduled: bool,
    hydrating: bool,
}

thread_local! {
    /// Every value, whatever the backend.
    static MEMORY: RefCell<HashMap<String, String>> = RefCell::new(HashMap::new());
    static STORE: RefCell<Store> = const { RefCell::new(Store {
        backend: Backend::Memory,
        initialised: false,
        dirty: BTreeSet::new(),
        flush_scheduled: false,
        hydrating: false,
    }) };
}

/// The full key for record `name`, version `version`.
pub fn key(name: &str, version: u32) -> String {
    format!("{PREFIX}{name}:v{version}")
}

/// The full keys of [`RECORDS`].
pub fn record_keys() -> Vec<String> {
    RECORDS.iter().map(|(n, v)| key(n, *v)).collect()
}

/// Whether `bytes` is a key this module stores in the chat delegate (River's
/// response handler leaves their answers to the waiting request).
pub fn is_store_key(bytes: &[u8]) -> bool {
    bytes.starts_with(PREFIX.as_bytes())
}

#[cfg(target_arch = "wasm32")]
fn local_storage() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok()?
}

#[cfg(not(target_arch = "wasm32"))]
fn local_storage_available() -> bool {
    false
}

#[cfg(target_arch = "wasm32")]
fn local_storage_available() -> bool {
    local_storage().is_some()
}

/// The values `localStorage` holds for [`RECORDS`].
fn local_storage_values() -> BTreeMap<String, String> {
    #[cfg(target_arch = "wasm32")]
    if let Some(storage) = local_storage() {
        return record_keys()
            .into_iter()
            .filter_map(|k| storage.get_item(&k).ok().flatten().map(|v| (k, v)))
            .collect();
    }
    BTreeMap::new()
}

fn local_storage_set(key: &str, value: Option<&str>) {
    #[cfg(target_arch = "wasm32")]
    if let Some(storage) = local_storage() {
        let _ = match value {
            Some(v) => storage.set_item(key, v),
            None => storage.remove_item(key),
        };
    }
    #[cfg(not(target_arch = "wasm32"))]
    let _ = (key, value);
}

/// Whether this build has a chat delegate at all.
const HAS_DELEGATE: bool = cfg!(all(target_arch = "wasm32", not(feature = "no-sync")));

/// Picks the backend on first use.
fn ensure_init() {
    let first = STORE.with(|s| {
        let mut s = s.borrow_mut();
        if s.initialised {
            return false;
        }
        s.initialised = true;
        s.backend = if HAS_DELEGATE {
            Backend::Pending
        } else if local_storage_available() {
            Backend::LocalStorage
        } else {
            Backend::Memory
        };
        true
    });
    if !first {
        return;
    }
    match backend() {
        Backend::LocalStorage => {
            info!("FreeTalk storage: this build has no chat delegate; using localStorage");
            MEMORY.with(|m| m.borrow_mut().extend(local_storage_values()));
        }
        Backend::Pending => start_fallback_timer(),
        _ => {}
    }
}

/// Where values are made to last now.
pub fn backend() -> Backend {
    STORE.with(|s| s.borrow().backend)
}

/// [`backend`] as a word, for the drafts view's `data-storage` (tests and
/// debugging read it).
pub fn backend_name() -> &'static str {
    ensure_init();
    match backend() {
        Backend::Pending => "pending",
        Backend::Delegate => "delegate",
        Backend::LocalStorage => "localstorage",
        Backend::Memory => "memory",
    }
}

/// The raw value of `key`.
pub fn get_raw(key: &str) -> Option<String> {
    ensure_init();
    MEMORY.with(|m| m.borrow().get(key).cloned())
}

/// Store `value` under `key`; `false` when it is over [`MAX_VALUE_BYTES`].
pub fn set_raw(key: &str, value: &str) -> bool {
    if value.len() > MAX_VALUE_BYTES {
        return false;
    }
    ensure_init();
    MEMORY.with(|m| m.borrow_mut().insert(key.to_string(), value.to_string()));
    persist(key, Some(value));
    true
}

/// Remove `key`.
pub fn remove(key: &str) {
    ensure_init();
    MEMORY.with(|m| m.borrow_mut().remove(key));
    persist(key, None);
}

fn persist(key: &str, value: Option<&str>) {
    match backend() {
        Backend::LocalStorage => local_storage_set(key, value),
        Backend::Delegate => {
            STORE.with(|s| s.borrow_mut().dirty.insert(key.to_string()));
            schedule_flush(FLUSH_DELAY_MS);
        }
        // Stored when the delegate answers (hydrate keeps what was written).
        Backend::Pending => {
            STORE.with(|s| s.borrow_mut().dirty.insert(key.to_string()));
        }
        Backend::Memory => {}
    }
}

/// The value of `key`, decoded; `None` when absent or not decodable (a
/// record from a later version, or garbage another script wrote).
pub fn load<T: DeserializeOwned>(key: &str) -> Option<T> {
    serde_json::from_str(&get_raw(key)?).ok()
}

/// Store `value` under `key` (see [`set_raw`]).
pub fn save<T: Serialize>(key: &str, value: &T) -> bool {
    match serde_json::to_string(value) {
        Ok(json) => set_raw(key, &json),
        Err(_) => false,
    }
}

/// Whether values survive a reload here (or will, once the delegate
/// answers).
pub fn persistent() -> bool {
    ensure_init();
    backend() != Backend::Memory
}

/// Milliseconds since the Unix epoch, now.
pub fn now_ms() -> i64 {
    crate::util::get_current_system_time()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Merges a stored value with one this session holds for the same key: both
/// sides started from nothing or from the same store, so their union is
/// right (a draft, read mark or follow added on either side stays).
pub fn merge_value(key: &str, stored: &str, session: &str) -> String {
    let name = key
        .strip_prefix(PREFIX)
        .and_then(|rest| rest.split(':').next())
        .unwrap_or_default();
    match name {
        "drafts" => super::drafts::merge_json(stored, session),
        "read" => super::unread::merge_json(stored, session),
        "notify" => super::notify::merge_json(stored, session),
        _ => None,
    }
    .unwrap_or_else(|| session.to_string())
}

/// What a load decided: the values to hold, and the keys whose value
/// differs from what the delegate holds (to store).
#[derive(Debug, PartialEq, Default)]
pub struct Hydration {
    pub values: BTreeMap<String, String>,
    pub to_store: BTreeSet<String>,
}

/// Combines, per key of [`RECORDS`]: the delegate's value (`stored`, already
/// including anything carried from a legacy delegate), values from
/// `localStorage` being moved over, and this session's (`session`). Pure.
pub fn hydrate(
    stored: &BTreeMap<String, String>,
    moved: &BTreeMap<String, String>,
    session: &BTreeMap<String, String>,
) -> Hydration {
    let mut out = Hydration::default();
    for k in record_keys() {
        let mut value = stored.get(&k).cloned();
        for extra in [moved.get(&k), session.get(&k)].into_iter().flatten() {
            value = Some(match value {
                Some(v) => merge_value(&k, &v, extra),
                None => extra.clone(),
            });
        }
        if let Some(v) = value {
            if stored.get(&k) != Some(&v) {
                out.to_store.insert(k.clone());
            }
            out.values.insert(k, v);
        }
    }
    out
}

/// Re-reads every record type's signal from memory. Deferred.
fn reload_all() {
    crate::util::defer(|| {
        super::drafts::reload_now();
        super::unread::reload_now();
        super::notify::reload_now();
    });
}

/// Applies a load: memory takes the merged values, the keys that differ go
/// to the delegate, `localStorage` copies that were moved are removed.
fn apply_hydration(h: Hydration, moved: &BTreeMap<String, String>, backend_now: Backend) {
    MEMORY.with(|m| {
        let mut m = m.borrow_mut();
        for (k, v) in &h.values {
            m.insert(k.clone(), v.clone());
        }
    });
    if backend_now == Backend::Delegate {
        // Moved into the delegate: the old copies would come back on every
        // load and undo a later discard.
        for k in moved.keys() {
            local_storage_set(k, None);
        }
    }
    STORE.with(|s| {
        let mut s = s.borrow_mut();
        s.backend = backend_now;
        s.dirty.extend(h.to_store.iter().cloned());
    });
    match backend_now {
        Backend::Delegate => schedule_flush(0),
        Backend::LocalStorage => {
            for k in &h.to_store {
                local_storage_set(k, h.values.get(k).map(String::as_str));
            }
            STORE.with(|s| s.borrow_mut().dirty.clear());
        }
        _ => {}
    }
    reload_all();
}

fn memory_values() -> BTreeMap<String, String> {
    MEMORY.with(|m| {
        let m = m.borrow();
        record_keys()
            .into_iter()
            .filter_map(|k| m.get(&k).map(|v| (k, v.clone())))
            .collect()
    })
}

#[cfg(target_arch = "wasm32")]
fn start_fallback_timer() {
    crate::util::safe_spawn_local(async {
        crate::util::sleep(std::time::Duration::from_millis(DELEGATE_WAIT_MS)).await;
        fall_back("the chat delegate did not answer");
    });
}

#[cfg(not(target_arch = "wasm32"))]
fn start_fallback_timer() {}

/// Leaves [`Backend::Pending`] for `localStorage` (or memory), keeping what
/// this session wrote. A delegate that answers later still takes over.
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
fn fall_back(why: &str) {
    if backend() != Backend::Pending {
        return;
    }
    if local_storage_available() {
        warn!("FreeTalk storage: {why}; falling back to localStorage until it does");
        let local = local_storage_values();
        let h = hydrate(&local, &BTreeMap::new(), &memory_values());
        apply_hydration(h, &BTreeMap::new(), Backend::LocalStorage);
    } else {
        warn!("FreeTalk storage: {why} and localStorage is unavailable; drafts, read marks and follows last until the page is reloaded");
        STORE.with(|s| s.borrow_mut().backend = Backend::Memory);
    }
}

/// River's code reports that the chat delegate is probably registered
/// (`chat_delegate.rs`, once per load attempt). Loads FreeTalk's keys from
/// it if that has not happened yet.
pub fn delegate_present() {
    if !HAS_DELEGATE {
        return;
    }
    ensure_init();
    let start = STORE.with(|s| {
        let mut s = s.borrow_mut();
        if s.hydrating || s.backend == Backend::Delegate {
            return false;
        }
        s.hydrating = true;
        true
    });
    if start {
        spawn_hydrate();
    }
}

#[cfg(all(target_arch = "wasm32", not(feature = "no-sync")))]
fn spawn_hydrate() {
    crate::util::safe_spawn_local(async {
        let mut loaded = None;
        for (attempt, wait_ms) in [(1u32, 0u64), (2, 2_000), (3, 8_000)] {
            if wait_ms > 0 {
                crate::util::sleep(std::time::Duration::from_millis(wait_ms)).await;
            }
            match delegate::load().await {
                Ok(v) => {
                    loaded = Some(v);
                    break;
                }
                Err(e) => warn!("FreeTalk storage: delegate load failed (attempt {attempt}): {e}"),
            }
        }
        STORE.with(|s| s.borrow_mut().hydrating = false);
        let Some(stored) = loaded else {
            fall_back("the chat delegate could not be read");
            // River reports the delegate present once per load attempt:
            // ask again later rather than wait for a reconnect.
            crate::util::sleep(std::time::Duration::from_millis(RETRY_HYDRATE_MS)).await;
            delegate_present();
            return;
        };
        let moved = local_storage_values();
        let h = hydrate(&stored, &moved, &memory_values());
        info!(
            "FreeTalk storage: loaded {} record(s) from the chat delegate, {} to store",
            h.values.len(),
            h.to_store.len()
        );
        apply_hydration(h, &moved, Backend::Delegate);
    });
}

#[cfg(not(all(target_arch = "wasm32", not(feature = "no-sync"))))]
fn spawn_hydrate() {}

#[cfg(all(target_arch = "wasm32", not(feature = "no-sync")))]
fn schedule_flush(delay_ms: u64) {
    let start = STORE.with(|s| {
        let mut s = s.borrow_mut();
        if s.flush_scheduled {
            return false;
        }
        s.flush_scheduled = true;
        true
    });
    if !start {
        return;
    }
    crate::util::safe_spawn_local(async move {
        if delay_ms > 0 {
            crate::util::sleep(std::time::Duration::from_millis(delay_ms)).await;
        }
        let mut failed = false;
        loop {
            let keys = STORE.with(|s| std::mem::take(&mut s.borrow_mut().dirty));
            if keys.is_empty() {
                break;
            }
            for k in keys {
                let value = MEMORY.with(|m| m.borrow().get(&k).cloned());
                if let Err(e) = delegate::store(&k, value).await {
                    warn!("FreeTalk storage: storing {k} failed: {e}");
                    STORE.with(|s| s.borrow_mut().dirty.insert(k));
                    failed = true;
                }
            }
            if failed {
                break;
            }
        }
        STORE.with(|s| s.borrow_mut().flush_scheduled = false);
        if failed {
            schedule_flush(5_000);
        }
    });
}

#[cfg(not(all(target_arch = "wasm32", not(feature = "no-sync"))))]
fn schedule_flush(_delay_ms: u64) {}

/// The chat delegate's side: River's generic key-value requests.
#[cfg(all(target_arch = "wasm32", not(feature = "no-sync")))]
mod delegate {
    use super::{record_keys, LEGACY_PROBES, MARKER};
    use crate::components::app::chat_delegate::{
        legacy_delegate_pairs, send_delegate_request, send_delegate_request_to,
    };
    use freenet_stdlib::prelude::{CodeHash, DelegateKey};
    use river_core::chat_delegate::{
        ChatDelegateKey, ChatDelegateRequestMsg, ChatDelegateResponseMsg,
    };
    use std::collections::BTreeMap;

    fn get_request(key: &str) -> ChatDelegateRequestMsg {
        ChatDelegateRequestMsg::GetRequest {
            key: ChatDelegateKey::new(key.as_bytes().to_vec()),
        }
    }

    fn value_of(reply: ChatDelegateResponseMsg, key: &str) -> Result<Option<String>, String> {
        match reply {
            ChatDelegateResponseMsg::GetResponse { key: k, value }
                if k.as_bytes() == key.as_bytes() =>
            {
                Ok(value.and_then(|v| String::from_utf8(v).ok()))
            }
            _ => Err(format!("unexpected reply to the GetRequest for {key}")),
        }
    }

    /// The current delegate's values; when it holds no [`MARKER`], also the
    /// keys it lacks from the newest legacy delegates (first found wins).
    pub async fn load() -> Result<BTreeMap<String, String>, String> {
        let mut out = BTreeMap::new();
        for k in record_keys() {
            if let Some(v) = value_of(send_delegate_request(get_request(&k)).await?, &k)? {
                out.insert(k, v);
            }
        }
        let marked = value_of(send_delegate_request(get_request(MARKER)).await?, MARKER)?.is_some();
        if !marked {
            for (key, code) in legacy_delegate_pairs().iter().rev().take(LEGACY_PROBES) {
                let target = DelegateKey::new(*key, CodeHash::new(*code));
                for k in record_keys() {
                    if out.contains_key(&k) {
                        continue;
                    }
                    // A legacy delegate this node never ran times out: skip it.
                    let Ok(reply) = send_delegate_request_to(target.clone(), get_request(&k)).await
                    else {
                        break;
                    };
                    if let Ok(Some(v)) = value_of(reply, &k) {
                        dioxus::logger::tracing::info!(
                            "FreeTalk storage: carried {k} over from a previous chat delegate"
                        );
                        out.insert(k, v);
                    }
                }
            }
            store(MARKER, Some("1".into())).await?;
        }
        Ok(out)
    }

    /// Stores `value` under `key` (removes it for `None`).
    pub async fn store(key: &str, value: Option<String>) -> Result<(), String> {
        let k = ChatDelegateKey::new(key.as_bytes().to_vec());
        let request = match value {
            Some(v) => ChatDelegateRequestMsg::StoreRequest {
                key: k,
                value: v.into_bytes(),
            },
            None => ChatDelegateRequestMsg::DeleteRequest { key: k },
        };
        match send_delegate_request(request).await? {
            ChatDelegateResponseMsg::StoreResponse { result, .. }
            | ChatDelegateResponseMsg::DeleteResponse { result, .. } => result,
            _ => Err(format!("unexpected reply to storing {key}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_namespaced_and_versioned() {
        assert_eq!(key("drafts", 1), "freetalk:drafts:v1");
        assert!(key("x", 2).starts_with(PREFIX));
        assert!(is_store_key(MARKER.as_bytes()));
        assert!(is_store_key(key("read", 1).as_bytes()));
        assert!(!is_store_key(b"rooms_data"));
        assert_eq!(
            record_keys(),
            [
                "freetalk:drafts:v1",
                "freetalk:read:v1",
                "freetalk:notify:v1"
            ]
        );
    }

    #[test]
    fn values_round_trip_and_oversized_ones_are_refused() {
        let k = key("store-test", 1);
        assert!(save(&k, &vec![1u32, 2, 3]));
        assert_eq!(load::<Vec<u32>>(&k), Some(vec![1, 2, 3]));
        // Undecodable as another type: None, not a panic.
        assert_eq!(load::<String>(&k), None);
        assert!(!set_raw(&k, &"x".repeat(MAX_VALUE_BYTES + 1)));
        assert_eq!(load::<Vec<u32>>(&k), Some(vec![1, 2, 3]));
        remove(&k);
        assert_eq!(get_raw(&k), None);
        // Natively there is neither a delegate nor localStorage.
        assert_eq!(backend(), Backend::Memory);
        assert!(!persistent());
    }

    fn map(entries: &[(&str, &str)]) -> BTreeMap<String, String> {
        entries
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn a_load_merges_the_delegate_moved_and_session_values() {
        let follows = |board: &str, cats: &[&str]| {
            serde_json::to_string(&serde_json::json!({ "boards": { board: cats } })).unwrap()
        };
        let notify = key("notify", 1);
        let read = key("read", 1);
        // The delegate follows a; this session followed b before it answered.
        let stored = map(&[(&notify, &follows("B", &["a"]))]);
        let session = map(&[(&notify, &follows("B", &["b"]))]);
        let h = hydrate(&stored, &BTreeMap::new(), &session);
        let got: super::super::notify::Subscriptions =
            serde_json::from_str(&h.values[&notify]).unwrap();
        assert_eq!(got.boards["B"].len(), 2);
        assert_eq!(h.to_store, [notify.clone()].into());
        // Nothing new in the session: nothing to store.
        let h = hydrate(&stored, &BTreeMap::new(), &BTreeMap::new());
        assert!(h.to_store.is_empty());
        assert_eq!(h.values, stored);
        // A localStorage copy is moved over when the delegate has none.
        let marks = r#"{"boards":{"B":{"floor_ms":5,"threads":{},"touched_ms":5}}}"#;
        let moved = map(&[(&read, marks)]);
        let h = hydrate(&BTreeMap::new(), &moved, &BTreeMap::new());
        assert_eq!(h.values[&read], marks);
        assert_eq!(h.to_store, [read].into());
        // Keys that are not FreeTalk records are left alone.
        let h = hydrate(&map(&[("other", "1")]), &BTreeMap::new(), &BTreeMap::new());
        assert!(h.values.is_empty());
    }

    #[test]
    fn an_undecodable_side_loses_to_the_other() {
        let k = key("drafts", 1);
        assert_eq!(merge_value(&k, "garbage", "[]"), "[]");
        let one = r#"[{"board":"B","target":null,"title":"t","text":"x","updated_ms":1}]"#;
        let merged = merge_value(&k, one, "not json");
        assert!(merged.contains("\"title\":\"t\""), "{merged}");
    }

    #[test]
    fn drafts_keep_the_newer_per_slot_and_marks_the_later() {
        let d = |target: &str, text: &str, ms: i64| {
            format!(
                r#"{{"board":"B","target":"{target}","title":"","text":"{text}","updated_ms":{ms}}}"#
            )
        };
        let stored = format!("[{},{}]", d("1", "old", 1), d("2", "only stored", 2));
        let session = format!("[{}]", d("1", "new", 3));
        let merged: Vec<super::super::drafts::Draft> =
            serde_json::from_str(&merge_value(&key("drafts", 1), &stored, &session)).unwrap();
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].text, "new");
        assert_eq!(merged[1].text, "only stored");

        let m = |floor: i64, thread_ms: i64| {
            format!(
                r#"{{"boards":{{"B":{{"floor_ms":{floor},"threads":{{"7":{thread_ms}}},"touched_ms":1}}}}}}"#
            )
        };
        let merged: super::super::unread::ReadMarks =
            serde_json::from_str(&merge_value(&key("read", 1), &m(5, 50), &m(9, 20))).unwrap();
        assert_eq!(merged.boards["B"].floor_ms, 9);
        assert_eq!(merged.boards["B"].threads["7"], 50);
    }

    /// River's code must report the delegate present, or a synced build
    /// never loads these records from it. Fails if the call is dropped.
    #[test]
    fn the_delegate_present_point_loads_the_store() {
        let src = crate::util::strip_comments(include_str!("../app/chat_delegate.rs"));
        let start = src
            .find("\nasync fn fire_load_outbound_dms_request(attempt: u32) {\n")
            .expect("the outbound-DM load");
        let body = &src[start..];
        let body = &body[..body.find("\n}\n").expect("function end")];
        assert!(body.contains("crate::components::forum::store::delegate_present();"));
    }
}
