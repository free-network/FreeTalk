//! About FreeTalk: a build identity two people can compare to tell whether
//! they run the same build, opened from the status bar.
//!
//! The identity is the git commit, the build time, FreeTalk's web app
//! contract, and the code hashes of the WASM this build embeds: River's room
//! contract and chat delegate (which decide every board's and identity's
//! keys) and the board index contract with its protocol. Two builds with the
//! same identity line read and write the same contracts.

use dioxus::prelude::*;

/// The app's web container contract (`published-contract/contract-id.txt`).
const WEB_APP: &str = include_str!("../../../../published-contract/contract-id.txt");

/// Whether the About dialog is open. Written from `defer`.
pub static ABOUT_OPEN: GlobalSignal<bool> = Global::new(|| false);

#[derive(Clone, PartialEq, Debug)]
pub struct BuildIdentity {
    pub commit: String,
    pub built: String,
    pub web_app: String,
    pub room_contract: String,
    pub chat_delegate: String,
    pub index_protocol: u16,
    pub index_contract: String,
}

fn code_hash(code: &[u8]) -> String {
    freenet_stdlib::prelude::CodeHash::from_code(code).to_string()
}

/// This build's identity.
pub fn build_identity() -> BuildIdentity {
    let protocol = crate::board_index::protocol::CURRENT_PROTOCOL;
    BuildIdentity {
        commit: env!("GIT_COMMIT_HASH").to_string(),
        built: crate::util::BUILD_TIMESTAMP_ISO.to_string(),
        web_app: WEB_APP.trim().to_string(),
        room_contract: code_hash(crate::constants::ROOM_CONTRACT_WASM),
        chat_delegate: code_hash(crate::constants::CHAT_DELEGATE_WASM),
        index_protocol: protocol,
        index_contract: crate::board_index::protocol::code_for(protocol)
            .map(code_hash)
            .unwrap_or_default(),
    }
}

/// The first `n` characters of an id, for the one-line form.
fn short(id: &str, n: usize) -> &str {
    match id.char_indices().nth(n) {
        Some((i, _)) => &id[..i],
        None => id,
    }
}

impl BuildIdentity {
    /// One line to compare and paste into a bug report.
    pub fn line(&self) -> String {
        format!(
            "FreeTalk {} built {} · web {} · room {} · delegate {} · index p{} {}",
            short(&self.commit, 12),
            self.built,
            short(&self.web_app, 8),
            short(&self.room_contract, 8),
            short(&self.chat_delegate, 8),
            self.index_protocol,
            short(&self.index_contract, 8),
        )
    }

    /// Every field, labelled, one per line (what Copy copies).
    pub fn details(&self) -> String {
        format!(
            "{}\ncommit: {}\nbuilt: {}\nweb app contract: {}\nroom contract code: {}\nchat delegate code: {}\nboard index protocol {} code: {}",
            self.line(),
            self.commit,
            self.built,
            self.web_app,
            self.room_contract,
            self.chat_delegate,
            self.index_protocol,
            self.index_contract,
        )
    }
}

/// Always mounted; renders while [`ABOUT_OPEN`].
#[component]
pub fn AboutModal() -> Element {
    let mut copied = use_signal(|| false);
    crate::util::signal_guard::anchor();
    let open = match ABOUT_OPEN.try_read() {
        Ok(o) => *o,
        Err(_) => {
            crate::util::signal_guard::schedule_nudge();
            false
        }
    };
    if !open {
        return rsx! {};
    }
    let id = build_identity();
    let close = move || {
        copied.set(false);
        crate::util::defer(|| *ABOUT_OPEN.write() = false);
    };
    let rows = [
        ("Commit", id.commit.clone(), "about-commit"),
        ("Built", id.built.clone(), "about-built"),
        ("Web app contract", id.web_app.clone(), "about-web-app"),
        (
            "Room contract code",
            id.room_contract.clone(),
            "about-room-contract",
        ),
        (
            "Chat delegate code",
            id.chat_delegate.clone(),
            "about-chat-delegate",
        ),
        (
            "Board index",
            format!("protocol {} · {}", id.index_protocol, id.index_contract),
            "about-board-index",
        ),
    ];
    rsx! {
        div {
            class: "fixed inset-0 bg-black/50 flex items-center justify-center z-50",
            onclick: {
                let mut close = close;
                move |_| close()
            },
            div {
                "data-testid": "about-modal",
                class: "bg-panel rounded-xl shadow-xl w-full max-w-lg mx-4 p-6 space-y-4",
                onclick: move |e| e.stop_propagation(),
                div { class: "flex items-center justify-between",
                    h2 { class: "text-lg font-semibold text-text", "About FreeTalk" }
                    button {
                        "data-testid": "about-close",
                        class: "p-2 rounded-lg text-text-muted hover:text-text",
                        "aria-label": "Close",
                        onclick: {
                            let mut close = close;
                            move |_| close()
                        },
                        "✕"
                    }
                }
                p { class: "text-sm text-text-muted",
                    "FreeTalk is a forum on Freenet, built on River. Two copies with the same build identity read and write the same contracts."
                }
                p {
                    "data-testid": "about-identity",
                    class: "font-mono text-xs break-all bg-surface rounded-lg p-2 text-text",
                    "{id.line()}"
                }
                dl { class: "grid grid-cols-[auto_1fr] gap-x-3 gap-y-1 text-xs",
                    for (label, value, testid) in rows {
                        div { key: "{testid}", class: "contents",
                            dt { class: "text-text-muted", "{label}" }
                            dd { "data-testid": "{testid}", class: "font-mono break-all text-text", "{value}" }
                        }
                    }
                }
                div { class: "flex justify-end gap-2",
                    button {
                        "data-testid": "about-copy",
                        class: "px-4 py-2 rounded-lg bg-accent hover:bg-accent-hover text-text-inverse text-sm",
                        onclick: {
                            let details = id.details();
                            move |_| {
                                crate::util::copy_to_clipboard(&details);
                                copied.set(true);
                            }
                        },
                        if copied() { "Copied" } else { "Copy build identity" }
                    }
                }
            }
        }
    }
}

/// The status bar's build link: the short identity, opening About.
#[component]
pub fn BuildInfoButton() -> Element {
    let id = build_identity();
    rsx! {
        button {
            "data-testid": "status-bar-about",
            class: "pr-2 whitespace-nowrap hover:text-text hover:underline",
            title: "About this build",
            onclick: move |_| crate::util::defer(|| *ABOUT_OPEN.write() = true),
            span { "data-testid": "status-bar-build-info",
                {"Built: "} {crate::components::room_list::format_build_time_local()}
            }
            span { class: "hidden sm:inline", " · {short(&id.commit, 7)}" }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_identity_names_every_contract_this_build_embeds() {
        let id = build_identity();
        assert!(!id.commit.is_empty());
        assert_eq!(id.web_app.len(), WEB_APP.trim().len());
        assert!(!id.room_contract.is_empty() && !id.chat_delegate.is_empty());
        assert_ne!(id.room_contract, id.chat_delegate);
        assert!(!id.index_contract.is_empty());
        let line = id.line();
        assert!(line.starts_with("FreeTalk "));
        assert!(line.contains(&format!("index p{}", id.index_protocol)));
        assert!(line.contains(short(&id.room_contract, 8)));
        assert!(id.details().contains(&id.chat_delegate));
        // Deterministic: the same build says the same thing.
        assert_eq!(build_identity(), id);
    }

    #[test]
    fn short_ids_cut_on_characters() {
        assert_eq!(short("abcdef", 3), "abc");
        assert_eq!(short("ab", 3), "ab");
    }
}
