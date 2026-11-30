//! Permalinks to posts and replies.
//!
//! A post is `#/board/<board>/post/<post>`; a reply is the post's route with
//! `/reply/<reply>` appended, which opens the post, scrolls to the reply and
//! highlights it (`routes::Route::PostReply`). The copied link is the share
//! form River already recognises (`util::share_link`):
//! `https://freenet.org/open#<web app>/#/board/...`, with `?room=<board>`
//! before the fragment on a public board, so a reader who is not a member
//! opens the read-only view (`public_board.rs` reads the fragment).
//!
//! Inside a post, a permalink is written as a relative link
//! (`[wrote](#/board/...)`, see `quote.rs`). Rendered markdown opens links
//! in a new tab, so [`install_permalink_click_interceptor`] catches clicks on
//! those and navigates in place through [`PERMALINK_REQUEST`].

use dioxus::prelude::*;
use ed25519_dalek::VerifyingKey;
use river_core::room_state::message::MessageId;

/// FreeTalk's web container: the app a copied permalink opens.
const WEB_APP: &str = include_str!("../../../../published-contract/contract-id.txt");

/// Where a permalink points.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Permalink {
    pub board: VerifyingKey,
    pub post: MessageId,
    /// A reply in the post's thread, scrolled to and highlighted
    pub reply: Option<MessageId>,
}

/// A permalink clicked inside a post, for whichever view is mounted (the
/// forum router or the public board view) to open. Written in a deferred
/// context; the reader clears it.
pub static PERMALINK_REQUEST: GlobalSignal<Option<Permalink>> = Global::new(|| None);

fn board_id(vk: &VerifyingKey) -> String {
    bs58::encode(vk.as_bytes()).into_string()
}

impl Permalink {
    pub fn new(board: VerifyingKey, post: MessageId, reply: Option<MessageId>) -> Self {
        // A link to the post itself is the post's, not a "reply" to it.
        let reply = reply.filter(|r| *r != post);
        Self { board, post, reply }
    }

    /// The router path: `/board/<b>/post/<p>[/reply/<r>]`.
    pub fn route(&self) -> String {
        let mut route = format!(
            "/board/{}/post/{}",
            board_id(&self.board),
            super::id_string(&self.post)
        );
        if let Some(reply) = &self.reply {
            route.push_str("/reply/");
            route.push_str(&super::id_string(reply));
        }
        route
    }

    /// The in-app link written into quotes: `#<route>`.
    pub fn fragment(&self) -> String {
        format!("#{}", self.route())
    }

    /// The link to copy and share. `public` adds `?room=`, so the link opens
    /// the read-only view for anyone who is not a member.
    pub fn share_url(&self, public: bool) -> String {
        let room = if public {
            format!(
                "?{}={}",
                crate::public_room::ROOM_PARAM,
                crate::public_room::owner_key_b58(&self.board)
            )
        } else {
            String::new()
        };
        format!(
            "https://freenet.org/open#{}/{room}{}",
            WEB_APP.trim(),
            self.fragment()
        )
    }

    /// Parse a route or fragment (`/board/...` or `#/board/...`). Anything
    /// else, including a trailing segment, is `None`.
    pub fn parse(link: &str) -> Option<Self> {
        let path = link.strip_prefix('#').unwrap_or(link);
        let parts: Vec<&str> = path.strip_prefix('/')?.split('/').collect();
        let (board, post, reply) = match parts.as_slice() {
            ["board", b, "post", p] => (*b, *p, None),
            ["board", b, "post", p, "reply", r] => (*b, *p, Some(*r)),
            _ => return None,
        };
        let bytes: [u8; 32] = bs58::decode(board).into_vec().ok()?.try_into().ok()?;
        let board = VerifyingKey::from_bytes(&bytes).ok()?;
        let post = super::parse_id(post)?;
        let reply = match reply {
            Some(r) => Some(super::parse_id(r)?),
            None => None,
        };
        Some(Self::new(board, post, reply))
    }
}

/// The permalink of a post or reply on `board`: a reply links to the post
/// whose thread it is in (its chain of parents up to the first one that is
/// not a reply), with itself as the anchor.
pub fn permalink_for(board: &super::BoardView, id: &MessageId) -> Permalink {
    let mut post = id.clone();
    let mut seen = vec![post.clone()];
    while let Some(parent) = board
        .find(&post)
        .and_then(|m| m.parent.as_ref())
        .and_then(|p| board.find(p))
        .filter(|p| !p.is_category())
    {
        if seen.contains(&parent.id) {
            break; // a parent cycle
        }
        post = parent.id.clone();
        seen.push(post.clone());
    }
    Permalink::new(board.owner_vk, post, Some(id.clone()))
}

/// The page's own fragment as a permalink, if it is one.
pub fn current_fragment() -> Option<Permalink> {
    #[cfg(target_arch = "wasm32")]
    {
        let hash = web_sys::window()?.location().hash().ok()?;
        Permalink::parse(&hash)
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        None
    }
}

/// Drop the page's fragment (the public view's Close: the router must not
/// open the post of a board the reader is not a member of).
pub fn clear_fragment() {
    #[cfg(target_arch = "wasm32")]
    {
        let Some(window) = web_sys::window() else {
            return;
        };
        let location = window.location();
        let url = format!(
            "{}{}",
            location.pathname().unwrap_or_default(),
            location.search().unwrap_or_default()
        );
        if let Ok(history) = window.history() {
            let _ = history.replace_state_with_url(&wasm_bindgen::JsValue::NULL, "", Some(&url));
        }
    }
}

/// Install (once per page) a document-level click listener that opens
/// permalinks written in posts in place, rather than in the new tab rendered
/// markdown asks for, and keeps footnote links inside their post.
pub fn install_permalink_click_interceptor() {
    #[cfg(target_arch = "wasm32")]
    imp::install();
}

#[cfg(target_arch = "wasm32")]
mod imp {
    use super::{Permalink, PERMALINK_REQUEST};
    use std::sync::atomic::{AtomicBool, Ordering};
    use wasm_bindgen::prelude::*;
    use wasm_bindgen::JsCast;

    static INSTALLED: AtomicBool = AtomicBool::new(false);

    pub fn install() {
        if INSTALLED
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return;
        }
        let cb = Closure::wrap(Box::new(move |evt: web_sys::Event| {
            if let Some(me) = evt.dyn_ref::<web_sys::MouseEvent>() {
                // Modified clicks keep the browser's behaviour (new tab, ...).
                if me.button() != 0
                    || me.ctrl_key()
                    || me.meta_key()
                    || me.shift_key()
                    || me.alt_key()
                {
                    return;
                }
            }
            let Some(el) = evt
                .target()
                .and_then(|t| t.dyn_into::<web_sys::Node>().ok())
                .and_then(|n| match n.dyn_ref::<web_sys::Element>() {
                    Some(e) => Some(e.clone()),
                    None => n.parent_element(),
                })
            else {
                return;
            };
            // Only links rendered from markdown (they open in a new tab); the
            // router's own links handle themselves.
            let Ok(Some(anchor)) = el.closest("a[target=\"_blank\"]") else {
                return;
            };
            let Some(href) = anchor.get_attribute("href") else {
                return;
            };
            if let Some(link) = Permalink::parse(&href) {
                evt.prevent_default();
                crate::util::defer(move || {
                    *PERMALINK_REQUEST.write() = Some(link);
                });
            } else if let Some(id) = href.strip_prefix("#user-content-") {
                // A footnote: scroll within its own post, never navigate.
                evt.prevent_default();
                let target = anchor
                    .closest("[data-forum-body]")
                    .ok()
                    .flatten()
                    .and_then(|body| {
                        body.query_selector(&format!("[id=\"user-content-{}\"]", css_escape(id)))
                            .ok()
                            .flatten()
                    });
                if let Some(target) = target {
                    target.scroll_into_view();
                }
            }
        }) as Box<dyn FnMut(_)>);
        if let Some(document) = web_sys::window().and_then(|w| w.document()) {
            let _ = document.add_event_listener_with_callback("click", cb.as_ref().unchecked_ref());
        }
        cb.forget();
    }

    /// Keep only characters a footnote id can have, so the selector is valid.
    fn css_escape(id: &str) -> String {
        id.chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .collect()
    }
}

/// The copy-link button's label for `copied`.
pub fn copy_label(copied: bool) -> &'static str {
    if copied {
        "copied!"
    } else {
        "link"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use freenet_scaffold::util::FastHash;

    fn board() -> VerifyingKey {
        ed25519_dalek::SigningKey::from_bytes(&[9; 32]).verifying_key()
    }

    #[test]
    fn post_and_reply_links_roundtrip() {
        let post = MessageId(FastHash(-12345));
        let reply = MessageId(FastHash(678));
        for link in [
            Permalink::new(board(), post.clone(), None),
            Permalink::new(board(), post.clone(), Some(reply)),
        ] {
            assert_eq!(Permalink::parse(&link.route()), Some(link.clone()));
            assert_eq!(Permalink::parse(&link.fragment()), Some(link.clone()));
        }
    }

    #[test]
    fn a_reply_link_to_the_post_itself_is_the_posts() {
        let post = MessageId(FastHash(5));
        let link = Permalink::new(board(), post.clone(), Some(post.clone()));
        assert_eq!(link.reply, None);
        assert!(!link.route().contains("/reply/"));
    }

    #[test]
    fn routes_match_the_routers() {
        use super::super::routes::Route;
        let post = MessageId(FastHash(-7));
        let reply = MessageId(FastHash(8));
        let b = bs58::encode(board().as_bytes()).into_string();
        let link = Permalink::new(board(), post, Some(reply));
        let route: Route = link.route().parse().expect("the router parses a permalink");
        assert_eq!(
            route,
            Route::PostReply {
                board_id: b.clone(),
                post_id: "-7".into(),
                reply_id: "8".into()
            }
        );
        let post_only = Permalink::new(board(), MessageId(FastHash(-7)), None);
        let route: Route = post_only.route().parse().unwrap();
        assert_eq!(
            route,
            Route::Post {
                board_id: b,
                post_id: "-7".into()
            }
        );
    }

    #[test]
    fn a_reply_links_to_the_root_of_its_thread() {
        use super::super::tests::{board as board_of, msg};
        // 10: a category; 11: a post in it; 12: a reply; 13: a reply to 12;
        // 14: a root post; 15: a reply whose parent is gone.
        let b = board_of(vec![
            msg(10, None, true),
            msg(11, Some(10), false),
            msg(12, Some(11), false),
            msg(13, Some(12), false),
            msg(14, None, false),
            msg(15, Some(99), false),
        ]);
        let id = |h| MessageId(FastHash(h));
        let link = permalink_for(&b, &id(13));
        assert_eq!((link.post, link.reply), (id(11), Some(id(13))));
        assert_eq!(permalink_for(&b, &id(12)).post, id(11));
        let post = permalink_for(&b, &id(11));
        assert_eq!((post.post, post.reply), (id(11), None));
        assert_eq!(permalink_for(&b, &id(14)).reply, None);
        assert_eq!(permalink_for(&b, &id(15)).post, id(15));
    }

    #[test]
    fn anything_else_is_not_a_permalink() {
        let b = bs58::encode(board().as_bytes()).into_string();
        for bad in [
            String::new(),
            "#".into(),
            format!("#/board/{b}"),
            format!("#/board/{b}/post/"),
            format!("#/board/{b}/post/x"),
            format!("#/board/{b}/post/1/reply"),
            format!("#/board/{b}/post/1/reply/2/extra"),
            format!("#/board/{b}/admin"),
            "#/board/notakey/post/1".into(),
            "#user-content-fn-1".into(),
            "https://evil.example/#/board/x/post/1".into(),
        ] {
            assert_eq!(Permalink::parse(&bad), None, "{bad}");
        }
    }

    #[test]
    fn share_urls_are_share_links_river_opens_on_the_readers_node() {
        let link = Permalink::new(
            board(),
            MessageId(FastHash(3)),
            Some(MessageId(FastHash(4))),
        );
        for public in [false, true] {
            let url = link.share_url(public);
            assert!(url.starts_with("https://freenet.org/open#"), "{url}");
            assert!(url.ends_with(&link.fragment()), "{url}");
            assert_eq!(url.contains("?room="), public, "{url}");
            let target = crate::util::share_link::parse_share_link(&url)
                .unwrap_or_else(|| panic!("River's share-link rules refuse {url}"));
            assert!(
                target.local_path().ends_with(&link.fragment()),
                "the node path keeps the fragment: {}",
                target.local_path()
            );
        }
    }

    #[test]
    fn share_urls_carry_no_secret() {
        // A permalink names the board and the messages: public identifiers.
        // It must never carry an invitation or a key a reader could use.
        let url = Permalink::new(board(), MessageId(FastHash(3)), None).share_url(true);
        for secret in ["invitation", "secret", "signing", "authToken", "__sandbox"] {
            assert!(!url.contains(secret), "{url}");
        }
    }
}
