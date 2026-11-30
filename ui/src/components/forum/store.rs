//! FreeTalk's browser-local storage: drafts, read marks and notification
//! settings (FREETALK.md, "Local storage").
//!
//! Every key is `freetalk:<name>:v<n>` ([`key`]) and holds one JSON value.
//! A value over [`MAX_VALUE_BYTES`] is not written: each record type bounds
//! itself well below that (`drafts.rs`, `unread.rs`, `notify.rs`), so the cap
//! only stops a bug from filling the origin's quota.
//!
//! `localStorage` throws in the Freenet gateway's sandboxed iframe (an opaque
//! origin; see `app.rs`, `MEMBERS_PANEL_OPEN`). There, and natively, values
//! live in process memory for the page's lifetime instead, so every feature
//! still works within a session; it just does not survive a reload.
//!
//! Plain functions over the DOM, no signals: callers keep their own signal
//! and write it from `defer` (dioxus-signal-safety.md).

use serde::de::DeserializeOwned;
use serde::Serialize;
use std::cell::RefCell;
use std::collections::HashMap;

/// The prefix of every FreeTalk key.
pub const PREFIX: &str = "freetalk:";

/// The largest value written to one key (bytes of JSON).
pub const MAX_VALUE_BYTES: usize = 512 * 1024;

thread_local! {
    /// Values when `localStorage` is unavailable (and in native tests).
    static MEMORY: RefCell<HashMap<String, String>> = RefCell::new(HashMap::new());
}

/// The full key for record `name`, version `version`.
pub fn key(name: &str, version: u32) -> String {
    format!("{PREFIX}{name}:v{version}")
}

#[cfg(target_arch = "wasm32")]
fn local_storage() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok()?
}

/// The raw value of `key`.
pub fn get_raw(key: &str) -> Option<String> {
    #[cfg(target_arch = "wasm32")]
    if let Some(storage) = local_storage() {
        return storage.get_item(key).ok().flatten();
    }
    MEMORY.with(|m| m.borrow().get(key).cloned())
}

/// Store `value` under `key`; `false` when it is over [`MAX_VALUE_BYTES`]
/// or the browser refused it (quota).
pub fn set_raw(key: &str, value: &str) -> bool {
    if value.len() > MAX_VALUE_BYTES {
        return false;
    }
    #[cfg(target_arch = "wasm32")]
    if let Some(storage) = local_storage() {
        return storage.set_item(key, value).is_ok();
    }
    MEMORY.with(|m| m.borrow_mut().insert(key.to_string(), value.to_string()));
    true
}

/// Remove `key`.
pub fn remove(key: &str) {
    #[cfg(target_arch = "wasm32")]
    if let Some(storage) = local_storage() {
        let _ = storage.remove_item(key);
        return;
    }
    MEMORY.with(|m| m.borrow_mut().remove(key));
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

/// Whether values survive a reload here (`localStorage` is usable).
pub fn persistent() -> bool {
    #[cfg(target_arch = "wasm32")]
    {
        local_storage().is_some()
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        false
    }
}

/// Milliseconds since the Unix epoch, now.
pub fn now_ms() -> i64 {
    crate::util::get_current_system_time()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_namespaced_and_versioned() {
        assert_eq!(key("drafts", 1), "freetalk:drafts:v1");
        assert!(key("x", 2).starts_with(PREFIX));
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
    }
}
