//! Moderation actions (phase 2): the Moderate menu on threads and replies,
//! and the dialog every action goes through. Each action is one board
//! index record with a reason (`freetalk_index_core::ModAction`); the
//! materializer honors it only if this client's key held the power for the
//! post's category at the record's position, so the menu offers only what
//! the index says you hold now. Destructive actions (hide, trash, merge,
//! split, purge) ask you to type their name.
//!
//! Not on private boards: the board index is a public contract, and a
//! reason or title written there would leak what the room seals.
//!
//! Purge is River's ban plus an index record: the dialog writes the
//! replacement notice, then opens the author in River's member modal, whose
//! Ban button bans them (River then drops all their messages).

use std::collections::BTreeSet;
use std::sync::Arc;

use crate::board_index::BoardIndex;
use crate::components::app::MEMBER_INFO_MODAL;
use dioxus::prelude::*;
use freetalk_index_core::{IndexBody, Key, ModAction, ModReason, Power, ReasonCode};
use river_core::room_state::message::MessageId;

use super::audit::{post_label, reason_code_text};
use super::{BoardView, ForumMessage};

/// What a moderator can do to a post.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Act {
    Pin,
    Unpin,
    Announce,
    Unannounce,
    Close,
    Reopen,
    Move,
    Merge,
    Split,
    Hide,
    Trash,
    Restore,
    Retitle,
    Purge,
}

impl Act {
    pub fn label(self) -> &'static str {
        match self {
            Act::Pin => "Pin",
            Act::Unpin => "Unpin",
            Act::Announce => "Announce",
            Act::Unannounce => "End announcement",
            Act::Close => "Close",
            Act::Reopen => "Reopen",
            Act::Move => "Move",
            Act::Merge => "Merge",
            Act::Split => "Split off",
            Act::Hide => "Hide",
            Act::Trash => "Trash",
            Act::Restore => "Restore",
            Act::Retitle => "Retitle",
            Act::Purge => "Purge",
        }
    }

    /// The word a destructive action asks you to type, if it asks.
    pub fn confirm_word(self) -> Option<&'static str> {
        match self {
            Act::Hide => Some("hide"),
            Act::Trash => Some("trash"),
            Act::Merge => Some("merge"),
            Act::Split => Some("split"),
            Act::Purge => Some("purge"),
            _ => None,
        }
    }

    /// For `data-testid`s.
    pub fn slug(self) -> &'static str {
        match self {
            Act::Pin => "pin",
            Act::Unpin => "unpin",
            Act::Announce => "announce",
            Act::Unannounce => "unannounce",
            Act::Close => "close",
            Act::Reopen => "reopen",
            Act::Move => "move",
            Act::Merge => "merge",
            Act::Split => "split",
            Act::Hide => "hide",
            Act::Trash => "trash",
            Act::Restore => "restore",
            Act::Retitle => "retitle",
            Act::Purge => "purge",
        }
    }
}

/// An action the dialog is asking about.
#[derive(Clone, PartialEq, Debug)]
pub struct Pending {
    pub act: Act,
    pub post: MessageId,
}

impl Pending {
    pub fn new(act: Act, post: MessageId) -> Self {
        Pending { act, post }
    }
}

/// The powers this client's key holds on a board now, from its index.
#[derive(Clone)]
pub struct Powers {
    key: Option<Key>,
    index: Option<Arc<BoardIndex>>,
    /// The board is public (moderation writes allowed).
    public: bool,
}

/// The category a post is in, following its parents (a reply's thread's).
pub fn category_of(board: &BoardView, post: &MessageId) -> Option<MessageId> {
    let removed = |id: &MessageId| {
        board
            .moderation
            .removed
            .iter()
            .find(|r| &r.message.id == id)
            .map(|r| r.message.clone())
    };
    let mut cur = board.find(post).cloned().or_else(|| removed(post));
    for _ in 0..256 {
        let m = cur?;
        let parent = m.parent.as_ref()?;
        match board.find(parent).cloned().or_else(|| removed(parent)) {
            Some(p) if p.is_category() => return Some(p.id),
            other => cur = other,
        }
    }
    None
}

impl Powers {
    pub fn of(board: &BoardView) -> Self {
        Powers {
            key: board.self_vk.map(Key),
            index: crate::board_index::index_for(&board.owner_vk),
            public: board.is_public,
        }
    }

    /// Whether this client may write `power` for `category` (`None`: the
    /// whole board).
    pub fn has(&self, power: Power, category: Option<&MessageId>) -> bool {
        match (&self.key, &self.index) {
            (Some(k), Some(ix)) if self.public => ix.view.has_power(k, power, category),
            _ => false,
        }
    }

    pub fn on(&self, board: &BoardView, post: &MessageId, power: Power) -> bool {
        self.has(power, category_of(board, post).as_ref())
    }

    pub fn may_restore(&self, board: &BoardView, post: &MessageId, trashed: bool) -> bool {
        let power = if trashed {
            Power::ManageTrash
        } else {
            Power::HidePosts
        };
        self.on(board, post, power)
    }

    /// The owner or an admin of the index (role editing, purge).
    pub fn privileged(&self) -> bool {
        match (&self.key, &self.index) {
            (Some(k), Some(ix)) if self.public => *k == ix.view.owner || ix.view.admins.contains(k),
            _ => false,
        }
    }

    /// Whether this client holds any moderation power on the board (the
    /// admin view's link shows for moderators too).
    pub fn moderates_anything(&self) -> bool {
        let (Some(k), Some(ix)) = (&self.key, &self.index) else {
            return false;
        };
        self.public
            && (self.privileged()
                || ix.view.grants.values().any(|g| {
                    g.powers
                        .iter()
                        .any(|p| super::roles::MODERATION_POWERS.contains(p))
                        && ix.view.contains(&g.principal, k, &mut Default::default())
                }))
    }

    /// What the menu offers for `post` (`thread`: a thread, else a reply).
    pub fn acts(&self, board: &BoardView, post: &MessageId, thread: bool) -> Vec<Act> {
        let on = |p| self.on(board, post, p);
        // In a restricted category's room (phase 5): no action whose record
        // carries the post's words (a title, a notice).
        let restricted = board.origin.contains_key(post);
        let mut v = Vec::new();
        if thread {
            if on(Power::PinPosts) {
                v.push(if board.is_pinned(post) {
                    Act::Unpin
                } else {
                    Act::Pin
                });
            }
            if self.has(Power::PinPosts, None) {
                v.push(if board.moderation.announced.contains(post) {
                    Act::Unannounce
                } else {
                    Act::Announce
                });
            }
            if on(Power::ClosePosts) {
                v.push(if board.is_closed(post) {
                    Act::Reopen
                } else {
                    Act::Close
                });
            }
            if on(Power::MovePosts) {
                v.push(Act::Move);
                v.push(Act::Merge);
            }
            // Phase 5: a title written to the (public) index would show a
            // restricted category's post to everyone.
            if on(Power::EditPosts) && !restricted {
                v.push(Act::Retitle);
            }
        } else if on(Power::MovePosts) && !restricted {
            v.push(Act::Split);
        }
        if on(Power::HidePosts) {
            v.push(Act::Hide);
        }
        if on(Power::ManageTrash) {
            v.push(Act::Trash);
        }
        if self.privileged() && on(Power::HidePosts) && !restricted {
            v.push(Act::Purge);
        }
        v
    }
}

/// Every reply under `post`, at any depth: what a close counts.
pub fn thread_replies(board: &BoardView, post: &MessageId) -> BTreeSet<MessageId> {
    let mut out = BTreeSet::new();
    let mut stack = vec![post.clone()];
    while let Some(x) = stack.pop() {
        for r in board.replies_to(&x) {
            if out.insert(r.id.clone()) {
                stack.push(r.id);
            }
        }
    }
    out
}

/// The dialog's inputs.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Form {
    pub code: ReasonCode,
    pub reason: String,
    pub title: String,
    pub category: Option<MessageId>,
    pub into: Option<MessageId>,
    pub notice: String,
    pub confirm: String,
}

/// The record `act` on `post` writes, or why it cannot.
pub fn body_for(board: &BoardView, p: &Pending, f: &Form) -> Result<IndexBody, String> {
    let post = p.post.clone();
    if let Some(word) = p.act.confirm_word() {
        if f.confirm.trim() != word {
            return Err(format!("Type \u{201C}{word}\u{201D} to confirm."));
        }
    }
    let title = || {
        let t = f.title.trim().to_string();
        if t.is_empty() {
            Err("A title is needed.".to_string())
        } else if !super::title_is_valid(&t, freetalk_index_core::record::MAX_TITLE_BYTES) {
            Err("The title is too long or has line breaks.".to_string())
        } else {
            Ok(t)
        }
    };
    let action = match p.act {
        Act::Pin => ModAction::Pin { post },
        Act::Unpin => ModAction::Unpin { post },
        Act::Announce => ModAction::Announce { post },
        Act::Unannounce => ModAction::Unannounce { post },
        Act::Close => ModAction::Close {
            frontier: thread_replies(board, &post),
            post,
            pages: Default::default(),
        },
        Act::Reopen => ModAction::Reopen { post },
        Act::Move => ModAction::Move {
            post,
            to: f.category.clone(),
        },
        Act::Merge => match &f.into {
            Some(into) if *into != post => ModAction::Merge {
                post,
                into: into.clone(),
            },
            _ => return Err("Choose the thread to merge into.".into()),
        },
        Act::Split => ModAction::Split {
            post,
            to: f.category.clone(),
            title: title()?,
            sealed_title: None,
        },
        Act::Hide => ModAction::Hide { post },
        Act::Trash => ModAction::Trash { post },
        Act::Restore => ModAction::Restore { post },
        Act::Retitle => ModAction::Retitle {
            post,
            title: title()?,
            sealed_title: None,
        },
        Act::Purge => {
            let text = f.notice.trim().to_string();
            if text.is_empty() {
                return Err("The replacement notice needs a text.".into());
            }
            ModAction::Notice {
                category: category_of(board, &post),
                post,
                text,
                sealed_text: None,
            }
        }
    };
    if f.reason.len() > freetalk_index_core::record::MAX_REASON_BYTES {
        return Err("The reason is too long.".into());
    }
    Ok(IndexBody::Moderate {
        action,
        reason: ModReason::new(f.code, f.reason.trim()),
    })
}

/// The Moderate menu of a thread (`thread`) or a reply: nothing when this
/// client holds no power over it.
#[component]
pub fn ModerateMenu(board: BoardView, post: ForumMessage, thread: bool) -> Element {
    let mut open = use_signal(|| false);
    let mut pending = use_signal(|| None::<Pending>);
    let acts = Powers::of(&board).acts(&board, &post.id, thread);
    if acts.is_empty() {
        return rsx! {};
    }
    let id = post.id_string();
    rsx! {
        span { class: "relative inline-block", "data-testid": "moderate-menu-{id}",
            button {
                "data-testid": "moderate-button",
                class: "text-sm text-text-muted hover:text-text px-1",
                onclick: move |e: MouseEvent| {
                    e.stop_propagation();
                    open.set(!open());
                },
                "🛡 moderate"
            }
            if open() {
                span { "data-testid": "moderate-actions", class: "inline-flex flex-wrap gap-1 ml-1",
                    for act in acts {
                        button {
                            key: "{act.slug()}",
                            "data-testid": "moderate-action-{act.slug()}",
                            class: "text-xs px-2 py-0.5 rounded bg-surface hover:bg-surface-hover text-text",
                            onclick: {
                                let post = post.id.clone();
                                move |e: MouseEvent| {
                                    e.stop_propagation();
                                    open.set(false);
                                    pending.set(Some(Pending::new(act, post.clone())));
                                }
                            },
                            "{act.label()}"
                        }
                    }
                }
            }
        }
        ModerateDialog { pending }
    }
}

/// The dialog for one moderation action: reason, the action's own inputs,
/// and for a destructive one, its name typed out.
#[component]
pub fn ModerateDialog(pending: Signal<Option<Pending>>) -> Element {
    let mut form = use_signal(Form::default);
    let mut error = use_signal(|| None::<String>);
    let current = pending.read().clone();
    let Some(p) = current else {
        return rsx! {};
    };
    let Some(board) = super::current_board() else {
        return rsx! {};
    };
    let label = post_label(&board, &p.post);
    let f = form.read().clone();
    let all_categories: Vec<(MessageId, String)> = {
        let mut v: Vec<(MessageId, String)> = board
            .messages
            .iter()
            .filter(|m| m.is_category())
            .map(|m| {
                let path: Vec<String> = board
                    .category_path(&m.id)
                    .iter()
                    .map(|c| c.title.clone())
                    .collect();
                (m.id.clone(), path.join(" › "))
            })
            .collect();
        v.sort_by(|a, b| a.1.cmp(&b.1));
        v
    };
    let threads: Vec<(MessageId, String)> = board
        .messages
        .iter()
        .filter(|m| !m.is_category() && m.id != p.post)
        // Phase 5: a merge never crosses into or out of a category's room.
        .filter(|m| board.room_for(Some(&m.id)) == board.room_for(Some(&p.post)))
        .filter(|m| {
            m.parent
                .as_ref()
                .is_none_or(|x| board.find(x).is_none_or(|x| x.is_category()))
        })
        .map(|m| (m.id.clone(), post_label(&board, &m.id)))
        .collect();
    let act = p.act;
    let close = move |_| {
        let mut pending = pending;
        pending.set(None);
        form.set(Form::default());
        error.set(None);
    };
    let confirm = {
        let board = board.clone();
        let p = p.clone();
        move |_| {
            let f = form.read().clone();
            // Phase 5: into or out of a restricted category, a move is a
            // repost of a copy and a hide of the original.
            if p.act == Act::Move {
                match super::repost::crosses_rooms(&board, &p.post, f.category.as_ref()) {
                    Err(e) => {
                        error.set(Some(e));
                        return;
                    }
                    Ok(true) => {
                        let moved = board
                            .find(&p.post)
                            .cloned()
                            .ok_or_else(|| "The post is not on the board.".to_string())
                            .and_then(|post| {
                                super::repost::move_by_repost(&board, &post, f.category.clone())
                            });
                        match moved {
                            Err(e) => error.set(Some(e)),
                            Ok(()) => {
                                let mut pending = pending;
                                pending.set(None);
                                form.set(Form::default());
                                error.set(None);
                            }
                        }
                        return;
                    }
                    Ok(false) => {}
                }
            }
            match body_for(&board, &p, &f) {
                Err(e) => error.set(Some(e)),
                Ok(body) => match super::category_admin::write(&board, body) {
                    Err(e) => error.set(Some(e)),
                    Ok(()) => {
                        if p.act == Act::Purge {
                            // River's own ban flow, in its member modal.
                            if let Some(author) = super::audit::author_of(&board, &p.post) {
                                crate::util::defer(move || {
                                    MEMBER_INFO_MODAL.with_mut(|m| m.member = Some(author))
                                });
                            }
                        }
                        let mut pending = pending;
                        pending.set(None);
                        form.set(Form::default());
                        error.set(None);
                    }
                },
            }
        }
    };
    let opt = |id: &MessageId| super::id_string(id);
    rsx! {
        div { class: "fixed inset-0 z-50 flex items-center justify-center bg-black/50 p-4",
            onclick: close,
            div {
                "data-testid": "moderate-dialog",
                "data-act": act.slug(),
                class: "bg-panel rounded-xl p-6 max-w-lg w-full space-y-3",
                onclick: move |e: MouseEvent| e.stop_propagation(),
                h3 { "data-testid": "moderate-dialog-title", class: "text-lg font-semibold text-text",
                    "{act.label()} {label}"
                }
                if act == Act::Close {
                    p { class: "text-sm text-text-muted",
                        "Only the replies shown now will count. Replies sent later, or backdated, stay hidden until the thread is reopened."
                    }
                }
                if act == Act::Purge {
                    p { "data-testid": "moderate-purge-note", class: "text-sm text-text-muted",
                        "Writes a replacement notice, then opens the author so you can ban them. The ban removes all their messages from the board."
                    }
                }
                if act == Act::Move && super::repost::crosses_rooms(&board, &p.post, f.category.as_ref()).unwrap_or(false) {
                    p { "data-testid": "moderate-repost-note", class: "text-sm text-text-muted",
                        "This crosses into or out of a restricted category, which is its own room: you repost a copy there (credited to its author, signed by you) and the original is hidden."
                    }
                }
                if matches!(act, Act::Move | Act::Split) {
                    label { class: "block text-sm text-text",
                        "Category"
                        select {
                            "data-testid": "moderate-category",
                            class: "block w-full mt-1 p-2 rounded bg-surface text-text",
                            value: f.category.as_ref().map(opt).unwrap_or_default(),
                            oninput: move |e| form.with_mut(|f| f.category = super::parse_id(&e.value())),
                            option { value: "", "The board root" }
                            for (id, name) in all_categories.clone() {
                                option { key: "{opt(&id)}", value: "{opt(&id)}", "{name}" }
                            }
                        }
                    }
                }
                if act == Act::Merge {
                    label { class: "block text-sm text-text",
                        "Merge into"
                        select {
                            "data-testid": "moderate-merge-target",
                            class: "block w-full mt-1 p-2 rounded bg-surface text-text",
                            value: f.into.as_ref().map(opt).unwrap_or_default(),
                            oninput: move |e| form.with_mut(|f| f.into = super::parse_id(&e.value())),
                            option { value: "", "Choose a thread" }
                            for (id, name) in threads.clone() {
                                option { key: "{opt(&id)}", value: "{opt(&id)}", "{name}" }
                            }
                        }
                    }
                }
                if matches!(act, Act::Split | Act::Retitle) {
                    label { class: "block text-sm text-text",
                        "Title"
                        input {
                            "data-testid": "moderate-title",
                            class: "block w-full mt-1 p-2 rounded bg-surface text-text",
                            value: "{f.title}",
                            oninput: move |e| form.with_mut(|f| f.title = e.value()),
                        }
                    }
                }
                if act == Act::Purge {
                    label { class: "block text-sm text-text",
                        "Replacement notice"
                        input {
                            "data-testid": "moderate-notice",
                            class: "block w-full mt-1 p-2 rounded bg-surface text-text",
                            value: "{f.notice}",
                            oninput: move |e| form.with_mut(|f| f.notice = e.value()),
                        }
                    }
                }
                label { class: "block text-sm text-text",
                    "Reason"
                    select {
                        "data-testid": "moderate-reason-code",
                        class: "block w-full mt-1 p-2 rounded bg-surface text-text",
                        value: format!("{:?}", f.code),
                        oninput: move |e| {
                            let v = e.value();
                            let code = ReasonCode::ALL.into_iter().find(|c| format!("{c:?}") == v).unwrap_or_default();
                            form.with_mut(|f| f.code = code);
                        },
                        for c in ReasonCode::ALL {
                            option { key: "{c:?}", value: format!("{c:?}"), "{reason_code_text(&c)}" }
                        }
                    }
                }
                input {
                    "data-testid": "moderate-reason-text",
                    class: "block w-full p-2 rounded bg-surface text-text",
                    placeholder: "Details (optional, public)",
                    value: "{f.reason}",
                    oninput: move |e| form.with_mut(|f| f.reason = e.value()),
                }
                if let Some(word) = act.confirm_word() {
                    label { class: "block text-sm text-text",
                        "Type \u{201C}{word}\u{201D} to confirm"
                        input {
                            "data-testid": "moderate-confirm-text",
                            class: "block w-full mt-1 p-2 rounded bg-surface text-text",
                            value: "{f.confirm}",
                            oninput: move |e| form.with_mut(|f| f.confirm = e.value()),
                        }
                    }
                }
                if let Some(e) = error() {
                    p { "data-testid": "moderate-error", class: "text-sm text-red-500", "{e}" }
                }
                div { class: "flex justify-end gap-2",
                    button {
                        "data-testid": "moderate-cancel",
                        class: "px-4 py-2 rounded-lg bg-surface hover:bg-surface-hover text-text",
                        onclick: close,
                        "Cancel"
                    }
                    button {
                        "data-testid": "moderate-confirm",
                        disabled: act.confirm_word().is_some_and(|w| f.confirm.trim() != w),
                        class: "px-4 py-2 rounded-lg bg-accent hover:bg-accent-hover text-text-inverse disabled:opacity-50",
                        onclick: confirm,
                        "{act.label()}"
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::components::forum::tests::{board, msg};

    #[test]
    fn destructive_actions_need_their_name_typed() {
        let b = board(vec![msg(1, None, false)]);
        let p = Pending::new(Act::Hide, MessageId(freenet_scaffold::util::FastHash(1)));
        let mut f = Form::default();
        assert!(body_for(&b, &p, &f).is_err());
        f.confirm = "hide".into();
        assert!(matches!(
            body_for(&b, &p, &f),
            Ok(IndexBody::Moderate {
                action: ModAction::Hide { .. },
                ..
            })
        ));
        // A pin asks nothing.
        let pin = Pending::new(Act::Pin, p.post.clone());
        assert!(body_for(&b, &pin, &Form::default()).is_ok());
    }

    #[test]
    fn a_close_counts_every_reply_shown_and_retitles_need_a_title() {
        let id = |n| MessageId(freenet_scaffold::util::FastHash(n));
        let b = board(vec![
            msg(1, None, false),
            msg(2, Some(1), false),
            msg(3, Some(2), false),
            msg(4, None, false),
        ]);
        let close = Pending::new(Act::Close, id(1));
        let Ok(IndexBody::Moderate {
            action: ModAction::Close { frontier, .. },
            ..
        }) = body_for(&b, &close, &Form::default())
        else {
            panic!("a close")
        };
        assert_eq!(frontier, [id(2), id(3)].into());
        let retitle = Pending::new(Act::Retitle, id(1));
        assert!(body_for(&b, &retitle, &Form::default()).is_err());
        let f = Form {
            title: "two\nlines".into(),
            ..Default::default()
        };
        assert!(body_for(&b, &retitle, &f).is_err());
    }
}
