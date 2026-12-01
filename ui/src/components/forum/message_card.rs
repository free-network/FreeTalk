//! A post or reply: card style in post lists, threaded style for replies.

use super::{BoardView, ForumMessage};
use crate::components::app::MEMBER_INFO_MODAL;
use crate::components::conversation::avatar;
use crate::components::conversation::emoji_picker::FREQUENT_EMOJIS;
use dioxus::prelude::*;
use river_core::room_state::message::MessageId;

#[derive(Clone, Copy, PartialEq)]
pub enum CardStyle {
    /// A post in a list: truncated, clickable
    Summary,
    /// The open post
    Full,
    /// A reply in a thread
    Reply,
}

/// Cut `text` to `max_lines` lines and `max_chars` characters.
pub fn truncate(text: &str, max_lines: usize, max_chars: usize) -> (String, bool) {
    let lines: Vec<&str> = text.lines().collect();
    let mut out = lines[..lines.len().min(max_lines)].join("\n");
    let mut cut = lines.len() > max_lines;
    if out.chars().count() > max_chars {
        out = out.chars().take(max_chars).collect::<String>() + "…";
        cut = true;
    }
    (out, cut)
}

/// The reply thread line in its author's colour, as FreeTalk drew it.
///
/// The hue is River's salted avatar hue when this viewer has the board's
/// salt (`avatar_salt.rs`). Without one, the line falls back to FreeTalk's
/// public member-id hue: the AVATAR stays neutral there, as River requires,
/// so the only cost is that this line's colour, a weak hint at best, is one
/// anyone can compute.
pub fn thread_line_style(
    salted_hue: Option<u16>,
    author: &river_core::room_state::member::MemberId,
) -> String {
    let hue = salted_hue.unwrap_or_else(|| (author.0 .0.unsigned_abs() % 360) as u16);
    format!("border-color: hsl({hue}, 65%, 55%);")
}

/// What a delete confirmation is about.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DeleteKind {
    Post,
    Reply,
    Category,
}

impl DeleteKind {
    pub fn title(self) -> &'static str {
        match self {
            DeleteKind::Post => "Delete post?",
            DeleteKind::Reply => "Delete reply?",
            DeleteKind::Category => "Delete category?",
        }
    }
}

/// The message a delete confirmation asks about, and what it is.
pub type PendingDelete = Signal<Option<(MessageId, DeleteKind)>>;

/// Delete confirmation shared by every forum view: set `pending` to ask.
#[component]
pub fn DeleteConfirm(
    pending: PendingDelete,
    /// Called with the deleted message's id once its delete is queued
    #[props(default)]
    on_deleted: Option<EventHandler<MessageId>>,
) -> Element {
    let mut error = use_signal(|| None::<String>);
    let Some((id, kind)) = pending.read().clone() else {
        return rsx! {};
    };
    let mut close = move || {
        error.set(None);
        pending.set(None);
    };
    let mut confirm = move || match super::delete_message(id.clone()) {
        Ok(()) => {
            close();
            if let Some(done) = on_deleted {
                done.call(id.clone());
            }
        }
        Err(e) => error.set(Some(format!("Failed to delete: {e}"))),
    };
    let mut confirm2 = confirm.clone();
    rsx! {
        div {
            class: "fixed inset-0 bg-black/50 flex items-center justify-center z-50",
            onclick: move |_| close(),
            // Escape cancels; Enter deletes (the Delete button has focus).
            onkeydown: move |e: KeyboardEvent| {
                if e.key() == Key::Escape {
                    close();
                }
            },
            div {
                "data-testid": "forum-delete-dialog",
                class: "bg-panel rounded-lg shadow-xl p-6 max-w-sm mx-4",
                onclick: move |e| e.stop_propagation(),
                h3 { "data-testid": "forum-delete-title", class: "text-lg font-semibold text-text mb-2", "{kind.title()}" }
                if kind == DeleteKind::Category {
                    p { "data-testid": "forum-delete-category-note", class: "text-text-muted text-sm mb-2",
                        "Posts in this category will move to the board's front page."
                    }
                }
                p { class: "text-text-muted text-sm mb-4", "This action cannot be undone." }
                if let Some(err) = error() {
                    p { "data-testid": "forum-delete-error", class: "text-sm text-red-500 mb-4", "{err}" }
                }
                div { class: "flex gap-3 justify-end",
                    button {
                        "data-testid": "forum-delete-cancel",
                        class: "px-4 py-2 rounded-lg bg-surface hover:bg-surface-hover text-text",
                        onclick: move |_| close(),
                        "Cancel"
                    }
                    button {
                        "data-testid": "forum-delete-confirm",
                        class: "px-4 py-2 rounded-lg bg-red-500 hover:bg-red-600 text-white",
                        onmounted: move |cx| {
                            let element = cx.data();
                            crate::util::safe_spawn_local(async move {
                                let _ = element.set_focus(true).await;
                            });
                        },
                        onclick: move |_| confirm(),
                        onkeydown: move |e: KeyboardEvent| {
                            if e.key() == Key::Enter {
                                e.prevent_default();
                                confirm2();
                            }
                        },
                        "Delete"
                    }
                }
            }
        }
    }
}

/// Whether an edit can be saved: it changed something, has content, and
/// fits the board's limits (FreeTalk's `MessageEditForm`).
pub fn edit_can_save(
    title: &str,
    text: &str,
    orig_title: &str,
    orig_text: &str,
    max_title: usize,
    max_text: usize,
) -> bool {
    !text.is_empty()
        && title.len() <= max_title
        && text.len() <= max_text
        && (title != orig_title || text != orig_text)
}

/// The key that saves an edit: Ctrl+Enter (or Cmd+Enter) on posts, Enter on
/// replies, where Shift+Enter makes a newline.
fn saves_on_enter(style: CardStyle, modifiers: &Modifiers) -> bool {
    if style == CardStyle::Reply {
        !modifiers.shift()
    } else {
        modifiers.ctrl() || modifiers.meta()
    }
}

/// A reaction chip's text: the emoji, with the count only above one.
fn reaction_label(emoji: &str, count: usize) -> String {
    if count > 1 {
        format!("{emoji} {count}")
    } else {
        emoji.to_string()
    }
}

/// Who reacted, for the chip's tooltip: "You" first, then the others.
fn reactor_names(board: &BoardView, who: &[river_core::room_state::member::MemberId]) -> String {
    let mine = board
        .self_id
        .filter(|s| who.contains(s))
        .map(|_| "You".to_string());
    mine.into_iter()
        .chain(
            who.iter()
                .filter(|id| Some(**id) != board.self_id)
                .map(|id| board.member_name(id)),
        )
        .collect::<Vec<_>>()
        .join(", ")
}

#[component]
pub fn MessageCard(
    board: BoardView,
    message: ForumMessage,
    style: CardStyle,
    #[props(default)] depth: u32,
    /// Set to ask for deletion confirmation
    pending_delete: PendingDelete,
    /// Reply composer target
    #[props(default)]
    on_reply: Option<EventHandler<MessageId>>,
    #[props(default)] on_open: Option<EventHandler<MessageId>>,
    /// The reply a permalink points at: scrolled to and highlighted
    #[props(default)]
    highlight: Option<MessageId>,
    /// Unread messages in this post's thread (a summary card's badge)
    #[props(default)]
    unread: usize,
    /// Replies after this time (ms) are marked new (the thread as it was
    /// read before it was opened)
    #[props(default)]
    new_after: Option<i64>,
) -> Element {
    let mut editing = use_signal(|| false);
    // "copied!" on the copy-link button until the pointer leaves it.
    let mut link_copied = use_signal(|| false);
    let mut history_open = use_signal(|| false);
    let mut edit_title = use_signal(String::new);
    let mut edit_text = use_signal(String::new);
    // The edit form's Preview tab (as the composer's).
    let mut edit_preview = use_signal(|| false);
    let mut picker_open = use_signal(|| false);
    // Why the last edit or reaction could not be sent.
    let mut action_error = use_signal(|| None::<String>);
    let msg = message.clone();
    let id = msg.id.clone();
    // The edit textarea's DOM id, for its markdown toolbar.
    let edit_area_id = format!("forum-edit-text-{}", msg.id_string());
    let author_id = msg.author_id;
    // On a public board's read-only view the board is not in ROOMS, so the
    // member modal (which reads CURRENT_ROOM) would show the wrong member.
    let visitor = try_consume_context::<super::public_board::PublicBoardView>().is_some();
    let member_info = !visitor;
    let highlighted = highlight.as_ref() == Some(&id);
    let history = board.revisions.get(&id).cloned().unwrap_or_default();
    let has_history = history.len() > 1;
    // A visitor's link always opens the read-only view; a member's does on a
    // public board, for readers who are not members.
    let link = super::permalink::permalink_for(&board, &id);
    let share_url = link.share_url(visitor || board.is_public);
    // What "quote" and "+quote" take: the text selected in this card's body
    // when the button is pressed, else the whole text.
    let mut picked = use_signal(|| None::<String>);
    let quote = super::quote::Quote {
        id: id.clone(),
        author: msg.author_name.clone(),
        text: msg.text.clone(),
        link,
    };
    // This post's own action, if this device made it (forum::feedback).
    let outcome = super::feedback::records_snapshot()
        .iter()
        .find(|r| r.board == board.owner_vk && (r.messages.contains(&id) || matches!(&r.action, super::feedback::ForumAction::Edit { target, .. } if *target == id)))
        .map(|r| (r.outcome.clone(), r.id));
    let is_new = style == CardStyle::Reply
        && !msg.is_self
        && new_after.is_some_and(|t| msg.time.timestamp_millis() > t);
    crate::util::signal_guard::anchor();
    let collected = match super::quote::QUOTES.try_read() {
        Ok(q) => q.iter().any(|q| q.id == id),
        Err(_) => {
            crate::util::signal_guard::schedule_nudge();
            false
        }
    };

    let time = crate::util::format_utc_as_local_time(msg.time.timestamp_millis());
    let full_time = crate::util::format_utc_as_full_datetime(msg.time.timestamp_millis());
    // A future-dated message is shown at "now", in italics, marked "~" on
    // cards (FreeTalk's MessageHeader).
    let (time, full_time) = if msg.time_clamped {
        (
            if style == CardStyle::Reply {
                time
            } else {
                format!("~{time}")
            },
            format!("{full_time} (sender's clock may be incorrect)"),
        )
    } else {
        (time, full_time)
    };
    let time_class = if msg.time_clamped {
        "text-xs text-text-muted italic"
    } else {
        "text-xs text-text-muted"
    };
    // Phase 7: file references come out of the text and show as images
    // (crate::files), as the board index allows.
    let (body_text, file_refs) = crate::files::refs_of(&msg.text);
    let images = (!file_refs.is_empty()).then(|| {
        (
            crate::files::view::ref_views(&board.images, file_refs),
            board.images.allowed.contains(&id),
            board.room_for(Some(&id)),
        )
    });
    let (shown, cut) = if style == CardStyle::Summary {
        truncate(&body_text, 8, 512)
    } else {
        (body_text.clone(), false)
    };
    let html = super::render::post_to_html(&shown);
    let title = if style == CardStyle::Summary {
        truncate(&msg.title, 1, 48).0
    } else {
        msg.title.clone()
    };
    let avatar_class = format!(
        "msg-avatar{}{}",
        if msg.author_hue.is_some() {
            " msg-avatar-hued"
        } else {
            ""
        },
        if msg.is_self { " msg-avatar-self" } else { "" },
    );
    // Cards get FreeTalk's larger header avatar.
    let avatar_style = {
        let size = (style != CardStyle::Reply).then_some("--avatar-size: 48px");
        let parts: Vec<String> = size
            .map(str::to_string)
            .into_iter()
            .chain(avatar::avatar_style(msg.author_hue))
            .collect();
        (!parts.is_empty()).then(|| parts.join("; "))
    };
    let initials = avatar::initials(&msg.author_name);
    let author_is_admin = author_id
        == river_core::room_state::member::MemberId::from(&board.owner_vk)
        || board.admins.contains(&author_id);
    let border = thread_line_style(msg.author_hue, &author_id);
    let can_act = board.can_act();
    let is_poll = board.polls.contains_key(&id);
    let (max_title, max_text) = (board.max_title_size, board.max_message_size);
    let save = {
        let id = id.clone();
        move || {
            let sent = super::edit_post(
                id.clone(),
                edit_title.peek().clone(),
                edit_text.peek().clone(),
            );
            match sent {
                Ok(()) => {
                    action_error.set(None);
                    editing.set(false);
                }
                Err(err) => action_error.set(Some(format!("Failed to save: {err}"))),
            }
        }
    };

    let mut sorted_reactions: Vec<_> = msg.reactions.iter().collect();
    sorted_reactions.sort_by_key(|(e, _)| e.as_str());

    let body = rsx! {
        div { class: "flex items-center gap-3 mb-2",
            div {
                class: "{avatar_class}",
                style: avatar_style,
                onclick: move |e| {
                    e.stop_propagation();
                    if member_info {
                        crate::util::defer(move || {
                            MEMBER_INFO_MODAL.with_mut(|m| m.member = Some(author_id));
                        });
                    }
                },
                "{initials}"
            }
            span { class: "font-medium text-text", "{msg.author_name}" }
            if msg.is_self && style == CardStyle::Reply {
                span { class: "text-xs text-accent", "(you)" }
            }
            if author_is_admin {
                span { class: "text-sm", title: "Owner or admin", "👑" }
            }
            span { class: "{time_class}", title: "{full_time}", "{time}" }
            if msg.edited && has_history {
                button {
                    "data-testid": "forum-edited-label",
                    class: "text-xs text-text-muted hover:text-accent underline decoration-dotted",
                    title: "Show the edit history",
                    onclick: move |e| {
                        e.stop_propagation();
                        history_open.set(true);
                    },
                    "(edited)"
                }
            } else if msg.edited {
                span { class: "text-xs text-text-muted", "(edited)" }
            }
            if is_new {
                span { "data-testid": "forum-reply-new", class: "px-1.5 rounded bg-accent text-text-inverse text-xs font-semibold", "new" }
            }
            if style == CardStyle::Summary {
                super::unread::UnreadBadge { count: unread, testid: "forum-unread-badge" }
            }
            if let Some((outcome, record)) = outcome.clone() {
                super::feedback::OutcomeBadge { outcome, record: Some(record) }
            }
            super::reports::ApprovalBadge { board: board.clone(), id: id.clone() }
        }
        if *editing.read() {
            div {
                "data-testid": "forum-edit-form",
                class: "space-y-3",
                // A click inside the form must not open the post (list cards).
                onclick: move |e| e.stop_propagation(),
                div { class: "space-y-1",
                    div { class: "flex items-center justify-between",
                        span { class: "text-xs text-text-muted", "Title (optional)" }
                        span {
                            "data-testid": "forum-edit-title-count",
                            class: if edit_title.read().len() > max_title { "text-xs text-red-400" } else { "text-xs text-text-muted" },
                            "{edit_title.read().len()}/{max_title}"
                        }
                    }
                    input {
                        "data-testid": "forum-edit-title",
                        r#type: "text",
                        class: "w-full px-3 py-2 rounded-lg bg-surface border border-border text-text",
                        placeholder: "Title (optional)",
                        maxlength: max_title as i64,
                        value: "{edit_title}",
                        oninput: move |e| edit_title.set(e.value().replace(['\n', '\r'], "")),
                        onkeydown: move |e: KeyboardEvent| {
                            if e.key() == Key::Escape {
                                editing.set(false);
                            }
                        },
                    }
                }
                div { class: "space-y-1",
                    div { class: "flex items-center justify-between",
                        span { class: "text-xs text-text-muted", "Content" }
                        span {
                            "data-testid": "forum-edit-text-count",
                            class: if edit_text.read().len() > max_text { "text-xs text-red-400" } else { "text-xs text-text-muted" },
                            "{edit_text.read().len()}/{max_text}"
                        }
                    }
                    div { class: "flex flex-wrap items-center justify-between gap-2",
                        div { class: "flex items-center gap-1", role: "tablist",
                            button {
                                "data-testid": "forum-edit-write-tab",
                                r#type: "button",
                                role: "tab",
                                "aria-selected": "{!edit_preview()}",
                                class: if edit_preview() { "px-3 py-1 rounded-lg text-sm text-text-muted hover:text-text" } else { "px-3 py-1 rounded-lg text-sm bg-surface text-text font-medium" },
                                onclick: move |_| edit_preview.set(false),
                                "Write"
                            }
                            button {
                                "data-testid": "forum-edit-preview-tab",
                                r#type: "button",
                                role: "tab",
                                "aria-selected": "{edit_preview()}",
                                class: if edit_preview() { "px-3 py-1 rounded-lg text-sm bg-surface text-text font-medium" } else { "px-3 py-1 rounded-lg text-sm text-text-muted hover:text-text" },
                                onclick: move |_| edit_preview.set(true),
                                "Preview"
                            }
                        }
                        if !edit_preview() {
                            super::markdown_toolbar::MarkdownToolbar {
                                text: edit_text,
                                textarea_id: edit_area_id.clone(),
                                testid: "forum-edit-toolbar",
                            }
                        }
                    }
                    if edit_preview() {
                        div {
                            "data-testid": "forum-edit-preview",
                            class: "min-h-[100px] px-3 py-2 rounded-lg bg-surface border border-border",
                            if edit_text.read().trim().is_empty() {
                                p { class: "text-text-muted text-sm", "Nothing to preview." }
                            } else {
                                div {
                                    class: "prose dark:prose-invert max-w-none text-text",
                                    "data-forum-body": "true",
                                    dangerous_inner_html: "{super::render::post_to_html(&edit_text.read())}",
                                }
                            }
                        }
                    }
                    textarea {
                        "data-testid": "forum-edit-text",
                        id: "{edit_area_id}",
                        class: if edit_preview() { "hidden" } else { "w-full px-3 py-2 rounded-lg bg-surface border border-border text-text resize-y min-h-[100px]" },
                        value: "{edit_text}",
                        onmounted: move |cx| {
                            let element = cx.data();
                            crate::util::safe_spawn_local(async move {
                                let _ = element.set_focus(true).await;
                            });
                        },
                        oninput: move |e| edit_text.set(e.value()),
                        onkeydown: {
                            let mut save = save.clone();
                            let (orig_title, orig_text) = (msg.title.clone(), msg.text.clone());
                            move |e: KeyboardEvent| {
                                if e.key() == Key::Escape {
                                    editing.set(false);
                                } else if e.key() == Key::Enter && saves_on_enter(style, &e.modifiers()) {
                                    e.prevent_default();
                                    let (t, x) = (edit_title.peek().clone(), edit_text.peek().clone());
                                    if edit_can_save(&t, &x, &orig_title, &orig_text, max_title, max_text) {
                                        save();
                                    } else if t == orig_title && x == orig_text {
                                        editing.set(false);
                                    }
                                }
                            }
                        },
                    }
                }
                div { class: "flex gap-2",
                    button {
                        "data-testid": "forum-edit-cancel",
                        class: "px-3 py-1 rounded bg-surface hover:bg-surface-hover text-text",
                        onclick: move |_| editing.set(false),
                        "Cancel"
                    }
                    button {
                        "data-testid": "forum-edit-save",
                        class: "px-3 py-1 rounded bg-accent text-text-inverse disabled:opacity-50 disabled:cursor-not-allowed",
                        disabled: !edit_can_save(
                            &edit_title.read(),
                            &edit_text.read(),
                            &msg.title,
                            &msg.text,
                            max_title,
                            max_text,
                        ),
                        onclick: {
                            let mut save = save.clone();
                            move |_| save()
                        },
                        "Save"
                    }
                }
            }
        } else {
            // Phase 5: a repost credits the original author; the signature
            // is the reposter's.
            if let Some(r) = board.reposts.get(&id) {
                p {
                    "data-testid": "forum-repost-credit",
                    class: "mb-2 px-3 py-2 rounded-lg bg-surface text-sm text-text-muted",
                    "↪ {r.credit(&msg.author_name)}"
                }
            }
            if !title.is_empty() {
                h2 {
                    class: match style {
                        CardStyle::Reply => "font-semibold text-text mb-1",
                        CardStyle::Summary => "text-xl font-bold text-text mb-2",
                        CardStyle::Full => "text-3xl font-bold text-text mb-4",
                    },
                    "{title}"
                }
            }
            div {
                class: "prose dark:prose-invert max-w-none text-text",
                "data-forum-body": "true",
                "data-quote-source": "{msg.id_string()}",
                dangerous_inner_html: "{html}",
            }
            if let Some((refs, allowed, room)) = images {
                crate::files::view::PostImages {
                    post: id.clone(),
                    room,
                    refs,
                    allowed,
                    author: msg.author_name.clone(),
                    compact: style == CardStyle::Summary,
                }
            }
            if cut {
                span { class: "text-accent text-sm", "Read more →" }
            }
            if is_poll {
                super::poll_view::PollBlock { board: board.clone(), id: id.clone(), summary: style == CardStyle::Summary }
            }
        }
        if let Some(err) = action_error() {
            p { "data-testid": "forum-action-error", class: "text-sm text-red-500 mt-2", "{err}" }
        }
        if history_open() {
            super::edit_history::EditHistoryModal {
                message: msg.clone(),
                revisions: history.clone(),
                on_close: move |_| history_open.set(false),
            }
        }
        div { class: "flex flex-wrap items-center gap-2 mt-2",
            for (emoji, who) in sorted_reactions {
                {
                    let mine = board.self_id.is_some_and(|s| who.contains(&s));
                    let tip = reactor_names(&board, who);
                    let label = reaction_label(emoji, who.len());
                    let e = emoji.clone();
                    let target = id.clone();
                    let board = board.clone();
                    // Only your own reaction toggles, as in FreeTalk: clicking
                    // someone else's does nothing.
                    rsx! {
                        if mine {
                            button {
                                key: "{emoji}",
                                "data-testid": "forum-reaction-item-{emoji}",
                                class: "px-2 py-0.5 rounded-full bg-surface ring-1 ring-accent text-sm cursor-pointer",
                                title: "{tip}",
                                onclick: move |ev| {
                                    ev.stop_propagation();
                                    if can_act {
                                        if let Err(err) = super::toggle_reaction(&board, target.clone(), e.clone()) {
                                            action_error.set(Some(format!("Failed to react: {err}")));
                                        }
                                    }
                                },
                                "{label}"
                            }
                        } else {
                            span {
                                key: "{emoji}",
                                "data-testid": "forum-reaction-item-{emoji}",
                                class: "px-2 py-0.5 rounded-full bg-surface text-sm",
                                title: "{tip}",
                                "{label}"
                            }
                        }
                    }
                }
            }
        }
        // The hover menu, as FreeTalk had it: top-right of the card, shown on
        // hover (always on small touch screens, which have no hover), and kept
        // open while the emoji picker is.
        if !editing() {
            div {
                "data-testid": "forum-action-menu",
                class: if picker_open() {
                    "absolute right-2 top-2 z-30 flex items-center gap-1 bg-panel rounded-lg shadow border border-border px-1 py-0.5"
                } else {
                    "absolute right-2 top-2 z-30 flex md:hidden md:group-hover:flex items-center gap-1 bg-panel rounded-lg shadow border border-border px-1 py-0.5"
                },
                onclick: move |e| e.stop_propagation(),
                button {
                    "data-testid": "forum-copy-link-button",
                    class: "text-sm text-text-muted hover:text-accent px-1",
                    title: "Copy a link to this",
                    onclick: {
                        let url = share_url.clone();
                        move |e: MouseEvent| {
                            e.stop_propagation();
                            crate::util::copy_to_clipboard(&url);
                            link_copied.set(true);
                        }
                    },
                    onmouseleave: move |_| link_copied.set(false),
                    "{super::permalink::copy_label(link_copied())}"
                }
                if can_act {
                    div { class: "relative",
                        button {
                            "data-testid": "forum-react-button",
                            class: "text-sm text-text-muted hover:text-accent px-1",
                            onclick: move |e| {
                                e.stop_propagation();
                                picker_open.set(!picker_open());
                            },
                            "+😀"
                        }
                        if picker_open() {
                            // Click-outside backdrop: closes the picker, and keeps
                            // the click from opening the post under it.
                            div {
                                "data-testid": "forum-react-backdrop",
                                class: "fixed inset-0 z-40",
                                onclick: move |e| {
                                    e.stop_propagation();
                                    picker_open.set(false);
                                },
                            }
                            div {
                                class: "absolute right-0 top-full mt-1 p-2 bg-panel rounded-lg shadow-lg border border-border z-50 grid grid-cols-4 gap-1 w-max",
                                onclick: move |e| e.stop_propagation(),
                                for emoji in FREQUENT_EMOJIS.iter() {
                                    {
                                        let e = emoji.to_string();
                                        let target = id.clone();
                                        let board = board.clone();
                                        rsx! {
                                            button {
                                                key: "{emoji}",
                                                "data-testid": "forum-react-option-{emoji}",
                                                class: "w-10 h-10 flex items-center justify-center rounded-lg hover:bg-surface text-xl leading-none",
                                                onclick: move |_| {
                                                    if let Err(err) = super::toggle_reaction(&board, target.clone(), e.clone()) {
                                                        action_error.set(Some(format!("Failed to react: {err}")));
                                                    }
                                                    picker_open.set(false);
                                                },
                                                "{emoji}"
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                if let Some(on_reply) = on_reply.filter(|_| can_act) {
                    button {
                        "data-testid": "forum-reply-button",
                        class: "text-sm text-text-muted hover:text-accent px-1",
                        onclick: {
                            let id = id.clone();
                            move |e: MouseEvent| {
                                e.stop_propagation();
                                on_reply.call(id.clone());
                            }
                        },
                        "reply"
                    }
                }
                if has_history {
                    button {
                        "data-testid": "forum-history-button",
                        class: "text-sm text-text-muted hover:text-accent px-1",
                        title: "Show the edit history",
                        onclick: move |e: MouseEvent| {
                            e.stop_propagation();
                            history_open.set(true);
                        },
                        "history"
                    }
                }
                if can_act {
                    button {
                        "data-testid": "forum-quote-button",
                        class: "text-sm text-text-muted hover:text-accent px-1",
                        title: "Reply quoting this (or the text you selected in it)",
                        onmousedown: {
                            let source = msg.id_string();
                            move |_| picked.set(super::quote::selection_in(&source))
                        },
                        onclick: {
                            let (quote, source) = (quote.clone(), msg.id_string());
                            move |e: MouseEvent| {
                                e.stop_propagation();
                                let mut q = quote.clone();
                                if let Some(sel) = picked.take().or_else(|| super::quote::selection_in(&source)) {
                                    q.text = sel;
                                }
                                super::quote::open_with(q.id.clone(), super::quote::quotes_markdown(&[q]));
                            }
                        },
                        "quote"
                    }
                    button {
                        "data-testid": "forum-multiquote-button",
                        "data-selected": "{collected}",
                        class: if collected { "text-sm text-accent font-medium px-1" } else { "text-sm text-text-muted hover:text-accent px-1" },
                        title: if collected { "Take this out of the quotes" } else { "Add this to the quotes for one reply" },
                        onmousedown: {
                            let source = msg.id_string();
                            move |_| picked.set(super::quote::selection_in(&source))
                        },
                        onclick: {
                            let (quote, source) = (quote.clone(), msg.id_string());
                            move |e: MouseEvent| {
                                e.stop_propagation();
                                let mut q = quote.clone();
                                if let Some(sel) = picked.take().or_else(|| super::quote::selection_in(&source)) {
                                    q.text = sel;
                                }
                                crate::util::defer(move || {
                                    super::quote::toggle_collected(&mut super::quote::QUOTES.write(), q);
                                });
                            }
                        },
                        if collected { "−quote" } else { "+quote" }
                    }
                }
                // A poll is edited through its own records (`poll_view`).
                if msg.is_self && can_act && !is_poll && !board.reposts.contains_key(&id) {
                    button {
                        "data-testid": "forum-edit-button",
                        class: "text-sm text-text-muted hover:text-text px-1",
                        onclick: {
                            let (t, x) = (msg.title.clone(), msg.text.clone());
                            move |e: MouseEvent| {
                                e.stop_propagation();
                                edit_title.set(t.clone());
                                edit_text.set(x.clone());
                                edit_preview.set(false);
                                editing.set(true);
                            }
                        },
                        "edit"
                    }
                }
                if msg.is_self && can_act {
                    button {
                        "data-testid": "forum-delete-button",
                        class: "text-sm text-text-muted hover:text-red-500 px-1",
                        onclick: {
                            let id = id.clone();
                            move |e: MouseEvent| {
                                e.stop_propagation();
                                let kind = if style == CardStyle::Reply {
                                    DeleteKind::Reply
                                } else {
                                    DeleteKind::Post
                                };
                                pending_delete.set(Some((id.clone(), kind)));
                            }
                        },
                        "delete"
                    }
                }
                super::reports::ReportButton { board: board.clone(), post: msg.clone() }
                if style == CardStyle::Reply {
                    super::reports::AuthorHideButton { board: board.clone(), reply: msg.clone() }
                    super::moderate::ModerateMenu { board: board.clone(), post: msg.clone(), thread: false }
                }
            }
        }
    };

    match style {
        CardStyle::Reply => {
            let replies = board.replies_to(&id);
            let indent = if depth == 0 {
                ""
            } else if depth == 1 {
                "ml-6"
            } else {
                "ml-12"
            };
            rsx! {
                div { class: "{indent}", "data-testid": "forum-reply-item-{msg.id_string()}",
                    div {
                        class: if highlighted {
                            "relative group border-l-2 border-border pl-4 pr-2 py-2 rounded-r-lg bg-accent/10 ring-2 ring-accent scroll-mt-24"
                        } else {
                            "relative group border-l-2 border-border pl-4 pr-2 py-2"
                        },
                        "data-permalink-target": highlighted.then_some("true"),
                        style: "{border}",
                        // A permalink's reply: bring it into view once it exists
                        // (also when it arrives after the board's first sync).
                        onmounted: move |cx| {
                            if highlighted {
                                let element = cx.data();
                                crate::util::safe_spawn_local(async move {
                                    let _ = element.scroll_to(ScrollBehavior::Smooth).await;
                                });
                            }
                        },
                        {body}
                    }
                    for reply in replies {
                        MessageCard {
                            key: "{reply.id_string()}",
                            board: board.clone(),
                            message: reply.clone(),
                            style: CardStyle::Reply,
                            depth: depth + 1,
                            pending_delete,
                            on_reply,
                            highlight: highlight.clone(),
                            new_after,
                        }
                    }
                }
            }
        }
        _ => rsx! {
            div {
                "data-testid": "forum-post-item-{msg.id_string()}",
                class: if on_open.is_some() {
                    "relative group bg-panel rounded-2xl border border-border shadow-sm p-6 hover:border-accent/50 transition-colors cursor-pointer"
                } else {
                    "relative group bg-panel rounded-2xl border border-border shadow-sm p-8"
                },
                onclick: move |_| {
                    if let Some(open) = on_open {
                        open.call(message.id.clone());
                    }
                },
                {body}
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use super::truncate;

    #[test]
    fn thread_lines_are_coloured_per_author() {
        use freenet_scaffold::util::FastHash;
        use river_core::room_state::member::MemberId;
        let (a, b) = (MemberId(FastHash(10)), MemberId(FastHash(-375)));
        assert_eq!(
            super::thread_line_style(Some(200), &a),
            "border-color: hsl(200, 65%, 55%);"
        );
        assert_eq!(
            super::thread_line_style(None, &a),
            "border-color: hsl(10, 65%, 55%);"
        );
        assert_eq!(
            super::thread_line_style(None, &b),
            "border-color: hsl(15, 65%, 55%);"
        );
    }

    #[test]
    fn edits_save_only_when_changed_and_within_limits() {
        use super::edit_can_save;
        assert!(!edit_can_save("t", "x", "t", "x", 10, 10), "unchanged");
        assert!(edit_can_save("t2", "x", "t", "x", 10, 10), "title changed");
        assert!(edit_can_save("t", "y", "t", "x", 10, 10), "text changed");
        assert!(!edit_can_save("t", "", "t", "x", 10, 10), "empty");
        assert!(
            !edit_can_save("t", "toolong", "t", "x", 10, 3),
            "over text limit"
        );
        assert!(
            !edit_can_save("toolong", "x", "t", "x", 3, 10),
            "over title limit"
        );
    }

    #[test]
    fn reaction_counts_show_above_one() {
        assert_eq!(super::reaction_label("👍", 1), "👍");
        assert_eq!(super::reaction_label("👍", 3), "👍 3");
    }

    #[test]
    fn truncate_cuts_lines_and_chars() {
        assert_eq!(truncate("a\nb\nc", 2, 100), ("a\nb".to_string(), true));
        assert_eq!(truncate("abcdef", 5, 3), ("abc…".to_string(), true));
        assert_eq!(truncate("ab", 5, 3), ("ab".to_string(), false));
    }
}
