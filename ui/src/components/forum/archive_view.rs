//! Phase 6 in the forum: what readers see of a board's archives, and the
//! admin view's archive section.
//!
//! - A category's list asks for its segments ([`crate::archive::want`]) and
//!   says how many archived threads it shows, or that some are still being
//!   fetched.
//! - A permalink to a thread the room pruned finds its category in the
//!   archives' headers, asks for it, and shows that it is loading.
//! - The admin view lists every archive this client holds (threads,
//!   segments, sealed ones, tombstones, ignored batches and why), the
//!   archivists and their grants, the archivist's last run, and offers
//!   Archive now to the owner and granted archivists.

use dioxus::prelude::*;
use freetalk_archive_core::Ignored;
use freetalk_index_core::Key;
use river_core::room_state::message::MessageId;

use super::BoardView;
use crate::archive::runner::ARCHIVE_STATUS;
use crate::archive::SlotSource;

/// The category a post is filed under (walking up its parents).
pub fn category_of(board: &BoardView, id: &MessageId) -> Option<MessageId> {
    let mut cur = board.find(id)?;
    for _ in 0..64 {
        if cur.is_category() {
            return Some(cur.id.clone());
        }
        cur = board.find(cur.parent.as_ref()?)?;
    }
    None
}

/// Under a category's list: asks for its archived segments and says what
/// the list includes from the archive.
#[component]
pub fn ArchiveNotice(board: BoardView, category: Option<MessageId>) -> Element {
    crate::archive::want(&board.owner_vk, category.clone());
    let Some(archives) = crate::archive::archives_for(&board.owner_vk) else {
        return rsx! {};
    };
    let listed = archives.threads_in(&category).len();
    if listed == 0 {
        return rsx! {};
    }
    let shown = board
        .posts_in(category.as_ref())
        .iter()
        .filter(|m| board.archived.contains(&m.id))
        .count();
    let missing = archives.missing_segments(&category);
    let text = if missing > 0 {
        format!(
            "{listed} archived {} listed; fetching {missing} archive {} from the network…",
            if listed == 1 { "thread" } else { "threads" },
            if missing == 1 { "segment" } else { "segments" }
        )
    } else {
        format!(
            "Includes {shown} {} from the board's archive (pruned from the board, kept as signed copies).",
            if shown == 1 { "thread" } else { "threads" }
        )
    };
    rsx! {
        p {
            "data-testid": "archive-notice",
            "data-state": if missing > 0 { "loading" } else { "loaded" },
            class: "my-3 px-3 py-2 rounded-xl border border-border bg-surface text-xs text-text-muted",
            "🗄 {text}"
        }
    }
}

/// A permalink to something the room does not hold: if an archive lists
/// it, ask for its category and say so.
#[component]
pub fn ArchivedPostLoading(board: BoardView, post: MessageId) -> Element {
    let Some(archives) = crate::archive::archives_for(&board.owner_vk) else {
        return rsx! {};
    };
    let Some(category) = archives.locate(&post).or_else(|| archives.holder_of(&post)) else {
        return rsx! {};
    };
    crate::archive::want(&board.owner_vk, category);
    rsx! {
        p {
            "data-testid": "forum-post-archive-loading",
            class: "text-center text-sm text-text-muted my-3",
            "🗄 This post was pruned from the board; loading it from the archive…"
        }
    }
}

fn ignored_text(i: &Ignored) -> &'static str {
    match i {
        Ignored::NotAuthorized => "not an archivist",
        Ignored::Revoked => "written after the archivist's grant was revoked",
        Ignored::Waiting => "waiting for an earlier batch",
        Ignored::OverCap => "over the segment's cap",
    }
}

/// The admin view's archive section.
#[component]
pub fn ArchiveAdmin() -> Element {
    let Some(board) = super::current_board() else {
        return rsx! {};
    };
    if !board.is_admin {
        return rsx! {};
    }
    let archives = crate::archive::archives_for(&board.owner_vk);
    let ix = crate::board_index::index_for(&board.owner_vk);
    let status = match ARCHIVE_STATUS.try_read() {
        Ok(m) => m.get(&board.owner_vk).cloned(),
        Err(_) => {
            crate::util::signal_guard::schedule_nudge();
            None
        }
    };
    let names = super::audit::member_names(&board.owner_vk).unwrap_or_default();
    let name_of = |k: &Key| {
        if k.0 == board.owner_vk {
            return "the owner".to_string();
        }
        names
            .get(k.0.as_bytes())
            .cloned()
            .unwrap_or_else(|| bs58::encode(k.0.as_bytes()).into_string()[..8].to_string())
    };
    let category_name = |c: &Option<MessageId>| match c {
        None => "Board root".to_string(),
        Some(id) => board
            .find(id)
            .map(|m| m.title.clone())
            .unwrap_or_else(|| format!("category {}", super::id_string(id))),
    };
    let me = board.self_vk.map(Key);
    let may_archive = board.is_owner
        || me.is_some_and(|k| {
            ix.as_ref()
                .is_some_and(|ix| ix.view.archivist_grant(&k).is_some())
        });
    let archivists: Vec<(String, String, bool)> = ix
        .as_ref()
        .map(|ix| {
            ix.view
                .archivists
                .iter()
                .map(|(id, a)| {
                    (
                        super::index_panel::short(id),
                        name_of(&a.key),
                        !a.revoked.is_empty(),
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    struct Row {
        testid: String,
        label: String,
        detail: String,
        ignored: Vec<(String, String, String)>,
    }
    let rows: Vec<Row> = archives
        .as_ref()
        .map(|a| {
            a.slots
                .iter()
                .map(|((c, seg), s)| {
                    let v = &s.view;
                    let label = if *seg == 0 {
                        format!("{}: index", category_name(c))
                    } else {
                        format!("{}: segment {seg}", category_name(c))
                    };
                    let mut parts = Vec::new();
                    if *seg == 0 {
                        let live = v.headers.values().filter(|h| !h.removed).count();
                        let removed = v.headers.len() - live;
                        parts.push(if v.headers.is_empty() {
                            "empty".to_string()
                        } else {
                            format!("{live} threads")
                        });
                        if removed > 0 {
                            parts.push(format!("{removed} purged"));
                        }
                    } else {
                        parts.push(format!(
                            "{} messages, {} KiB",
                            s.state.messages.len(),
                            v.used_bytes / 1024
                        ));
                        if let Some(next) = v.sealed {
                            parts.push(format!("sealed, continues in segment {next}"));
                        }
                        if !v.tombstones.is_empty() {
                            parts.push(format!("{} tombstoned", v.tombstones.len()));
                        }
                        if s.state
                            .messages
                            .values()
                            .any(|m| m.message.content.is_private())
                        {
                            parts.push("sealed with the room's secret".to_string());
                        }
                    }
                    match s.source {
                        SlotSource::Local => parts.push("local example".into()),
                        SlotSource::Network {
                            on_network,
                            unconfirmed,
                            push_failures,
                        } => {
                            if on_network == Some(false) {
                                parts.push("not on the network yet".into());
                            }
                            if unconfirmed > 0 {
                                parts.push(format!(
                                    "{unconfirmed} unconfirmed ({push_failures} retries)"
                                ));
                            }
                        }
                    }
                    let ignored = s
                        .ignored
                        .iter()
                        .filter(|(id, _)| !s.state.batches.contains_key(*id))
                        .map(|(id, why)| {
                            (
                                super::index_panel::short(id),
                                ignored_text(why).to_string(),
                                format!("{why:?}"),
                            )
                        })
                        .collect();
                    let cat_id = c.as_ref().map(super::id_string).unwrap_or("root".into());
                    Row {
                        testid: format!("archive-slot-{cat_id}-{seg}"),
                        label,
                        detail: parts.join(" · "),
                        ignored,
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    let run_text = status.map(|s| match s.error {
        Some(e) => format!("Last run failed: {e}"),
        None => format!(
            "Last run archived {} {} ({} messages), tombstoned {}, sealed {} {}.",
            s.threads,
            if s.threads == 1 { "thread" } else { "threads" },
            s.messages,
            s.tombstones,
            s.sealed,
            if s.sealed == 1 { "segment" } else { "segments" }
        ),
    });
    let owner = board.owner_vk;
    rsx! {
        section { "data-testid": "archive-admin", class: "space-y-2",
            h2 { class: "text-lg font-semibold text-text", "Archive" }
            p { class: "text-sm text-text-muted",
                "Before the board prunes old threads, the owner's and archivists' clients copy them, signed as they were, into archive contracts: one index and numbered segments per category. Readers see them beside the board."
            }
            if may_archive {
                div { class: "flex items-center gap-3",
                    button {
                        "data-testid": "archive-now-button",
                        class: "px-3 py-1.5 rounded-lg bg-accent text-white text-sm",
                        onclick: move |_| crate::archive::runner::archive_now(owner),
                        "Archive now"
                    }
                    if let Some(t) = run_text {
                        span { "data-testid": "archive-status", class: "text-xs text-text-muted", "{t}" }
                    }
                }
            } else {
                p { "data-testid": "archive-not-archivist", class: "text-xs text-text-muted",
                    "This device does not archive this board: the owner grants archivists in the board index."
                }
            }
            div { "data-testid": "archive-archivists", class: "bg-surface rounded-lg p-3 space-y-1",
                p { class: "text-sm font-medium text-text", "Archivists" }
                p { class: "text-xs text-text-muted", "The owner, and every admin through an owner-signed grant." }
                for (id, name, revoked) in archivists {
                    div { key: "{id}", "data-testid": "archive-archivist-item", "data-revoked": "{revoked}", class: "text-sm text-text",
                        if revoked {
                            "{name}: grant revoked (batches after the owner's frontier are ignored)"
                        } else {
                            "{name}: granted"
                        }
                    }
                }
            }
            if rows.is_empty() {
                p { "data-testid": "archive-empty", class: "text-sm text-text-muted", "No archives yet." }
            }
            for row in rows {
                div { key: "{row.testid}", "data-testid": "{row.testid}", class: "bg-surface rounded-lg p-3 text-sm",
                    p { class: "font-medium text-text", "{row.label}" }
                    p { "data-testid": "archive-slot-detail", class: "text-xs text-text-muted", "{row.detail}" }
                    for (id, text, code) in row.ignored {
                        p { key: "{id}", "data-testid": "archive-ignored-item", "data-reason": "{code}", class: "text-xs text-red-500",
                            "Ignored batch {id}: {text}"
                        }
                    }
                }
            }
        }
    }
}
