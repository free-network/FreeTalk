//! The admin view's moderation log (phase 2): the board index's record DAG,
//! newest first, as who did what to which post, why, with which frontier,
//! and whether every client honors it. Also the hidden and trashed posts,
//! with Restore.

use std::collections::HashMap;

use crate::board_index::BoardIndex;
use crate::components::app::{CURRENT_ROOM, ROOMS};
use crate::util::display_name::display_nickname;
use dioxus::prelude::*;
use freetalk_index_core::{IndexBody, Key, ModAction, ReasonCode};
use river_core::room_state::member::MemberId;
use river_core::room_state::message::MessageId;

use super::index_panel::{describe_record_named, key_short, reason_text, short};
use super::BoardView;

pub fn reason_code_text(c: &ReasonCode) -> &'static str {
    match c {
        ReasonCode::Other => "Other",
        ReasonCode::Spam => "Spam",
        ReasonCode::OffTopic => "Off-topic",
        ReasonCode::Duplicate => "Duplicate",
        ReasonCode::Abuse => "Abuse",
        ReasonCode::Illegal => "Illegal content",
        ReasonCode::Resolved => "Resolved",
        ReasonCode::Housekeeping => "Housekeeping",
    }
}

/// What a moderation action does, in words; `post` and `category` name its
/// targets.
pub fn action_text(
    action: &ModAction,
    post: &dyn Fn(&MessageId) -> String,
    category: &dyn Fn(&Option<MessageId>) -> String,
) -> String {
    match action {
        ModAction::Pin { post: p } => format!("Pin {}", post(p)),
        ModAction::Unpin { post: p } => format!("Unpin {}", post(p)),
        ModAction::Announce { post: p } => format!("Announce {}", post(p)),
        ModAction::Unannounce { post: p } => format!("End the announcement of {}", post(p)),
        ModAction::Close { post: p, pages, .. } if !pages.is_empty() => format!(
            "Close {} (its frontier on {} records)",
            post(p),
            pages.len() + 1
        ),
        ModAction::Close {
            post: p, frontier, ..
        } => format!(
            "Close {} ({} {} counted)",
            post(p),
            frontier.len(),
            if frontier.len() == 1 {
                "reply"
            } else {
                "replies"
            }
        ),
        ModAction::Reopen { post: p } => format!("Reopen {}", post(p)),
        ModAction::Move { post: p, to } => format!("Move {} to {}", post(p), category(to)),
        ModAction::Merge { post: p, into } => format!("Merge {} into {}", post(p), post(into)),
        ModAction::Split {
            post: p,
            to,
            sealed_title: Some(_),
            ..
        } => format!(
            "Split {} off, with a title sealed to the board's members, in {}",
            post(p),
            category(to)
        ),
        ModAction::Split {
            post: p, to, title, ..
        } => format!(
            "Split {} off as \u{201C}{title}\u{201D} in {}",
            post(p),
            category(to)
        ),
        ModAction::Hide { post: p } => format!("Hide {}", post(p)),
        ModAction::Trash { post: p } => format!("Trash {}", post(p)),
        ModAction::Restore { post: p } => format!("Restore {}", post(p)),
        ModAction::Retitle {
            post: p,
            sealed_title: Some(_),
            ..
        } => format!(
            "Retitle {} (the title is sealed to the board's members)",
            post(p)
        ),
        ModAction::Retitle { post: p, title, .. } => {
            format!("Retitle {} as \u{201C}{title}\u{201D}", post(p))
        }
        ModAction::Notice {
            post: p,
            text,
            sealed_text: None,
            ..
        } if text.is_empty() => {
            format!("Withdraw the notice for {}", post(p))
        }
        ModAction::Notice {
            post: p,
            category: c,
            ..
        } => format!("Purge notice for {} in {}", post(p), category(c)),
        ModAction::Approve { post: p } => format!("Approve {}", post(p)),
        ModAction::Reject { post: p } => format!("Reject {}", post(p)),
    }
}

/// A warning or suspension note, in words (phase 3); `who` names a key.
pub fn member_action_text(
    action: &freetalk_index_core::MemberAction,
    who: &dyn Fn(&Key) -> String,
) -> String {
    use freetalk_index_core::MemberAction;
    match action {
        MemberAction::Warn { member } => format!("Warn {}", who(member)),
        MemberAction::Suspend { member, until } => {
            format!("Suspend {} until {}", who(member), date_text(*until))
        }
        MemberAction::Lift { member } => format!("Lift the suspension of {}", who(member)),
    }
}

/// A unix time in seconds as a UTC date (suspension ends).
pub fn date_text(secs: u64) -> String {
    i64::try_from(secs)
        .ok()
        .and_then(|s| chrono::DateTime::from_timestamp(s, 0))
        .map(|d| d.format("%Y-%m-%d").to_string())
        .unwrap_or_else(|| "a date far away".into())
}

/// What a report's resolution did, in words (phase 3).
pub fn report_action_text(a: &freetalk_index_core::ReportAction) -> &'static str {
    use freetalk_index_core::ReportAction;
    match a {
        ReportAction::NoAction => "no action",
        ReportAction::Hidden => "post hidden",
        ReportAction::Trashed => "post trashed",
        ReportAction::Warned => "author warned",
        ReportAction::Suspended => "author suspended",
        ReportAction::Banned => "author banned",
        ReportAction::Other => "other action",
    }
}

/// One line of the moderation log.
#[derive(Clone, PartialEq, Debug)]
pub struct LogRow {
    pub id: String,
    pub who: String,
    pub what: String,
    /// Reason code and text, for moderation records.
    pub reason: Option<String>,
    /// The frontier a close or a revocation carries, in words.
    pub frontier: Option<String>,
    /// `None`: in effect; else why every client ignores it.
    pub ignored: Option<String>,
    pub pending: bool,
    pub moderation: bool,
    /// Leftovers: consecutive records by one signer that say the same (a
    /// burst of concurrent records, a run of folds) are one row; this many.
    pub count: usize,
}

/// The log rows, newest first (reverse topological order).
pub fn log_rows(
    ix: &BoardIndex,
    board: &BoardView,
    names: &HashMap<[u8; 32], String>,
    open: &dyn Fn(&freetalk_index_core::ModReason) -> freetalk_index_core::ModReason,
) -> Vec<LogRow> {
    let who = |k: &Key| {
        names
            .get(k.0.as_bytes())
            .cloned()
            .unwrap_or_else(|| format!("key {}", key_short(k)))
    };
    let post = |p: &MessageId| post_label(board, p);
    let verdicts = board.moderation.view.as_ref().map(|v| &v.verdicts);
    let mut rows: Vec<LogRow> = ix
        .state
        .topological()
        .iter()
        .filter_map(|id| {
            let r = ix.state.records().get(id)?;
            let pending = ix.view.pending.contains(id);
            let (reason, frontier, ignored, moderation) = match &r.body {
                IndexBody::Moderate { action, reason } => {
                    let reason = &open(reason);
                    let text = if reason.text.is_empty() {
                        reason_code_text(&reason.code).to_string()
                    } else {
                        format!("{}: {}", reason_code_text(&reason.code), reason.text)
                    };
                    let frontier = match action {
                        ModAction::Close {
                            frontier, pages, ..
                        } => {
                            // Leftovers: a paged close counts its pages too.
                            let paged: usize = pages
                                .iter()
                                .filter_map(|p| match ix.state.records().get(p).map(|r| &r.body) {
                                    Some(IndexBody::ReplyPage { entries }) => Some(entries.len()),
                                    _ => None,
                                })
                                .sum();
                            let n = frontier.len() + paged;
                            Some(format!(
                                "{n} {} counted{}",
                                if n == 1 { "reply" } else { "replies" },
                                if pages.is_empty() {
                                    String::new()
                                } else {
                                    format!(
                                        ", on {} {}",
                                        pages.len() + 1,
                                        "records (the close and its pages)"
                                    )
                                }
                            ))
                        }
                        _ => None,
                    };
                    let ignored = match verdicts.and_then(|v| v.get(id)) {
                        Some(Err(reason)) => Some(reason_text(reason)),
                        _ => None,
                    };
                    (Some(text), frontier, ignored, true)
                }
                IndexBody::Member { reason, .. } | IndexBody::Resolve { reason, .. } => {
                    let reason = &open(reason);
                    let text = if reason.text.is_empty() {
                        reason_code_text(&reason.code).to_string()
                    } else {
                        format!("{}: {}", reason_code_text(&reason.code), reason.text)
                    };
                    let ignored = ix.view.ignored.get(id).map(reason_text);
                    (Some(text), None, ignored, true)
                }
                body => {
                    let frontier = body.frontier().map(|f| {
                        let n = f.entries.len();
                        format!(
                            "{n} {} of the revoked principal before it{}",
                            if n == 1 { "record" } else { "records" },
                            if f.pages.is_empty() {
                                String::new()
                            } else {
                                format!(", {} pages", f.pages.len())
                            }
                        )
                    });
                    let ignored = ix.view.ignored.get(id).map(reason_text);
                    (None, frontier, ignored, false)
                }
            };
            Some(LogRow {
                id: short(id),
                who: who(&r.signer),
                what: describe_record_named(ix, names, &r.body, &post, &|c: &MessageId| {
                    board
                        .find(c)
                        .filter(|m| m.is_category())
                        .map(|m| m.title.clone())
                }),
                reason,
                frontier,
                ignored,
                pending,
                moderation,
                count: 1,
            })
        })
        .collect();
    rows.reverse();
    collapse_runs(rows)
}

/// Rows in a run at least this long collapse into one.
const RUN: usize = 3;

/// Collapses runs of consecutive rows by one signer saying the same thing
/// (a burst, folds) into their first row with a count; its ignored note
/// says how many of the run are ignored and why.
pub fn collapse_runs(rows: Vec<LogRow>) -> Vec<LogRow> {
    let mut out: Vec<LogRow> = Vec::new();
    let mut i = 0;
    while i < rows.len() {
        let mut j = i + 1;
        while j < rows.len() && rows[j].who == rows[i].who && rows[j].what == rows[i].what {
            j += 1;
        }
        if j - i < RUN {
            out.extend(rows[i..j].iter().cloned());
        } else {
            let run = &rows[i..j];
            let mut row = run[0].clone();
            row.count = run.len();
            let ignored: Vec<&String> = run.iter().filter_map(|r| r.ignored.as_ref()).collect();
            row.ignored = ignored
                .first()
                .map(|why| format!("{} of these {}: {why}", ignored.len(), run.len()));
            row.reason = None;
            row.pending = run.iter().any(|r| r.pending);
            out.push(row);
        }
        i = j;
    }
    out
}

/// A post's title for the log: its thread title, the start of a reply, or
/// its id when this client does not show it.
pub fn post_label(board: &BoardView, p: &MessageId) -> String {
    let found = board.find(p).cloned().or_else(|| {
        board
            .moderation
            .removed
            .iter()
            .find(|r| &r.message.id == p)
            .map(|r| r.message.clone())
    });
    match found {
        Some(m) if !m.title.trim().is_empty() => format!("\u{201C}{}\u{201D}", m.title),
        Some(m) => {
            let (excerpt, cut) = super::message_card::truncate(&m.text, 1, 40);
            format!(
                "reply \u{201C}{excerpt}{}\u{201D}",
                if cut { "…" } else { "" }
            )
        }
        None => format!("post {}", super::id_string(p)),
    }
}

/// Member names by key bytes, for the log and the panel.
pub fn member_names(owner: &ed25519_dalek::VerifyingKey) -> Option<HashMap<[u8; 32], String>> {
    let rooms = match ROOMS.try_read() {
        Ok(r) => r,
        Err(_) => {
            crate::util::signal_guard::schedule_nudge();
            return None;
        }
    };
    let room = rooms.map.get(owner)?;
    let state = &room.room_state;
    let name = |vk: &ed25519_dalek::VerifyingKey| {
        state
            .member_info
            .canonical(MemberId::from(vk))
            .map(|i| display_nickname(&i.member_info.preferred_nickname, &room.secrets))
    };
    Some(
        state
            .members
            .members
            .iter()
            .map(|m| m.member.member_vk)
            .chain(std::iter::once(room.owner_vk))
            .filter_map(|vk| Some((vk.to_bytes(), name(&vk)?)))
            .collect(),
    )
}

/// The admin view's moderation log.
#[component]
pub fn ModerationLog() -> Element {
    let mut only_moderation = use_signal(|| true);
    // Leftovers: an index can hold thousands of records (a burst, folds),
    // so the log shows the newest LOG_PAGE and grows on request.
    let mut shown = use_signal(|| LOG_PAGE);
    crate::util::signal_guard::anchor();
    let key = match CURRENT_ROOM.try_read() {
        Ok(c) => c.owner_key,
        Err(_) => {
            crate::util::signal_guard::schedule_nudge();
            None
        }
    };
    let (Some(key), Some(board)) = (key, super::current_board()) else {
        return rsx! {};
    };
    let Some(ix) = crate::board_index::index_for(&key) else {
        return rsx! {};
    };
    let names = member_names(&key).unwrap_or_default();
    // Leftovers: a private board's sealed reasons, opened where this client
    // may (moderators), else said to be sealed.
    let (ring, secrets) = match ROOMS.try_read() {
        Ok(rooms) => rooms
            .map
            .get(&key)
            .map(|room| {
                (
                    room.signing_key().map(|sk| super::queue::keyring(&ix, sk)),
                    room.secrets.clone(),
                )
            })
            .unwrap_or_default(),
        Err(_) => {
            crate::util::signal_guard::schedule_nudge();
            Default::default()
        }
    };
    let open = |r: &freetalk_index_core::ModReason| {
        super::queue::shown_reason(r, ring.as_deref(), &secrets)
    };
    let mut rows: Vec<LogRow> = log_rows(&ix, &board, &names, &open)
        .into_iter()
        .filter(|r| !only_moderation() || r.moderation)
        .collect();
    let total = rows.len();
    rows.truncate(shown());
    let more = total.saturating_sub(rows.len());
    rsx! {
        section { "data-testid": "moderation-log", class: "space-y-3",
            div { class: "flex items-center justify-between gap-3",
                h2 { class: "text-lg font-semibold text-text", "Moderation log" }
                label { class: "flex items-center gap-2 text-sm text-text-muted",
                    input {
                        r#type: "checkbox",
                        "data-testid": "moderation-log-only-moderation",
                        checked: only_moderation(),
                        onchange: move |e| only_moderation.set(e.checked()),
                    }
                    "Moderation only"
                }
            }
            p { class: "text-sm text-text-muted",
                "Every record in the board index, newest first. Ignored records stay in the log; every client ignores them the same way."
            }
            if rows.is_empty() {
                p { "data-testid": "moderation-log-empty", class: "bg-surface rounded-lg p-4 text-text-muted", "Nothing yet." }
            }
            for row in rows {
                div {
                    key: "{row.id}",
                    "data-testid": "moderation-log-item-{row.id}",
                    "data-ignored": if row.ignored.is_some() { "true" } else { "false" },
                    class: if row.ignored.is_some() { "bg-surface rounded-lg p-3 opacity-70" } else { "bg-surface rounded-lg p-3" },
                    p { class: "text-text",
                        span { "data-testid": "moderation-log-what", "{row.what}" }
                    }
                    p { class: "text-xs text-text-muted",
                        span { "data-testid": "moderation-log-who", "by {row.who}" }
                        if row.count > 1 {
                            span { "data-testid": "moderation-log-count", " · {row.count} records like this, newest" }
                        }
                        " · record {row.id}"
                        if row.pending { " · waiting for its parents" }
                    }
                    if let Some(reason) = row.reason.clone() {
                        p { "data-testid": "moderation-log-reason", class: "text-xs text-text-muted", "Reason: {reason}" }
                    }
                    if let Some(f) = row.frontier.clone() {
                        p { "data-testid": "moderation-log-frontier", class: "text-xs text-text-muted", "Frontier: {f}" }
                    }
                    if let Some(why) = row.ignored.clone() {
                        p { "data-testid": "moderation-log-ignored", class: "text-xs text-danger", "Ignored: {why}" }
                    }
                }
            }
            if more > 0 {
                button {
                    "data-testid": "moderation-log-more",
                    class: "px-3 py-1.5 rounded-lg bg-surface hover:bg-surface-hover text-text text-sm",
                    onclick: move |_| shown += LOG_PAGE,
                    "Show {more.min(LOG_PAGE)} more of {more}"
                }
            }
        }
    }
}

/// Rows the moderation log shows at first, and adds per "Show more".
const LOG_PAGE: usize = 100;

/// Hidden and trashed posts, with Restore for whoever may.
#[component]
pub fn RemovedPosts() -> Element {
    let restoring = use_signal(|| None::<super::moderate::Pending>);
    let Some(board) = super::current_board() else {
        return rsx! {};
    };
    let removed = board.moderation.removed.clone();
    let can = super::moderate::Powers::of(&board);
    rsx! {
        section { "data-testid": "removed-posts", class: "space-y-3",
            h2 { class: "text-lg font-semibold text-text", "Hidden and trash" }
            p { class: "text-sm text-text-muted",
                "Hidden and trashed posts stay in the board's room; FreeTalk clients do not list them. Restoring puts them back."
            }
            if removed.is_empty() {
                p { "data-testid": "removed-posts-empty", class: "bg-surface rounded-lg p-4 text-text-muted", "Nothing hidden or trashed." }
            }
            for r in removed {
                {
                    let label = post_label(&board, &r.message.id);
                    let id = r.message.id_string();
                    let may = can.may_restore(&board, &r.message.id, r.trashed);
                    let post = r.message.id.clone();
                    rsx! {
                        div { key: "{id}", "data-testid": "removed-post-item-{id}", class: "bg-surface rounded-lg p-3 flex items-center justify-between gap-3",
                            div { class: "min-w-0",
                                p { class: "text-text truncate", "{label}" }
                                p { class: "text-xs text-text-muted",
                                    if r.trashed { "Trashed" } else { "Hidden" }
                                    " · by {r.message.author_name}"
                                    if r.replies > 0 { " · {r.replies} replies with it" }
                                }
                            }
                            if may {
                                button {
                                    "data-testid": "removed-post-restore",
                                    class: "px-3 py-1.5 rounded-lg bg-accent hover:bg-accent-hover text-text-inverse text-sm",
                                    onclick: {
                                        let mut restoring = restoring;
                                        let post = post.clone();
                                        move |_| restoring.set(Some(super::moderate::Pending::new(
                                            super::moderate::Act::Restore,
                                            post.clone(),
                                        )))
                                    },
                                    "Restore"
                                }
                            }
                        }
                    }
                }
            }
        }
        super::moderate::ModerateDialog { pending: restoring }
    }
}

/// The author of a post this client shows (or holds hidden).
pub fn author_of(board: &BoardView, p: &MessageId) -> Option<MemberId> {
    board.find(p).map(|m| m.author_id).or_else(|| {
        board
            .moderation
            .removed
            .iter()
            .find(|r| &r.message.id == p)
            .map(|r| r.message.author_id)
    })
}

#[cfg(all(test, debug_assertions))]
mod tests {
    use super::*;
    use crate::board_index::Source;

    /// The sample board's log: newest first, every moderation record with
    /// its reason, the close's frontier, and the four ignored records with
    /// why.
    #[test]
    fn the_sample_board_log_says_who_what_why_and_what_was_ignored() {
        let (room, ex) = crate::sample_board::build_sample_board_and_index();
        let ix = BoardIndex::new(room.owner_vk, ex.state.clone(), Source::Local);
        let dom = VirtualDom::new(|| rsx! {});
        let b = dom.in_scope(ScopeId::ROOT, || {
            crate::components::forum::board_view(&room, Some(&ix))
        });
        let names: HashMap<[u8; 32], String> = [
            (ex.owner.verifying_key().to_bytes(), "Owner".to_string()),
            (ex.helper.verifying_key().to_bytes(), "Carol".to_string()),
        ]
        .into();
        let rows = log_rows(&ix, &b, &names, &|r| r.clone());
        // Leftovers: runs collapse, but every record is counted.
        assert_eq!(rows.iter().map(|r| r.count).sum::<usize>(), ex.state.len());
        let moderation: Vec<&LogRow> = rows.iter().filter(|r| r.moderation).collect();
        assert!(moderation.iter().all(|r| r.reason.is_some() || r.count > 1));
        let close = moderation
            .iter()
            .find(|r| r.what.starts_with("Close \u{201C}Release schedule"))
            .expect("the close");
        assert_eq!(close.frontier.as_deref(), Some("2 replies counted"));
        assert_eq!(close.reason.as_deref(), Some("Resolved: Answered"));
        let ignored: Vec<&&LogRow> = moderation.iter().filter(|r| r.ignored.is_some()).collect();
        // Phase 2's four; phase 3's approval, warning, suspension and
        // resolution by signers without the authority; the leftovers'
        // burst row (six of it past the signer's bound).
        assert_eq!(ignored.len(), 9);
        let burst: Vec<&&LogRow> = moderation
            .iter()
            .filter(|r| r.count > 1 && r.what.starts_with("Unpin"))
            .collect();
        assert_eq!(
            burst.iter().map(|r| r.count).sum::<usize>(),
            freetalk_index_core::state::MAX_SIGNER_RECORDS + 6
        );
        assert!(burst.iter().any(|r| r
            .ignored
            .as_deref()
            .is_some_and(|i| i.starts_with("6 of these") && i.contains("signer's bound"))));
        let big = moderation
            .iter()
            .find(|r| r.what.starts_with("Close \u{201C}Megathread"))
            .expect("the paged close");
        assert_eq!(
            big.frontier.as_deref(),
            Some("1112 replies counted, on 2 records (the close and its pages)")
        );
        assert!(rows
            .iter()
            .any(|r| r.what.starts_with("Fold") && r.count >= 3));
        let scope = ignored
            .iter()
            .find(|r| r.who == "Carol")
            .expect("the helper's out-of-scope hide");
        assert!(scope.ignored.as_ref().unwrap().contains("hide posts"));
        assert!(
            ignored
                .iter()
                .filter(|r| r.ignored.as_ref().unwrap().starts_with("Revoked"))
                .count()
                == 4,
            "two of phase 2, and the revoked admin's warning and the revoked \
             trash moderator's resolution"
        );
        // Newest first: the last record written is the first row.
        assert_eq!(rows[0].id, short(ex.state.topological().last().unwrap()));
        // Revocations show their frontier.
        assert!(
            rows.iter()
                .any(|r| !r.moderation
                    && r.frontier.as_deref().is_some_and(|f| f.contains("revoked")))
        );
    }
}
