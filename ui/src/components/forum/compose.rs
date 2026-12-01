//! The compose modal for posts and replies (FreeTalk's PostInput).

use crate::components::conversation::emoji_picker::EmojiPicker;
use dioxus::prelude::*;
use river_core::room_state::message::MessageId;

/// What the composer is open for. `None` closed, `Some(None)` a new
/// top-level post (or a post into `CURRENT_CATEGORY`), `Some(Some(id))` a reply
/// to `id` or a post into category `id`.
pub static COMPOSE: GlobalSignal<Option<Option<MessageId>>> = Global::new(|| None);

/// Open the composer (from an event handler).
pub fn open_compose(target: Option<MessageId>) {
    crate::util::defer(move || *COMPOSE.write() = Some(target));
}

/// The first ~100 characters of a post or reply, on one line.
fn reply_preview_text(text: &str) -> String {
    const MAX: usize = 100;
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() > MAX {
        let cut: String = flat.chars().take(MAX).collect();
        format!("{}…", cut.trim_end())
    } else {
        flat
    }
}

#[component]
pub fn ComposeModal() -> Element {
    let mut title = use_signal(String::new);
    let mut text = use_signal(String::new);
    let mut show_emoji = use_signal(|| false);
    // Why the last Send failed; cleared on the next attempt.
    let mut error = use_signal(|| None::<String>);
    // The body textarea, for the title field's Enter.
    let mut body_el = use_signal(|| None::<std::rc::Rc<MountedData>>);
    // The Preview tab: the body rendered as the post will show.
    let mut preview = use_signal(|| false);
    // A poll (phase 4): the body is its question.
    let mut poll_on = use_signal(|| false);
    let mut poll_options = use_signal(|| vec![String::new(), String::new()]);
    let mut poll_multi = use_signal(|| false);
    let mut poll_hide = use_signal(|| false);
    let route = use_route::<super::routes::Route>();

    // The slot (board, target) whose draft the fields hold (forum::drafts).
    let mut loaded = use_signal(|| None::<(String, Option<String>)>);

    // Opening the composer for a target loads that target's saved draft;
    // then quotes (forum::quote) arriving through COMPOSE_INSERT are
    // appended to it and cleared here, synchronously
    // (dioxus-signal-safety.md). One effect, so the load always comes first.
    use_effect(move || {
        crate::util::signal_guard::anchor();
        let open = match COMPOSE.try_read() {
            Ok(c) => c.clone(),
            Err(_) => {
                crate::util::signal_guard::schedule_nudge();
                return;
            }
        };
        let board = match crate::components::app::CURRENT_ROOM.try_read() {
            Ok(c) => c
                .owner_key
                .map(|k| bs58::encode(k.as_bytes()).into_string()),
            Err(_) => {
                crate::util::signal_guard::schedule_nudge();
                return;
            }
        };
        let insert = match super::quote::COMPOSE_INSERT.try_read() {
            Ok(i) => i.clone(),
            Err(_) => {
                crate::util::signal_guard::schedule_nudge();
                return;
            }
        };
        let slot = match (open, board) {
            (Some(target), Some(board)) => Some((board, target.as_ref().map(super::id_string))),
            _ => None,
        };
        if slot.is_some() && *loaded.peek() != slot {
            let saved = slot.as_ref().and_then(|(b, t)| {
                super::drafts::find(&super::drafts::DRAFTS.peek(), b, t.as_deref()).cloned()
            });
            title.set(saved.as_ref().map(|d| d.title.clone()).unwrap_or_default());
            text.set(saved.map(|d| d.text).unwrap_or_default());
            preview.set(false);
            loaded.set(slot);
        }
        let Some(insert) = insert else { return };
        *super::quote::COMPOSE_INSERT.write() = None;
        let draft = text.peek().clone();
        text.set(super::quote::append_to_draft(&draft, &insert));
        preview.set(false);
    });

    // Whatever changes the fields (typing, the toolbar, an emoji, a quote)
    // keeps the loaded slot's draft; emptied fields drop it.
    use_effect(move || {
        let (t, x) = (title.read().clone(), text.read().clone());
        let Some((board, target)) = loaded.peek().clone() else {
            return;
        };
        let target = target.as_deref().and_then(super::parse_id);
        super::drafts::save_draft(board, target, t, x, String::new());
    });

    crate::util::signal_guard::anchor();
    let target = match COMPOSE.try_read() {
        Ok(c) => c.clone(),
        Err(_) => {
            crate::util::signal_guard::schedule_nudge();
            return rsx! {};
        }
    };
    let Some(target) = target else {
        return rsx! {};
    };
    let collected = match super::quote::QUOTES.try_read() {
        Ok(q) => q.len(),
        Err(_) => {
            crate::util::signal_guard::schedule_nudge();
            0
        }
    };
    let Some(board) = super::current_board() else {
        return rsx! {};
    };
    let target_msg = target.as_ref().and_then(|id| board.find(id)).cloned();
    // Author and preview from live board state (edits applied), never the
    // reply's quote snapshot, which is sent empty (freenet/river#482).
    let reply_preview = target_msg
        .as_ref()
        .filter(|m| !m.is_category())
        .map(|m| (m.author_name.clone(), reply_preview_text(&m.text)));
    // The × turns the reply into a top-level post: into the category being
    // viewed (or the one the open post lives in), else the board root.
    let viewed_category = match &route {
        super::routes::Route::Category { category_id, .. }
        | super::routes::Route::CategoryPage { category_id, .. } => super::parse_id(category_id)
            .filter(|id| board.find(id).is_some_and(|m| m.is_category())),
        super::routes::Route::Post { post_id, .. }
        | super::routes::Route::PostPage { post_id, .. }
        | super::routes::Route::PostReply { post_id, .. } => super::parse_id(post_id)
            .and_then(|id| board.find(&id))
            .and_then(|p| p.parent.as_ref())
            .and_then(|parent| board.find(parent))
            .filter(|m| m.is_category())
            .map(|m| m.id.clone()),
        _ => None,
    };
    let heading = match &target_msg {
        Some(m) if m.is_category() => format!("New post in {}", m.title),
        // A reply to a post (whose parent is a category or none) vs. to a reply.
        Some(m)
            if m.parent
                .as_ref()
                .and_then(|p| board.find(p))
                .is_none_or(|p| p.is_category()) =>
        {
            "Reply to Post".to_string()
        }
        Some(m) => format!("Reply to {}", m.author_name),
        None => "New post".to_string(),
    };
    let (max_title, max_text) = (board.max_title_size, board.max_message_size);
    // Phase 7: images, where this client may attach them (crate::files).
    let upload_target =
        crate::files::upload_target(&board, target.as_ref(), viewed_category.clone());
    crate::files::upload::set_target(upload_target.clone());
    let board_id = board.board_id();
    let has_draft = !title.read().trim().is_empty() || !text.read().trim().is_empty();
    let mut close = move || {
        error.set(None);
        crate::util::defer(|| *COMPOSE.write() = None);
        // Phase 7: uploads handed to sync leave the queue with the
        // composer (they keep syncing).
        crate::files::upload::clear_started();
    };
    let mut send = {
        let target = target.clone();
        let board_id = board_id.clone();
        move || {
            let body = text.peek().clone();
            // The same limits that disable Send: Ctrl+Enter skips the button,
            // and `maxlength` counts UTF-16 units, not the bytes checked here.
            if body.is_empty() || body.len() > max_text || title.peek().len() > max_title {
                return;
            }
            let sent = if *poll_on.peek() {
                let spec = super::polls::PollSpec {
                    title: title.peek().clone(),
                    question: body,
                    options: super::poll_view::clean_options(&poll_options.peek()),
                    multi: *poll_multi.peek(),
                    hide_results: *poll_hide.peek(),
                };
                if let Err(e) = spec.check(max_title) {
                    error.set(Some(e.text().to_string()));
                    return;
                }
                super::send_poll(target.clone(), spec)
            } else {
                super::send_post(title.peek().clone(), body, target.clone())
            };
            match sent {
                Ok(()) => {
                    title.set(String::new());
                    text.set(String::new());
                    error.set(None);
                    poll_on.set(false);
                    poll_options.set(vec![String::new(), String::new()]);
                    super::drafts::discard_draft(
                        board_id.clone(),
                        target.as_ref().map(super::id_string),
                    );
                    close();
                }
                Err(e) => error.set(Some(format!("Failed to send: {e}"))),
            }
        }
    };
    let mut send2 = send.clone();
    let poll_check = poll_on().then(|| {
        super::polls::PollSpec {
            title: title.read().clone(),
            question: text.read().clone(),
            options: super::poll_view::clean_options(&poll_options.read()),
            multi: poll_multi(),
            hide_results: poll_hide(),
        }
        .check(max_title)
    });
    let invalid = text.read().is_empty()
        || text.read().len() > max_text
        || title.read().len() > max_title
        || poll_check.is_some_and(|c| c.is_err());

    rsx! {
        div {
            class: "fixed inset-0 bg-black/50 flex items-center justify-center z-50",
            onclick: move |_| close(),
            div {
                "data-testid": "compose-modal",
                class: "bg-panel rounded-xl shadow-xl w-full max-w-2xl mx-4 max-h-[90vh] flex flex-col",
                onclick: move |e| e.stop_propagation(),
                div { class: "flex items-center justify-between px-6 py-4 border-b border-border",
                    h2 { class: "text-lg font-semibold text-text", "{heading}" }
                    button {
                        "data-testid": "compose-close-button",
                        class: "p-2 rounded-lg text-text-muted hover:text-text",
                        onclick: move |_| close(),
                        "✕"
                    }
                }
                div { class: "flex-1 overflow-y-auto px-6 py-4 space-y-4",
                    if let Some(err) = error() {
                        p { "data-testid": "compose-error", class: "text-sm text-red-500", "{err}" }
                    }
                    if let Some((author, preview)) = reply_preview {
                        div {
                            "data-testid": "compose-reply-preview",
                            class: "flex items-center gap-2 px-3 py-2 bg-surface border-l-2 border-accent rounded text-sm text-text-muted",
                            span { class: "flex-1 truncate",
                                span { class: "font-medium", "\u{21a9} Replying to @{author}: " }
                                "{preview}"
                            }
                            button {
                                "data-testid": "compose-reply-cancel",
                                r#type: "button",
                                class: "text-text-muted hover:text-text flex-shrink-0",
                                title: "Cancel reply",
                                onclick: {
                                    let (board_id, from) = (board_id.clone(), target.as_ref().map(super::id_string));
                                    move |_| {
                                        let into = viewed_category.clone();
                                        let (board_id, from) = (board_id.clone(), from.clone());
                                        crate::util::defer(move || {
                                            super::drafts::move_draft_now(
                                                &board_id,
                                                from,
                                                into.as_ref().map(super::id_string),
                                            );
                                            *COMPOSE.write() = Some(into);
                                        });
                                    }
                                },
                                "\u{00d7}"
                            }
                        }
                    }
                    div { class: "space-y-1",
                        div { class: "flex justify-between text-sm",
                            label { class: "text-text", "Title " span { class: "text-text-muted", "(optional)" } }
                            span { class: if title.read().len() > max_title { "text-xs text-red-400" } else { "text-xs text-text-muted" },
                                "{title.read().len()}/{max_title}"
                            }
                        }
                        input {
                            "data-testid": "compose-title-input",
                            r#type: "text",
                            class: "w-full px-4 py-2.5 bg-surface border border-border rounded-lg text-text",
                            placeholder: "Add a title...",
                            maxlength: max_title as i64,
                            value: "{title}",
                            oninput: move |e| title.set(e.value().replace(['\n', '\r'], "")),
                            // Enter moves on to the body; Escape closes.
                            onkeydown: move |e: KeyboardEvent| {
                                if e.key() == Key::Enter {
                                    e.prevent_default();
                                    if let Some(el) = body_el.peek().clone() {
                                        crate::util::safe_spawn_local(async move {
                                            let _ = el.set_focus(true).await;
                                        });
                                    }
                                } else if e.key() == Key::Escape {
                                    close();
                                }
                            },
                        }
                    }
                    div { class: "space-y-1",
                        div { class: "flex justify-between text-sm",
                            label { class: "text-text", if poll_on() { "Question" } else { "Post" } }
                            span { class: if text.read().len() > max_text { "text-xs text-red-400" } else { "text-xs text-text-muted" },
                                "{text.read().len()}/{max_text}"
                            }
                        }
                        div { class: "flex flex-wrap items-center justify-between gap-2",
                            div { class: "flex items-center gap-1", role: "tablist",
                                button {
                                    "data-testid": "compose-write-tab",
                                    r#type: "button",
                                    role: "tab",
                                    "aria-selected": "{!preview()}",
                                    class: if preview() { "px-3 py-1 rounded-lg text-sm text-text-muted hover:text-text" } else { "px-3 py-1 rounded-lg text-sm bg-surface text-text font-medium" },
                                    onclick: move |_| preview.set(false),
                                    "Write"
                                }
                                button {
                                    "data-testid": "compose-preview-tab",
                                    r#type: "button",
                                    role: "tab",
                                    "aria-selected": "{preview()}",
                                    class: if preview() { "px-3 py-1 rounded-lg text-sm bg-surface text-text font-medium" } else { "px-3 py-1 rounded-lg text-sm text-text-muted hover:text-text" },
                                    onclick: move |_| preview.set(true),
                                    "Preview"
                                }
                            }
                            if !preview() {
                                super::markdown_toolbar::MarkdownToolbar { text, textarea_id: "compose-text-input" }
                            }
                        }
                        if collected > 0 {
                            button {
                                "data-testid": "compose-insert-quotes",
                                r#type: "button",
                                class: "px-3 py-1 rounded-lg bg-surface hover:bg-surface-hover text-accent text-sm",
                                onclick: move |_| {
                                    crate::util::defer(|| {
                                        let quotes = std::mem::take(&mut *super::quote::QUOTES.write());
                                        *super::quote::COMPOSE_INSERT.write() =
                                            Some(super::quote::quotes_markdown(&quotes));
                                    });
                                },
                                if collected == 1 { "❝ Insert 1 quote" } else { "❝ Insert {collected} quotes" }
                            }
                        }
                        if preview() {
                            div {
                                "data-testid": "compose-preview",
                                class: "min-h-[120px] px-4 py-2.5 bg-surface border border-border rounded-lg",
                                if text.read().trim().is_empty() {
                                    p { class: "text-text-muted text-sm", "Nothing to preview." }
                                } else {
                                    div {
                                        class: "prose dark:prose-invert max-w-none text-text",
                                        "data-forum-body": "true",
                                        dangerous_inner_html: "{super::render::post_to_html(&text.read())}",
                                    }
                                }
                            }
                        }
                        div { class: if preview() { "hidden" } else { "flex gap-2 relative" },
                            div { class: "relative self-start pt-2",
                                button {
                                    "data-testid": "compose-emoji-button",
                                    class: "p-2 rounded-lg hover:bg-surface",
                                    title: "Insert emoji",
                                    onclick: move |_| show_emoji.set(!show_emoji()),
                                    "🙂"
                                }
                                if show_emoji() {
                                    div { class: "absolute bottom-full left-0 mb-2 z-50",
                                        EmojiPicker {
                                            on_select: move |emoji: String| {
                                                let cur = text.peek().clone();
                                                text.set(cur + &emoji);
                                            },
                                            on_close: move |_| show_emoji.set(false),
                                        }
                                    }
                                }
                            }
                            textarea {
                                "data-testid": "compose-text-input",
                                id: "compose-text-input",
                                class: "flex-1 px-4 py-2.5 bg-surface border border-border rounded-lg text-text resize-none min-h-[120px]",
                                placeholder: "Type your post... (Markdown supported)",
                                rows: "6",
                                value: "{text}",
                                onmounted: move |cx| body_el.set(Some(cx.data())),
                                oninput: move |e| text.set(e.value()),
                                onkeydown: move |e| {
                                    if e.key() == Key::Enter && (e.modifiers().ctrl() || e.modifiers().meta()) {
                                        e.prevent_default();
                                        send();
                                    } else if e.key() == Key::Escape {
                                        close();
                                    }
                                },
                            }
                        }
                    }
                }
                div { class: "px-6 pb-4 space-y-2 max-h-[40vh] overflow-y-auto",
                    if upload_target.is_some() {
                        crate::files::view::UploadPanel { zone_id: "compose-text-input" }
                    }
                    button {
                        "data-testid": "compose-poll-toggle",
                        r#type: "button",
                        "aria-pressed": "{poll_on()}",
                        class: if poll_on() { "px-3 py-1 rounded-lg text-sm bg-accent text-text-inverse" } else { "px-3 py-1 rounded-lg text-sm bg-surface hover:bg-surface-hover text-text" },
                        onclick: move |_| poll_on.set(!poll_on()),
                        if poll_on() { "📊 Remove poll" } else { "📊 Add a poll" }
                    }
                    if poll_on() {
                        div { "data-testid": "compose-poll", class: "space-y-2 rounded-lg border border-border p-3",
                            p { class: "text-xs text-text-muted",
                                "Your post's text is the poll's question. Two to ten options."
                            }
                            super::poll_view::PollOptionsInput { options: poll_options, testid: "compose-poll" }
                            label { class: "flex items-center gap-2 text-sm text-text",
                                input {
                                    "data-testid": "compose-poll-multi",
                                    r#type: "checkbox",
                                    checked: poll_multi(),
                                    onchange: move |e| poll_multi.set(e.checked()),
                                }
                                "Allow several choices"
                            }
                            label { class: "flex items-center gap-2 text-sm text-text",
                                input {
                                    "data-testid": "compose-poll-hide-results",
                                    r#type: "checkbox",
                                    checked: poll_hide(),
                                    onchange: move |e| poll_hide.set(e.checked()),
                                }
                                "Hide results until you vote"
                            }
                            p { "data-testid": "compose-poll-public-note", class: "text-xs text-text-muted",
                                "Hiding results is a courtesy only. {super::poll_view::VOTES_ARE_PUBLIC}"
                            }
                            if let Some(Err(e)) = poll_check {
                                p { "data-testid": "compose-poll-invalid", class: "text-xs text-text-muted", "{e.text()}" }
                            }
                        }
                    }
                }
                form {
                    class: "flex items-center justify-between px-6 py-4 border-t border-border",
                    onsubmit: move |e| {
                        e.prevent_default();
                        send2();
                    },
                    div { class: "flex items-center gap-3",
                        span { class: "text-xs text-text-muted hidden sm:inline", "Press Ctrl+Enter to send" }
                        if has_draft {
                            span { "data-testid": "compose-draft-status", class: "text-xs text-text-muted", "Draft saved" }
                            button {
                                "data-testid": "compose-discard-draft",
                                r#type: "button",
                                class: "text-xs text-text-muted hover:text-red-500 underline",
                                onclick: {
                                    let (board_id, slot) = (board_id.clone(), target.as_ref().map(super::id_string));
                                    move |_| {
                                        title.set(String::new());
                                        text.set(String::new());
                                        super::drafts::discard_draft(board_id.clone(), slot.clone());
                                    }
                                },
                                "Discard draft"
                            }
                        }
                    }
                    div { class: "flex gap-3",
                        button {
                            "data-testid": "compose-cancel-button",
                            r#type: "button",
                            class: "px-4 py-2 rounded-lg bg-surface hover:bg-surface-hover text-text",
                            onclick: move |_| close(),
                            "Cancel"
                        }
                        button {
                            "data-testid": "compose-send-button",
                            r#type: "submit",
                            class: "px-5 py-2 bg-accent hover:bg-accent-hover text-text-inverse rounded-lg disabled:opacity-50",
                            disabled: invalid,
                            if poll_on() { "Send Poll" } else { "Send Post" }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::reply_preview_text;

    #[test]
    fn reply_preview_is_one_line_and_capped() {
        assert_eq!(reply_preview_text("a\n\n b"), "a b");
        let long = "é".repeat(150);
        let p = reply_preview_text(&long);
        assert_eq!(p.chars().count(), 101);
        assert!(p.ends_with('…'));
        assert_eq!(reply_preview_text(&"x".repeat(100)), "x".repeat(100));
    }
}
