//! Phase 3's views: reporting a post, the moderators' report queue, the
//! approval queue, warnings, suspensions, and thread authors' hiding of
//! replies. The data is `BoardView::queue` (`queue.rs`); reports and thread
//! authors' records go to the room (`room_records.rs`), everything a
//! moderator decides to the board index.

use std::collections::BTreeSet;

use dioxus::prelude::*;
use freetalk_index_core::{
    IndexBody, Key, MemberAction, ModAction, ModReason, ReasonCode, ReportAction,
};
use river_core::room_state::member::MemberId;
use river_core::room_state::message::MessageId;

use super::audit::{date_text, post_label, reason_code_text, report_action_text};
use super::queue::{Approval, BoardReport, MemberNoteView};
use super::room_records::{
    ReportBodyV1, ReportContentV1, TopicModAction, TopicModContentV1, CONTENT_TYPE_REPORT,
    CONTENT_TYPE_TOPIC_MOD, MAX_REPORT_TEXT,
};
use super::{BoardView, ForumMessage};
use crate::components::app::ROOMS;

/// This device's key for `board`.
fn signing_key(board: &BoardView) -> Option<ed25519_dalek::SigningKey> {
    ROOMS.try_read().ok().and_then(|r| {
        r.map
            .get(&board.owner_vk)
            .and_then(|room| room.signing_key().cloned())
    })
}

fn now_secs() -> u64 {
    chrono::Utc::now().timestamp().max(0) as u64
}

/// Whether this client offers "report" on `post`.
pub fn may_report(board: &BoardView, post: &ForumMessage) -> bool {
    board.is_public
        && board.can_act()
        && !post.is_self
        && !post.is_category()
        && board.queue.report_epoch.is_some()
}

/// Seals and sends a report of `target`.
pub fn send_report(
    board: &BoardView,
    target: MessageId,
    code: ReasonCode,
    text: String,
) -> Result<(), String> {
    let (epoch, public) = board
        .queue
        .report_epoch
        .ok_or("The moderators have no key to report to yet.")?;
    if text.len() > MAX_REPORT_TEXT {
        return Err(format!("At most {MAX_REPORT_TEXT} bytes, please."));
    }
    let sk = signing_key(board).ok_or("This device doesn't hold your key for this board.")?;
    let body = ReportBodyV1 {
        target: target.clone(),
        code,
        text,
    };
    let content = ReportContentV1::seal(epoch, &public, &sk, &body);
    super::send_record("report", CONTENT_TYPE_REPORT, content.encode(), target)
}

/// Sends a thread author's record about `topic`.
pub fn send_topic_mod(topic: MessageId, action: TopicModAction) -> Result<(), String> {
    let label = match action {
        TopicModAction::OptIn { .. } => "thread moderation setting",
        TopicModAction::Hide { .. } => "hidden reply",
        TopicModAction::Unhide { .. } => "shown reply",
    };
    let content = TopicModContentV1 {
        topic: topic.clone(),
        action,
    };
    super::send_record(label, CONTENT_TYPE_TOPIC_MOD, content.encode(), topic)
}

/// "report" in a card's action menu, and its dialog.
#[component]
pub fn ReportButton(board: BoardView, post: ForumMessage) -> Element {
    let mut open = use_signal(|| false);
    let mut code = use_signal(|| ReasonCode::Spam);
    let mut text = use_signal(String::new);
    let mut error = use_signal(|| None::<String>);
    if !may_report(&board, &post) {
        return rsx! {};
    }
    let send = {
        let (board, id) = (board.clone(), post.id.clone());
        move |_| {
            let t = text.peek().clone();
            match send_report(&board, id.clone(), code(), t) {
                Ok(()) => {
                    open.set(false);
                    text.set(String::new());
                    error.set(None);
                    crate::components::toast::show_toast("Reported to the moderators", None);
                }
                Err(e) => error.set(Some(e)),
            }
        }
    };
    rsx! {
        button {
            "data-testid": "forum-report-button",
            class: "text-sm text-text-muted hover:text-red-500 px-1",
            title: "Report this to the board's moderators",
            onclick: move |e| {
                e.stop_propagation();
                open.set(true);
            },
            "report"
        }
        if open() {
            div {
                class: "fixed inset-0 z-50 flex items-center justify-center bg-black/50",
                onclick: move |e| {
                    e.stop_propagation();
                    open.set(false);
                },
                div {
                    "data-testid": "report-dialog",
                    class: "bg-panel rounded-lg shadow-xl p-5 w-[28rem] max-w-[calc(100vw-2rem)] space-y-3",
                    onclick: move |e| e.stop_propagation(),
                    h2 { class: "text-lg font-semibold text-text", "Report to the moderators" }
                    p { class: "text-sm text-text-muted",
                        "Only the board's moderators can read what you write here. It is sealed to their current key."
                    }
                    select {
                        "data-testid": "report-reason",
                        class: "w-full px-2 py-1 bg-surface border border-border rounded text-text",
                        value: "{code():?}",
                        oninput: move |e| {
                            if let Some(c) = ReasonCode::ALL.iter().find(|c| format!("{c:?}") == e.value()) {
                                code.set(*c);
                            }
                        },
                        for c in ReasonCode::ALL {
                            option { key: "{c:?}", value: "{c:?}", "{reason_code_text(&c)}" }
                        }
                    }
                    textarea {
                        "data-testid": "report-text",
                        class: "w-full h-24 px-2 py-1 bg-surface border border-border rounded text-text",
                        placeholder: "What is wrong with it? (optional)",
                        maxlength: MAX_REPORT_TEXT as i64,
                        value: "{text}",
                        oninput: move |e| text.set(e.value()),
                    }
                    if let Some(e) = error() {
                        p { "data-testid": "report-error", class: "text-sm text-red-500", "{e}" }
                    }
                    div { class: "flex justify-end gap-2",
                        button {
                            "data-testid": "report-cancel",
                            class: "px-3 py-1 rounded bg-surface text-text",
                            onclick: move |_| open.set(false),
                            "Cancel"
                        }
                        button {
                            "data-testid": "report-send",
                            class: "px-3 py-1 rounded bg-red-600 text-white",
                            onclick: send,
                            "Send report"
                        }
                    }
                }
            }
        }
    }
}

/// "Waiting for approval" / "Rejected" on your own thread in a moderated
/// category.
#[component]
pub fn ApprovalBadge(board: BoardView, id: MessageId) -> Element {
    match board.queue.approval(&id) {
        Some(Approval::Pending) => rsx! {
            span {
                "data-testid": "forum-approval-pending",
                class: "px-1.5 rounded bg-amber-500/20 text-amber-600 text-xs font-semibold",
                title: "Only you see this until a moderator approves it",
                "waiting for approval"
            }
        },
        Some(Approval::Rejected) => rsx! {
            span {
                "data-testid": "forum-approval-rejected",
                class: "px-1.5 rounded bg-red-500/20 text-red-600 text-xs font-semibold",
                title: "A moderator rejected this: only you see it",
                "rejected"
            }
        },
        None => rsx! {},
    }
}

/// The thread `reply` is in, when the board shows it.
fn thread_of(board: &BoardView, reply: &MessageId) -> Option<ForumMessage> {
    let mut cur = board.find(reply)?.clone();
    for _ in 0..256 {
        match cur.parent.as_ref().and_then(|p| board.find(p)) {
            Some(p) if !p.is_category() => cur = p.clone(),
            _ => return Some(cur),
        }
    }
    None
}

/// "hide" on a reply, for the author of a thread that opted in.
#[component]
pub fn AuthorHideButton(board: BoardView, reply: ForumMessage) -> Element {
    let Some(thread) = thread_of(&board, &reply.id) else {
        return rsx! {};
    };
    if !thread.is_self
        || thread.id == reply.id
        || !board.queue.author_moderated.contains(&thread.id)
        || !board.can_act()
    {
        return rsx! {};
    }
    let (topic, id) = (thread.id.clone(), reply.id.clone());
    rsx! {
        button {
            "data-testid": "topic-author-hide-button",
            class: "text-sm text-text-muted hover:text-red-500 px-1",
            title: "Hide this reply in your thread",
            onclick: move |e| {
                e.stop_propagation();
                if let Err(err) = send_topic_mod(topic.clone(), TopicModAction::Hide { reply: id.clone() }) {
                    crate::components::toast::show_toast(format!("Could not hide it: {err}"), None);
                }
            },
            "hide"
        }
    }
}

/// Under a thread: its author's switch for hiding replies, and the replies
/// they hid (a count for readers, a list with Unhide for the author).
#[component]
pub fn AuthorModeration(board: BoardView, thread: ForumMessage) -> Element {
    let on = board.queue.author_moderated.contains(&thread.id);
    let hidden = board
        .queue
        .author_hidden
        .get(&thread.id)
        .cloned()
        .unwrap_or_default();
    let mine = thread.is_self && board.can_act();
    if !mine && hidden.is_empty() {
        return rsx! {};
    }
    let topic = thread.id.clone();
    let n = hidden.len();
    rsx! {
        div { "data-testid": "topic-author-moderation", class: "text-sm text-text-muted space-y-1 my-2",
            if mine {
                label { class: "flex items-center gap-2",
                    input {
                        "data-testid": "topic-author-moderation-toggle",
                        r#type: "checkbox",
                        checked: on,
                        onchange: {
                            let topic = topic.clone();
                            move |e: FormEvent| {
                                if let Err(err) = send_topic_mod(topic.clone(), TopicModAction::OptIn { enabled: e.checked() }) {
                                    crate::components::toast::show_toast(format!("Could not save: {err}"), None);
                                }
                            }
                        },
                    }
                    "Let me hide replies in this thread"
                }
            }
            if n > 0 {
                p { "data-testid": "topic-author-hidden-count",
                    if n == 1 { "1 reply hidden by the thread's author" } else { "{n} replies hidden by the thread's author" }
                }
            }
            if mine {
                for r in hidden {
                    div { key: "{r.id_string()}", class: "flex items-center gap-2 pl-4",
                        span { class: "truncate", "{r.author_name}: {super::message_card::truncate(&r.text, 1, 60).0}" }
                        button {
                            "data-testid": "topic-author-unhide-{r.id_string()}",
                            class: "text-accent hover:underline",
                            onclick: {
                                let (topic, id) = (topic.clone(), r.id.clone());
                                move |_| {
                                    if let Err(err) = send_topic_mod(topic.clone(), TopicModAction::Unhide { reply: id.clone() }) {
                                        crate::components::toast::show_toast(format!("Could not show it: {err}"), None);
                                    }
                                }
                            },
                            "show again"
                        }
                    }
                }
            }
        }
    }
}

/// Warnings addressed to you on the open board.
#[component]
pub fn WarningBanner() -> Element {
    let Some(board) = super::current_board() else {
        return rsx! {};
    };
    let mine = board.queue.warnings_for(board.self_id);
    if mine.is_empty() {
        return rsx! {};
    }
    rsx! {
        div { "data-testid": "forum-warning-banner", class: "mb-4 rounded-lg border border-amber-500/50 bg-amber-500/10 p-3 text-sm text-text",
            for w in mine {
                p { key: "{super::index_panel::short(&w.record)}", "data-testid": "forum-warning-item",
                    span { class: "font-semibold", "⚠ A moderator warned you ({reason_code_text(&w.reason.code)}): " }
                    "{w.reason.text}"
                    span { class: "text-text-muted", " — {w.by_name}" }
                }
            }
        }
    }
}

/// The moderation records about `post` that took effect: what a
/// resolution links to.
fn links_for(board: &BoardView, post: &MessageId) -> BTreeSet<freetalk_index_core::RecordId> {
    let Some(ix) = crate::board_index::index_for(&board.owner_vk) else {
        return BTreeSet::new();
    };
    let ok = |id: &freetalk_index_core::RecordId| {
        board
            .moderation
            .view
            .as_ref()
            .is_some_and(|v| matches!(v.verdicts.get(id), Some(Ok(()))))
    };
    ix.state
        .records()
        .iter()
        .filter(|(id, r)| {
            matches!(&r.body, IndexBody::Moderate { action, .. } if action.post() == post) && ok(id)
        })
        .map(|(id, _)| *id)
        .rev()
        .take(freetalk_index_core::record::MAX_RESOLUTION_LINKS)
        .collect()
}

/// One report in the moderators' queue.
#[component]
fn ReportRow(board: BoardView, report: BoardReport) -> Element {
    let mut action = use_signal(|| ReportAction::NoAction);
    let mut note = use_signal(String::new);
    let mut error = use_signal(|| None::<String>);
    let rid = super::id_string(&report.id);
    let when = report.time.format("%Y-%m-%d %H:%M").to_string();
    let target = report.body.as_ref().map(|b| b.target.clone());
    let target_label = target.as_ref().map(|t| {
        if board.find(t).is_some() {
            post_label(&board, t)
        } else {
            format!("{} (no longer shown)", post_label(&board, t))
        }
    });
    let target_link = target.as_ref().and_then(|t| {
        board
            .find(t)
            .map(|_| super::permalink::permalink_for(&board, t).fragment())
    });
    let status = match &report.resolution {
        Some(r) if r.resolved => format!(
            "Resolved: {}{}",
            report_action_text(&r.action),
            if r.reason.text.is_empty() {
                String::new()
            } else {
                format!(" ({})", r.reason.text)
            }
        ),
        Some(_) => "Reopened".to_string(),
        None => "Open".to_string(),
    };
    let open = report.is_open();
    let mut resolve = {
        let (board, report) = (board.clone(), report.clone());
        move |resolved: bool| {
            let links = report
                .body
                .as_ref()
                .map(|b| links_for(&board, &b.target))
                .unwrap_or_default();
            let body = IndexBody::Resolve {
                report: report.id.clone(),
                resolved,
                action: if resolved {
                    action()
                } else {
                    ReportAction::NoAction
                },
                links,
                reason: ModReason::new(ReasonCode::Other, note.peek().clone()),
            };
            match super::category_admin::write(&board, body) {
                Ok(()) => {
                    error.set(None);
                    note.set(String::new());
                }
                Err(e) => error.set(Some(e)),
            }
        }
    };
    let mut resolve2 = resolve.clone();
    rsx! {
        div { "data-testid": "report-item-{rid}", "data-open": "{open}", class: "bg-surface rounded-lg p-3 space-y-2",
            div { class: "flex flex-wrap items-center gap-2 text-sm",
                span { class: "font-medium text-text", "{report.author_name}" }
                span { class: "text-text-muted", "{when}" }
                span { "data-testid": "report-status", class: if open { "px-1.5 rounded bg-red-500/20 text-red-600 text-xs" } else { "px-1.5 rounded bg-green-500/20 text-green-700 text-xs" }, "{status}" }
            }
            match &report.body {
                Some(b) => rsx! {
                    p { "data-testid": "report-body", class: "text-sm text-text",
                        span { class: "font-semibold", "{reason_code_text(&b.code)}" }
                        if !b.text.is_empty() { ": {b.text}" }
                    }
                    p { class: "text-xs text-text-muted",
                        "About "
                        if let Some(link) = target_link.clone() {
                            a { "data-testid": "report-target-link", href: "{link}", class: "text-accent hover:underline", "{target_label.clone().unwrap_or_default()}" }
                        } else {
                            span { "data-testid": "report-target-gone", "{target_label.clone().unwrap_or_default()}" }
                        }
                    }
                },
                None => rsx! {
                    p { "data-testid": "report-sealed", class: "text-sm text-text-muted italic",
                        "Sealed to a key epoch this device cannot open (sent before you became a moderator and not chained to your epochs, or after you stopped being one)."
                    }
                },
            }
            div { class: "flex flex-wrap items-center gap-2",
                if open {
                    select {
                        "data-testid": "report-resolve-action",
                        class: "px-2 py-1 bg-panel border border-border rounded text-text text-sm",
                        value: "{action():?}",
                        oninput: move |e| {
                            if let Some(a) = ReportAction::ALL.iter().find(|a| format!("{a:?}") == e.value()) {
                                action.set(*a);
                            }
                        },
                        for a in ReportAction::ALL {
                            option { key: "{a:?}", value: "{a:?}", "{report_action_text(&a)}" }
                        }
                    }
                }
                input {
                    "data-testid": "report-resolve-note",
                    class: "flex-1 min-w-[8rem] px-2 py-1 bg-panel border border-border rounded text-text text-sm",
                    placeholder: "Note (public in the board index)",
                    value: "{note}",
                    oninput: move |e| note.set(e.value()),
                }
                if open {
                    button {
                        "data-testid": "report-resolve-button",
                        class: "px-3 py-1 rounded bg-accent text-text-inverse text-sm",
                        onclick: move |_| resolve(true),
                        "Resolve"
                    }
                } else {
                    button {
                        "data-testid": "report-reopen-button",
                        class: "px-3 py-1 rounded bg-surface-hover text-text text-sm",
                        onclick: move |_| resolve2(false),
                        "Reopen"
                    }
                }
            }
            if let Some(e) = error() {
                p { class: "text-sm text-red-500", "{e}" }
            }
        }
    }
}

/// The admin view's report queue (moderators only).
#[component]
pub fn ReportQueue() -> Element {
    let Some(board) = super::current_board() else {
        return rsx! {};
    };
    if !board.queue.is_moderator {
        return rsx! {};
    }
    let reports: Vec<BoardReport> = board.queue.reports.iter().rev().cloned().collect();
    let open = board.queue.open_reports();
    rsx! {
        section { "data-testid": "report-queue",
            h2 { class: "text-lg font-semibold text-text mb-1", "Reports" }
            p { class: "text-sm text-text-muted mb-3",
                "Members' reports, sealed to the moderators' key. {open} open."
            }
            if reports.is_empty() {
                p { class: "bg-surface rounded-lg p-4 text-text-muted", "No reports." }
            }
            div { class: "space-y-2",
                for r in reports {
                    ReportRow { key: "{super::id_string(&r.id)}", board: board.clone(), report: r.clone() }
                }
            }
        }
    }
}

/// The admin view's approval queue (moderators only).
#[component]
pub fn ApprovalQueue() -> Element {
    let Some(board) = super::current_board() else {
        return rsx! {};
    };
    if !board.queue.is_moderator {
        return rsx! {};
    }
    let powers = super::moderate::Powers::of(&board);
    let decide = |board: &BoardView, post: MessageId, approve: bool| {
        let action = if approve {
            ModAction::Approve { post }
        } else {
            ModAction::Reject { post }
        };
        let body = IndexBody::Moderate {
            action,
            reason: ModReason::new(ReasonCode::Other, ""),
        };
        if let Err(e) = super::category_admin::write(board, body) {
            crate::components::toast::show_toast(e, None);
        }
    };
    let category_name = |m: &ForumMessage| {
        m.parent
            .as_ref()
            .and_then(|p| board.find(p))
            .map(|c| c.title.clone())
            .unwrap_or_default()
    };
    let pending = board.queue.pending.clone();
    let rejected = board.queue.rejected.clone();
    rsx! {
        section { "data-testid": "approval-queue",
            h2 { class: "text-lg font-semibold text-text mb-1", "Waiting for approval" }
            p { class: "text-sm text-text-muted mb-3",
                "Threads in categories that need approval. Only their authors and moderators see them until approved."
            }
            if pending.is_empty() {
                p { class: "bg-surface rounded-lg p-4 text-text-muted", "Nothing waits." }
            }
            for m in pending {
                div { key: "{m.id_string()}", "data-testid": "approval-item-{m.id_string()}", class: "bg-surface rounded-lg p-3 mb-2 flex flex-wrap items-center gap-2",
                    div { class: "flex-1 min-w-0",
                        p { class: "text-text font-medium truncate", "{m.title}" }
                        p { class: "text-xs text-text-muted", "{m.author_name} in {category_name(&m)}" }
                    }
                    if powers.on(&board, &m.id, freetalk_index_core::Power::ManageTrash) {
                        button {
                            "data-testid": "approval-approve-button",
                            class: "px-3 py-1 rounded bg-accent text-text-inverse text-sm",
                            onclick: {
                                let (board, id) = (board.clone(), m.id.clone());
                                move |_| decide(&board, id.clone(), true)
                            },
                            "Approve"
                        }
                        button {
                            "data-testid": "approval-reject-button",
                            class: "px-3 py-1 rounded bg-surface-hover text-text text-sm",
                            onclick: {
                                let (board, id) = (board.clone(), m.id.clone());
                                move |_| decide(&board, id.clone(), false)
                            },
                            "Reject"
                        }
                    }
                }
            }
            if !rejected.is_empty() {
                h3 { class: "font-semibold text-text mt-4 mb-2", "Rejected" }
                for (m, _) in rejected {
                    div { key: "{m.id_string()}", "data-testid": "approval-rejected-item-{m.id_string()}", class: "bg-surface rounded-lg p-3 mb-2 flex flex-wrap items-center gap-2",
                        div { class: "flex-1 min-w-0",
                            p { class: "text-text truncate", "{m.title}" }
                            p { class: "text-xs text-text-muted", "{m.author_name} in {category_name(&m)}" }
                        }
                        if powers.on(&board, &m.id, freetalk_index_core::Power::ManageTrash) {
                            button {
                                "data-testid": "approval-approve-button",
                                class: "px-3 py-1 rounded bg-accent text-text-inverse text-sm",
                                onclick: {
                                    let (board, id) = (board.clone(), m.id.clone());
                                    move |_| decide(&board, id.clone(), true)
                                },
                                "Approve after all"
                            }
                        }
                    }
                }
            }
        }
    }
}

/// The members a warning or suspension can name: everyone with a key the
/// room holds, but you.
fn member_choices(board: &BoardView) -> Vec<(Key, MemberId, String)> {
    let Ok(rooms) = ROOMS.try_read() else {
        crate::util::signal_guard::schedule_nudge();
        return Vec::new();
    };
    let Some(room) = rooms.map.get(&board.owner_vk) else {
        return Vec::new();
    };
    let mut v: Vec<(Key, MemberId, String)> = room
        .room_state
        .members
        .members
        .iter()
        .map(|m| (Key(m.member.member_vk), m.member.id()))
        // Banned members are kept as ban evidence: they can be noted too.
        .chain(
            room.room_state
                .ban_evidence
                .members
                .iter()
                .map(|m| (Key(m.member.member_vk), m.member.id())),
        )
        .filter(|(_, id)| Some(*id) != board.self_id)
        .map(|(k, id)| {
            let name = room
                .room_state
                .member_info
                .canonical(id)
                .map(|i| {
                    crate::util::display_name::display_nickname(
                        &i.member_info.preferred_nickname,
                        &room.secrets,
                    )
                })
                .unwrap_or_else(|| format!("key {}", super::index_panel::key_short(&k)));
            (k, id, name)
        })
        .collect();
    v.sort_by(|a, b| a.2.cmp(&b.2));
    v.dedup_by(|a, b| a.1 == b.1);
    v
}

fn note_row(w: &MemberNoteView, now: u64) -> Element {
    let due = w.due(now);
    let until = w.until.map(date_text).unwrap_or_default();
    rsx! {
        div { class: "flex-1 min-w-0",
            p { class: "text-text font-medium", "{w.member_name}" }
            p { class: "text-xs text-text-muted",
                "{reason_code_text(&w.reason.code)}"
                if !w.reason.text.is_empty() { ": {w.reason.text}" }
                " — by {w.by_name}"
            }
            if w.until.is_some() {
                p { class: "text-xs",
                    if due {
                        span { "data-testid": "suspension-due", class: "px-1.5 rounded bg-amber-500/20 text-amber-700 font-semibold", "due for lift since {until}" }
                    } else {
                        span { "data-testid": "suspension-not-due", class: "text-text-muted", "until {until}" }
                    }
                    if !w.banned {
                        span { class: "text-text-muted", " (not banned in the room)" }
                    }
                }
            }
        }
    }
}

/// Warnings and suspensions in the admin view (moderators; suspending and
/// lifting for the owner and admins).
#[component]
pub fn MemberNotes() -> Element {
    let mut warn_member = use_signal(String::new);
    let mut warn_text = use_signal(String::new);
    let mut warn_code = use_signal(|| ReasonCode::Other);
    let mut susp_member = use_signal(String::new);
    let mut susp_days = use_signal(|| "7".to_string());
    let mut susp_text = use_signal(String::new);
    let mut error = use_signal(|| None::<String>);
    let Some(board) = super::current_board() else {
        return rsx! {};
    };
    if !board.queue.is_moderator {
        return rsx! {};
    }
    let privileged = super::moderate::Powers::of(&board).privileged();
    let now = now_secs();
    let choices = member_choices(&board);
    let key_of = {
        let choices = choices.clone();
        move |s: &str| {
            choices
                .iter()
                .find(|(_, id, _)| id.to_string() == s)
                .map(|(k, id, _)| (*k, *id))
        }
    };
    let warn = {
        let (board, key_of) = (board.clone(), key_of.clone());
        move |_| {
            let Some((member, _)) = key_of(&warn_member.peek()) else {
                error.set(Some("Choose a member to warn.".into()));
                return;
            };
            let text = warn_text.peek().trim().to_string();
            if text.is_empty() {
                error.set(Some("Write what the warning says.".into()));
                return;
            }
            let body = IndexBody::Member {
                action: MemberAction::Warn { member },
                reason: ModReason::new(warn_code(), text),
            };
            match super::category_admin::write(&board, body) {
                Ok(()) => {
                    warn_text.set(String::new());
                    error.set(None);
                    crate::components::toast::show_toast("Warning sent", None);
                }
                Err(e) => error.set(Some(e)),
            }
        }
    };
    let suspend = {
        let (board, key_of) = (board.clone(), key_of.clone());
        move |_| {
            let Some((member, member_id)) = key_of(&susp_member.peek()) else {
                error.set(Some("Choose a member to suspend.".into()));
                return;
            };
            let Ok(days) = susp_days.peek().trim().parse::<u64>() else {
                error.set(Some("Days must be a whole number.".into()));
                return;
            };
            let body = IndexBody::Member {
                action: MemberAction::Suspend {
                    member,
                    until: now.saturating_add(days.saturating_mul(86_400)),
                },
                reason: ModReason::new(ReasonCode::Abuse, susp_text.peek().clone()),
            };
            match super::category_admin::write(&board, body) {
                Ok(()) => {
                    error.set(None);
                    susp_text.set(String::new());
                    // The ban itself is River's, in its member modal.
                    crate::util::defer(move || {
                        crate::components::app::MEMBER_INFO_MODAL
                            .with_mut(|m| m.member = Some(member_id))
                    });
                }
                Err(e) => error.set(Some(e)),
            }
        }
    };
    let lift = |board: &BoardView, member: Key| {
        let body = IndexBody::Member {
            action: MemberAction::Lift { member },
            reason: ModReason::new(ReasonCode::Other, "Suspension ended"),
        };
        if let Err(e) = super::category_admin::write(board, body) {
            crate::components::toast::show_toast(e, None);
        }
    };
    let warnings = board.queue.warnings.clone();
    let suspensions = board.queue.suspensions.clone();
    let opts = choices.clone();
    let opts2 = choices.clone();
    rsx! {
        section { "data-testid": "member-notes",
            h2 { class: "text-lg font-semibold text-text mb-1", "Warnings" }
            p { class: "text-sm text-text-muted mb-3",
                "A warning shows to the member on this board and in the moderation log. It is public in the board index."
            }
            for w in warnings {
                div { key: "{super::index_panel::short(&w.record)}", "data-testid": "warning-item-{w.member_id}", class: "bg-surface rounded-lg p-3 mb-2 flex items-center gap-3",
                    {note_row(&w, now)}
                }
            }
            div { class: "flex flex-wrap items-center gap-2 bg-surface rounded-lg p-3",
                select {
                    "data-testid": "warn-member",
                    class: "px-2 py-1 bg-panel border border-border rounded text-text text-sm",
                    value: "{warn_member}",
                    oninput: move |e| warn_member.set(e.value()),
                    option { value: "", "Member…" }
                    for (_, id, name) in opts {
                        option { key: "{id}", value: "{id}", "{name}" }
                    }
                }
                select {
                    "data-testid": "warn-reason",
                    class: "px-2 py-1 bg-panel border border-border rounded text-text text-sm",
                    value: "{warn_code():?}",
                    oninput: move |e| {
                        if let Some(c) = ReasonCode::ALL.iter().find(|c| format!("{c:?}") == e.value()) {
                            warn_code.set(*c);
                        }
                    },
                    for c in ReasonCode::ALL {
                        option { key: "{c:?}", value: "{c:?}", "{reason_code_text(&c)}" }
                    }
                }
                input {
                    "data-testid": "warn-text",
                    class: "flex-1 min-w-[10rem] px-2 py-1 bg-panel border border-border rounded text-text text-sm",
                    placeholder: "What the member should know",
                    maxlength: 500,
                    value: "{warn_text}",
                    oninput: move |e| warn_text.set(e.value()),
                }
                button {
                    "data-testid": "warn-send",
                    class: "px-3 py-1 rounded bg-accent text-text-inverse text-sm",
                    onclick: warn,
                    "Warn"
                }
            }
            h2 { class: "text-lg font-semibold text-text mt-6 mb-1", "Suspensions" }
            p { class: "text-sm text-text-muted mb-3",
                "A suspension is a River ban with an intended end. Nothing lifts it by itself: when the date passes it shows as due for lift. River has no unban yet, so Lift records the end in the board index and the ban stays in the room."
            }
            if suspensions.is_empty() {
                p { class: "bg-surface rounded-lg p-4 text-text-muted", "No suspensions." }
            }
            for s in suspensions {
                div { key: "{super::index_panel::short(&s.record)}", "data-testid": "suspension-item-{s.member_id}", class: "bg-surface rounded-lg p-3 mb-2 flex items-center gap-3",
                    {note_row(&s, now)}
                    if privileged {
                        button {
                            "data-testid": "suspension-lift-button",
                            class: if s.due(now) { "px-3 py-1 rounded bg-accent text-text-inverse text-sm" } else { "px-3 py-1 rounded bg-surface-hover text-text text-sm" },
                            onclick: {
                                let (board, member) = (board.clone(), s.member);
                                move |_| lift(&board, member)
                            },
                            "Lift"
                        }
                    }
                }
            }
            if privileged {
                div { class: "flex flex-wrap items-center gap-2 bg-surface rounded-lg p-3",
                    select {
                        "data-testid": "suspend-member",
                        class: "px-2 py-1 bg-panel border border-border rounded text-text text-sm",
                        value: "{susp_member}",
                        oninput: move |e| susp_member.set(e.value()),
                        option { value: "", "Member…" }
                        for (_, id, name) in opts2 {
                            option { key: "{id}", value: "{id}", "{name}" }
                        }
                    }
                    input {
                        "data-testid": "suspend-days",
                        class: "w-20 px-2 py-1 bg-panel border border-border rounded text-text text-sm",
                        r#type: "number",
                        value: "{susp_days}",
                        oninput: move |e| susp_days.set(e.value()),
                    }
                    span { class: "text-sm text-text-muted", "days" }
                    input {
                        "data-testid": "suspend-text",
                        class: "flex-1 min-w-[10rem] px-2 py-1 bg-panel border border-border rounded text-text text-sm",
                        placeholder: "Why",
                        value: "{susp_text}",
                        oninput: move |e| susp_text.set(e.value()),
                    }
                    button {
                        "data-testid": "suspend-send",
                        class: "px-3 py-1 rounded bg-red-600 text-white text-sm",
                        onclick: suspend,
                        "Suspend and ban"
                    }
                }
            }
            if let Some(e) = error() {
                p { "data-testid": "member-notes-error", class: "text-sm text-red-500 mt-2", "{e}" }
            }
        }
    }
}
