//! Boards that exist only in this tab and must never reach Freenet.
//!
//! The debug builds' "Inject sample board" action (`crate::sample_board`)
//! adds a board with a random owner key. Left alone, the synchronizer would
//! PUT and subscribe it as soon as a node connects (it is a valid, owner-signed
//! room), publishing junk, and the delegate save would persist it.
//!
//! So injected boards are registered here, and every path that sends a room to
//! the network or to the delegate skips a registered board:
//! - `SyncInfo::rooms_awaiting_subscription_at` (the PUT/GET/subscribe sweep),
//! - `SyncInfo::needs_to_send_update` (UPDATEs, so posts made on it stay local),
//! - `RoomSynchronizer::refresh_all_rooms` and the watchdog's liveness probe
//!   (GETs, whose not-found answer would request a seed PUT),
//! - `do_save_rooms_to_delegate` (the board, its tombstone and its meta entry).
//!
//! The registry lives in memory only, like the board itself: a board that is
//! never saved is gone after a reload, and so is its registration.
//!
//! Release builds compile none of this: [`is_local_only`] is a constant
//! `false` there and nothing can register a board.

use ed25519_dalek::VerifyingKey;

/// The "Sample (local only)" badge for a local-only board (board selector,
/// top bar); nothing for any other board. Release builds render nothing and
/// contain no badge markup.
#[cfg(debug_assertions)]
pub fn local_only_badge(
    owner_vk: &VerifyingKey,
    testid: &'static str,
    class: &'static str,
) -> dioxus::prelude::Element {
    use dioxus::prelude::*;
    if !is_local_only(owner_vk) {
        return rsx! {};
    }
    rsx! {
        span {
            "data-testid": testid,
            class,
            title: "This board exists only in this tab and is never synced to Freenet.",
            "Sample (local only)"
        }
    }
}

#[cfg(not(debug_assertions))]
#[inline(always)]
pub fn local_only_badge(
    _owner_vk: &VerifyingKey,
    _testid: &'static str,
    _class: &'static str,
) -> dioxus::prelude::Element {
    dioxus::prelude::VNode::empty()
}

#[cfg(debug_assertions)]
thread_local! {
    static LOCAL_ONLY: std::cell::RefCell<std::collections::HashSet<VerifyingKey>> =
        std::cell::RefCell::new(std::collections::HashSet::new());
}

/// Whether the board owned by `owner_vk` must stay out of the network and the
/// delegate.
#[cfg(debug_assertions)]
pub fn is_local_only(owner_vk: &VerifyingKey) -> bool {
    LOCAL_ONLY.with(|set| set.borrow().contains(owner_vk))
}

/// Release builds have no local-only boards.
#[cfg(not(debug_assertions))]
#[inline(always)]
pub fn is_local_only(_owner_vk: &VerifyingKey) -> bool {
    false
}

/// Registers `owner_vk` as local-only. Call it BEFORE the board enters `ROOMS`,
/// so no sync pass can see the board unregistered.
#[cfg(debug_assertions)]
pub fn mark_local_only(owner_vk: VerifyingKey) {
    LOCAL_ONLY.with(|set| {
        set.borrow_mut().insert(owner_vk);
    });
}

#[cfg(all(test, debug_assertions))]
mod tests {
    use super::*;

    #[test]
    fn a_registered_board_is_local_only() {
        let vk = ed25519_dalek::SigningKey::from_bytes(&[0x5a; 32]).verifying_key();
        let other = ed25519_dalek::SigningKey::from_bytes(&[0x5b; 32]).verifying_key();
        assert!(!is_local_only(&vk));
        mark_local_only(vk);
        assert!(is_local_only(&vk));
        assert!(!is_local_only(&other));
    }
}
