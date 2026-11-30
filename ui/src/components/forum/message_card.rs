//! A post or reply: card style in post lists, threaded style for replies.

use super::{BoardView, ForumMessage};
use crate::components::app::MEMBER_INFO_MODAL;
use crate::components::conversation::avatar;
use crate::components::conversation::emoji_picker::FREQUENT_EMOJIS;
use crate::components::conversation::markdown::message_to_html;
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

/// Delete confirmation shared by every forum view: set `pending` to ask.
#[component]
pub fn DeleteConfirm(pending: Signal<Option<MessageId>>) -> Element {
    let mut error = use_signal(|| None::<String>);
    let Some(id) = pending.read().clone() else {
        return rsx! {};
    };
    let mut close = move || {
        error.set(None);
        pending.set(None);
    };
    rsx! {
        div {
            class: "fixed inset-0 bg-black/50 flex items-center justify-center z-50",
            onclick: move |_| close(),
            div {
                class: "bg-panel rounded-lg shadow-xl p-6 max-w-sm mx-4",
                onclick: move |e| e.stop_propagation(),
                h3 { class: "text-lg font-semibold text-text mb-2", "Delete?" }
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
                        onclick: move |_| match super::delete_message(id.clone()) {
                            Ok(()) => close(),
                            Err(e) => error.set(Some(format!("Failed to delete: {e}"))),
                        },
                        "Delete"
                    }
                }
            }
        }
    }
}

#[component]
pub fn MessageCard(
    board: BoardView,
    message: ForumMessage,
    style: CardStyle,
    #[props(default)] depth: u32,
    /// Set to ask for deletion confirmation
    pending_delete: Signal<Option<MessageId>>,
    /// Reply composer target
    #[props(default)]
    on_reply: Option<EventHandler<MessageId>>,
    #[props(default)] on_open: Option<EventHandler<MessageId>>,
) -> Element {
    let mut editing = use_signal(|| false);
    let mut edit_title = use_signal(String::new);
    let mut edit_text = use_signal(String::new);
    let mut picker_open = use_signal(|| false);
    // Why the last edit or reaction could not be sent.
    let mut action_error = use_signal(|| None::<String>);
    let msg = message.clone();
    let id = msg.id.clone();
    let author_id = msg.author_id;

    let time = crate::util::format_utc_as_local_time(msg.time.timestamp_millis());
    let full_time = crate::util::format_utc_as_full_datetime(msg.time.timestamp_millis());
    // A future-dated message is shown at "now", marked as approximate.
    let (time, full_time) = if msg.time_clamped {
        (
            format!("~{time}"),
            format!("{full_time} (sender's clock may be incorrect)"),
        )
    } else {
        (time, full_time)
    };
    let (shown, cut) = if style == CardStyle::Summary {
        truncate(&msg.text, 8, 512)
    } else {
        (msg.text.clone(), false)
    };
    let html = message_to_html(&shown);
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
    let avatar_style = avatar::avatar_style(msg.author_hue);
    let initials = avatar::initials(&msg.author_name);
    let author_is_admin = author_id
        == river_core::room_state::member::MemberId::from(&board.owner_vk)
        || board.admins.contains(&author_id);
    let border = thread_line_style(msg.author_hue, &author_id);
    let can_act = board.can_act();

    let mut sorted_reactions: Vec<_> = msg.reactions.iter().collect();
    sorted_reactions.sort_by_key(|(e, _)| e.as_str());

    let body = rsx! {
        div { class: "flex items-center gap-3 mb-2",
            div {
                class: "{avatar_class}",
                style: avatar_style,
                onclick: move |e| {
                    e.stop_propagation();
                    crate::util::defer(move || {
                        MEMBER_INFO_MODAL.with_mut(|m| m.member = Some(author_id));
                    });
                },
                "{initials}"
            }
            span { class: "font-medium text-text", "{msg.author_name}" }
            if author_is_admin {
                span { class: "text-sm", title: "Owner or admin", "👑" }
            }
            span { class: "text-xs text-text-muted", title: "{full_time}", "{time}" }
            if msg.edited {
                span { class: "text-xs text-text-muted", "(edited)" }
            }
        }
        if *editing.read() {
            div { class: "space-y-2",
                input {
                    "data-testid": "forum-edit-title",
                    class: "w-full px-3 py-2 rounded-lg bg-surface border border-border text-text",
                    placeholder: "Title (optional)",
                    maxlength: board.max_title_size as i64,
                    value: "{edit_title}",
                    onclick: move |e| e.stop_propagation(),
                    oninput: move |e| edit_title.set(e.value().replace(['\n', '\r'], "")),
                }
                textarea {
                    "data-testid": "forum-edit-text",
                    class: "w-full px-3 py-2 rounded-lg bg-surface border border-border text-text min-h-[100px]",
                    value: "{edit_text}",
                    onclick: move |e| e.stop_propagation(),
                    oninput: move |e| edit_text.set(e.value()),
                }
                div { class: "flex gap-2",
                    button {
                        "data-testid": "forum-edit-cancel",
                        class: "px-3 py-1 rounded bg-surface hover:bg-surface-hover text-text",
                        onclick: move |e| {
                            e.stop_propagation();
                            editing.set(false);
                        },
                        "Cancel"
                    }
                    button {
                        "data-testid": "forum-edit-save",
                        class: "px-3 py-1 rounded bg-accent text-white disabled:opacity-50",
                        disabled: edit_text.read().is_empty()
                            || edit_title.read().len() > board.max_title_size
                            || edit_text.read().len() > board.max_message_size,
                        onclick: {
                            let id = id.clone();
                            move |e: MouseEvent| {
                                e.stop_propagation();
                                match super::edit_post(id.clone(), edit_title(), edit_text()) {
                                    Ok(()) => {
                                        action_error.set(None);
                                        editing.set(false);
                                    }
                                    Err(err) => action_error.set(Some(format!("Failed to save: {err}"))),
                                }
                            }
                        },
                        "Save"
                    }
                }
            }
        } else {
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
                dangerous_inner_html: "{html}",
            }
            if cut {
                span { class: "text-accent text-sm", "Read more →" }
            }
        }
        if let Some(err) = action_error() {
            p { "data-testid": "forum-action-error", class: "text-sm text-red-500 mt-2", "{err}" }
        }
        div { class: "flex flex-wrap items-center gap-2 mt-2",
            for (emoji, who) in sorted_reactions {
                {
                    let mine = board.self_id.is_some_and(|s| who.contains(&s));
                    let e = emoji.clone();
                    let target = id.clone();
                    let board = board.clone();
                    rsx! {
                        button {
                            key: "{emoji}",
                            "data-testid": "forum-reaction-item-{emoji}",
                            class: if mine { "px-2 py-0.5 rounded-full bg-surface ring-1 ring-accent text-sm" } else { "px-2 py-0.5 rounded-full bg-surface text-sm" },
                            onclick: move |ev| {
                                ev.stop_propagation();
                                if can_act {
                                    if let Err(err) = super::toggle_reaction(&board, target.clone(), e.clone()) {
                                        action_error.set(Some(format!("Failed to react: {err}")));
                                    }
                                }
                            },
                            "{emoji} {who.len()}"
                        }
                    }
                }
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
                        div {
                            class: "absolute left-0 top-full mt-1 p-2 bg-panel rounded-lg shadow-lg border border-border z-50 grid grid-cols-4 gap-1 w-max",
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
                if let Some(on_reply) = on_reply {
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
                if msg.is_self {
                    button {
                        "data-testid": "forum-edit-button",
                        class: "text-sm text-text-muted hover:text-text px-1",
                        onclick: {
                            let (t, x) = (msg.title.clone(), msg.text.clone());
                            move |e: MouseEvent| {
                                e.stop_propagation();
                                edit_title.set(t.clone());
                                edit_text.set(x.clone());
                                editing.set(true);
                            }
                        },
                        "edit"
                    }
                    button {
                        "data-testid": "forum-delete-button",
                        class: "text-sm text-text-muted hover:text-red-500 px-1",
                        onclick: {
                            let id = id.clone();
                            move |e: MouseEvent| {
                                e.stop_propagation();
                                pending_delete.set(Some(id.clone()));
                            }
                        },
                        "delete"
                    }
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
                        class: "relative border-l-2 border-border pl-4 py-2",
                        style: "{border}",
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
                        }
                    }
                }
            }
        }
        _ => rsx! {
            div {
                "data-testid": "forum-post-item-{msg.id_string()}",
                class: if on_open.is_some() {
                    "bg-panel rounded-2xl border border-border shadow-sm p-6 hover:border-accent/50 transition-colors cursor-pointer"
                } else {
                    "bg-panel rounded-2xl border border-border shadow-sm p-8"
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
    fn truncate_cuts_lines_and_chars() {
        assert_eq!(truncate("a\nb\nc", 2, 100), ("a\nb".to_string(), true));
        assert_eq!(truncate("abcdef", 5, 3), ("abc…".to_string(), true));
        assert_eq!(truncate("ab", 5, 3), ("ab".to_string(), false));
    }
}
