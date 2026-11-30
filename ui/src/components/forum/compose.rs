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

#[component]
pub fn ComposeModal() -> Element {
    let mut title = use_signal(String::new);
    let mut text = use_signal(String::new);
    let mut show_emoji = use_signal(|| false);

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
    let Some(board) = super::current_board() else {
        return rsx! {};
    };
    let target_msg = target.as_ref().and_then(|id| board.find(id)).cloned();
    let heading = match &target_msg {
        Some(m) if m.is_category() => format!("New post in {}", m.title),
        Some(m) => format!("Reply to {}", m.author_name),
        None => "New post".to_string(),
    };
    let (max_title, max_text) = (board.max_title_size, board.max_message_size);
    let close = move || {
        crate::util::defer(|| *COMPOSE.write() = None);
    };
    let mut send = {
        let target = target.clone();
        move || {
            let body = text.peek().clone();
            // The same limits that disable Send: Ctrl+Enter skips the button,
            // and `maxlength` counts UTF-16 units, not the bytes checked here.
            if body.is_empty() || body.len() > max_text || title.peek().len() > max_title {
                return;
            }
            if super::send_post(title.peek().clone(), body, target.clone()) {
                title.set(String::new());
                text.set(String::new());
                close();
            }
        }
    };
    let mut send2 = send.clone();
    let invalid =
        text.read().is_empty() || text.read().len() > max_text || title.read().len() > max_title;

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
                        }
                    }
                    div { class: "space-y-1",
                        div { class: "flex justify-between text-sm",
                            label { class: "text-text", "Post" }
                            span { class: if text.read().len() > max_text { "text-xs text-red-400" } else { "text-xs text-text-muted" },
                                "{text.read().len()}/{max_text}"
                            }
                        }
                        div { class: "flex gap-2 relative",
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
                                class: "flex-1 px-4 py-2.5 bg-surface border border-border rounded-lg text-text resize-none min-h-[120px]",
                                placeholder: "Type your post... (Markdown supported)",
                                rows: "6",
                                value: "{text}",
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
                form {
                    class: "flex items-center justify-between px-6 py-4 border-t border-border",
                    onsubmit: move |e| {
                        e.prevent_default();
                        send2();
                    },
                    span { class: "text-xs text-text-muted", "Ctrl+Enter to send" }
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
                            class: "px-5 py-2 bg-accent hover:bg-accent-hover text-white rounded-lg disabled:opacity-50",
                            disabled: invalid,
                            "Send"
                        }
                    }
                }
            }
        }
    }
}
