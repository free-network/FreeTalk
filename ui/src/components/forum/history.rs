//! The forum router's history: Dioxus's `HashHistory`, but keeping the
//! page's query string.
//!
//! `HashHistory` writes `pathname#route` on creation and on every
//! navigation, which drops `location.search`. River reads its query
//! (`?room=`, `?invitation=`, the example-data fixture flags) from
//! `location.search` after the router has started, so it must survive.
//! The query is read live on each write: River removes parameters it has
//! handled (`?invitation=`) with its own `replaceState`.

use dioxus::history::History;
use dioxus::web::HashHistory;
use std::sync::Arc;
use wasm_bindgen::JsValue;

pub struct QueryKeepingHashHistory {
    inner: HashHistory,
}

/// `pathname?search` of the page as it is now.
fn page_prefix() -> String {
    let Some(location) = web_sys::window().map(|w| w.location()) else {
        return String::new();
    };
    format!(
        "{}{}",
        location.pathname().unwrap_or_default(),
        location.search().unwrap_or_default()
    )
}

fn write_url(push: bool, route: &str) {
    let Some(history) = web_sys::window().and_then(|w| w.history().ok()) else {
        return;
    };
    let url = format!("{}#{route}", page_prefix());
    let _ = if push {
        history.push_state_with_url(&JsValue::NULL, "", Some(&url))
    } else {
        history.replace_state_with_url(&JsValue::NULL, "", Some(&url))
    };
}

impl QueryKeepingHashHistory {
    pub fn new() -> Self {
        // Read before `HashHistory::new`, which rewrites the URL without it.
        let prefix = page_prefix();
        let inner = HashHistory::new(false);
        // The fragment as it was, so River's slice of it survives the start.
        let route = inner.current_route();
        if let Some(history) = web_sys::window().and_then(|w| w.history().ok()) {
            let _ = history.replace_state_with_url(
                &JsValue::NULL,
                "",
                Some(&format!("{prefix}#{route}")),
            );
        }
        Self { inner }
    }
}

impl Default for QueryKeepingHashHistory {
    fn default() -> Self {
        Self::new()
    }
}

impl History for QueryKeepingHashHistory {
    fn current_route(&self) -> String {
        // A fragment that is not a route (River's `#river-processed=...`,
        // receive_invitation_modal.rs) is the home page: the router cannot
        // parse a path without its leading `/`, and fails the whole app.
        let route = self.inner.current_route();
        if route.starts_with('/') {
            route
        } else {
            "/".to_string()
        }
    }

    fn current_prefix(&self) -> Option<String> {
        Some(format!("{}#", page_prefix()))
    }

    fn can_go_back(&self) -> bool {
        self.inner.can_go_back()
    }

    fn go_back(&self) {
        self.inner.go_back()
    }

    fn can_go_forward(&self) -> bool {
        self.inner.can_go_forward()
    }

    fn go_forward(&self) {
        self.inner.go_forward()
    }

    fn push(&self, route: String) {
        if route != self.current_route() {
            write_url(true, &route);
        }
    }

    fn replace(&self, route: String) {
        write_url(false, &route);
    }

    fn external(&self, url: String) -> bool {
        self.inner.external(url)
    }

    fn updater(&self, callback: Arc<dyn Fn() + Send + Sync>) {
        self.inner.updater(callback)
    }

    fn include_prevent_default(&self) -> bool {
        self.inner.include_prevent_default()
    }
}
