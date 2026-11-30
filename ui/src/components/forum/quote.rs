//! Quote and multi-quote.
//!
//! "quote" on a post or reply opens the composer as a reply to it, with the
//! quote (or the text selected inside it) as a markdown blockquote naming the
//! author and linking back (`permalink.rs`). "+quote" collects quotes in
//! [`QUOTES`]; the [`MultiQuoteBar`] (and the composer's "Insert quotes")
//! puts them all into one reply.

use super::compose::COMPOSE;
use super::permalink::Permalink;
use dioxus::prelude::*;
use river_core::room_state::message::MessageId;

/// Longest quoted text, in characters; the rest is cut with "…".
pub const MAX_QUOTE_CHARS: usize = 600;

/// One quoted post or reply.
#[derive(Clone, PartialEq, Debug)]
pub struct Quote {
    pub id: MessageId,
    pub author: String,
    pub text: String,
    pub link: Permalink,
}

/// Quotes collected with "+quote", in the order they were added.
pub static QUOTES: GlobalSignal<Vec<Quote>> = Global::new(Vec::new);

/// Text for the composer to append once it is open (it clears this).
pub static COMPOSE_INSERT: GlobalSignal<Option<String>> = Global::new(|| None);

/// Escape markdown punctuation in a display name, so a name cannot open a
/// link, emphasis or code span in the quote's attribution line.
pub fn escape_markdown_inline(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(
            c,
            '\\' | '`'
                | '*'
                | '_'
                | '['
                | ']'
                | '('
                | ')'
                | '<'
                | '>'
                | '#'
                | '!'
                | '~'
                | '|'
                | '&'
        ) {
            out.push('\\');
        }
        // A line break in a name would end the attribution line.
        out.push(if c == '\n' || c == '\r' { ' ' } else { c });
    }
    out
}

/// The text a quote carries: nested quotes dropped (quoting a quote quotes
/// only its author's own words), trimmed, and cut to [`MAX_QUOTE_CHARS`].
pub fn quotable_text(text: &str) -> String {
    let own: Vec<&str> = text
        .lines()
        .filter(|l| !l.trim_start().starts_with('>'))
        .collect();
    let own = own.join("\n");
    let own = own.trim();
    if own.chars().count() > MAX_QUOTE_CHARS {
        let cut: String = own.chars().take(MAX_QUOTE_CHARS).collect();
        format!("{}…", cut.trim_end())
    } else {
        own.to_string()
    }
}

/// One quote as a markdown blockquote:
///
/// ```text
/// > **Alice** [wrote](#/board/<b>/post/<p>/reply/<r>):
/// > the quoted text
/// ```
pub fn quote_markdown(q: &Quote) -> String {
    let mut out = format!(
        "> **{}** [wrote]({}):\n",
        escape_markdown_inline(&q.author),
        q.link.fragment()
    );
    for line in quotable_text(&q.text).lines() {
        if line.trim().is_empty() {
            out.push_str(">\n");
        } else {
            out.push_str("> ");
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

/// Several quotes, each its own blockquote, then an empty line to write in.
pub fn quotes_markdown(quotes: &[Quote]) -> String {
    let mut out = quotes
        .iter()
        .map(quote_markdown)
        .collect::<Vec<_>>()
        .join("\n");
    out.push('\n');
    out
}

/// `draft` with `insert` appended after an empty line.
pub fn append_to_draft(draft: &str, insert: &str) -> String {
    if draft.trim().is_empty() {
        insert.to_string()
    } else {
        format!("{}\n\n{insert}", draft.trim_end())
    }
}

/// Add `quote` to [`QUOTES`], or take it out if it is there.
pub fn toggle_collected(quotes: &mut Vec<Quote>, quote: Quote) {
    if let Some(i) = quotes.iter().position(|q| q.id == quote.id) {
        quotes.remove(i);
    } else {
        quotes.push(quote);
    }
}

/// Open the composer replying to `target` with `text` appended to the
/// draft (from an event handler).
pub fn open_with(target: MessageId, text: String) {
    crate::util::defer(move || {
        *COMPOSE_INSERT.write() = Some(text);
        *COMPOSE.write() = Some(Some(target));
    });
}

/// The text selected inside the post body whose `data-quote-source` is
/// `id`, if the whole selection is inside it.
pub fn selection_in(id: &str) -> Option<String> {
    #[cfg(target_arch = "wasm32")]
    {
        let selection = web_sys::window()?.get_selection().ok()??;
        if selection.is_collapsed() {
            return None;
        }
        let inside = |node: Option<web_sys::Node>| -> bool {
            use wasm_bindgen::JsCast;
            let Some(node) = node else { return false };
            let el = match node.dyn_ref::<web_sys::Element>() {
                Some(e) => Some(e.clone()),
                None => node.parent_element(),
            };
            el.and_then(|e| e.closest("[data-quote-source]").ok().flatten())
                .and_then(|e| e.get_attribute("data-quote-source"))
                .is_some_and(|source| source == id)
        };
        if !inside(selection.anchor_node()) || !inside(selection.focus_node()) {
            return None;
        }
        let text = String::from(selection.to_string());
        let text = text.trim();
        (!text.is_empty()).then(|| text.to_string())
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = id;
        None
    }
}

/// The bar shown while quotes are collected: reply with all of them, or
/// drop them. Replies to the open post, else to the first quoted message.
#[component]
pub fn MultiQuoteBar() -> Element {
    let route = use_route::<super::routes::Route>();
    crate::util::signal_guard::anchor();
    let quotes = match QUOTES.try_read() {
        Ok(q) => q.clone(),
        Err(_) => {
            crate::util::signal_guard::schedule_nudge();
            return rsx! {};
        }
    };
    if quotes.is_empty() {
        return rsx! {};
    }
    let open_post = match &route {
        super::routes::Route::Post { post_id, .. }
        | super::routes::Route::PostPage { post_id, .. }
        | super::routes::Route::PostReply { post_id, .. } => super::parse_id(post_id),
        _ => None,
    };
    let target = open_post.unwrap_or_else(|| quotes[0].id.clone());
    let count = quotes.len();
    let label = if count == 1 {
        "1 quote selected".to_string()
    } else {
        format!("{count} quotes selected")
    };
    rsx! {
        div {
            "data-testid": "multi-quote-bar",
            class: "fixed bottom-14 left-1/2 -translate-x-1/2 z-40 flex items-center gap-3 px-4 py-2 bg-panel border border-border rounded-xl shadow-lg",
            span { "data-testid": "multi-quote-count", class: "text-sm text-text", "❝ {label}" }
            button {
                "data-testid": "multi-quote-insert",
                class: "px-3 py-1 rounded-lg bg-accent hover:bg-accent-hover text-text-inverse text-sm",
                onclick: move |_| {
                    let target = target.clone();
                    crate::util::defer(move || {
                        let quotes = std::mem::take(&mut *QUOTES.write());
                        *COMPOSE_INSERT.write() = Some(quotes_markdown(&quotes));
                        *COMPOSE.write() = Some(Some(target));
                    });
                },
                "Reply with quotes"
            }
            button {
                "data-testid": "multi-quote-clear",
                class: "px-3 py-1 rounded-lg bg-surface hover:bg-surface-hover text-text text-sm",
                onclick: move |_| crate::util::defer(|| QUOTES.write().clear()),
                "Clear"
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use freenet_scaffold::util::FastHash;

    fn quote(id: i64, author: &str, text: &str) -> Quote {
        let board = ed25519_dalek::SigningKey::from_bytes(&[4; 32]).verifying_key();
        Quote {
            id: MessageId(FastHash(id)),
            author: author.into(),
            text: text.into(),
            link: Permalink::new(board, MessageId(FastHash(1)), Some(MessageId(FastHash(id)))),
        }
    }

    #[test]
    fn a_quote_is_a_blockquote_naming_the_author_and_linking_back() {
        let q = quote(7, "Alice", "first line\n\nsecond line");
        let md = quote_markdown(&q);
        assert_eq!(
            md,
            format!(
                "> **Alice** [wrote]({}):\n> first line\n>\n> second line\n",
                q.link.fragment()
            )
        );
        // It renders as one blockquote, with the in-app link.
        let html = super::super::render::post_to_html(&md);
        assert_eq!(html.matches("<blockquote>").count(), 1, "{html}");
        assert!(
            html.contains(&format!("href=\"{}\"", q.link.fragment())),
            "{html}"
        );
    }

    #[test]
    fn author_names_cannot_inject_markdown() {
        let q = quote(7, "Eve](javascript:alert(1)) **x** `y` <b>\n# h", "hi");
        let md = quote_markdown(&q);
        assert_eq!(md.lines().count(), 2, "the name stays on one line: {md}");
        let html = super::super::render::post_to_html(&md);
        assert_eq!(html.matches("<a ").count(), 1, "only the permalink: {html}");
        assert!(!html.contains("<code>"), "{html}");
        assert!(!html.contains("<h"), "{html}");
        assert!(html.contains("&lt;b&gt;"), "{html}");
    }

    #[test]
    fn quoting_drops_nested_quotes_and_caps_length() {
        assert_eq!(quotable_text("> old\n> quote\n\nmy answer"), "my answer");
        let long = "x".repeat(MAX_QUOTE_CHARS + 50);
        let cut = quotable_text(&long);
        assert_eq!(cut.chars().count(), MAX_QUOTE_CHARS + 1);
        assert!(cut.ends_with('…'));
    }

    #[test]
    fn multi_quotes_are_separate_blockquotes() {
        let md = quotes_markdown(&[quote(2, "Alice", "a"), quote(3, "Bob", "b")]);
        let html = super::super::render::post_to_html(&md);
        assert_eq!(html.matches("<blockquote>").count(), 2, "{html}");
        assert!(html.find("Alice") < html.find("Bob"));
    }

    #[test]
    fn collecting_toggles() {
        let mut v = Vec::new();
        toggle_collected(&mut v, quote(2, "A", "a"));
        toggle_collected(&mut v, quote(3, "B", "b"));
        toggle_collected(&mut v, quote(2, "A", "a"));
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].id, MessageId(FastHash(3)));
    }

    #[test]
    fn drafts_get_quotes_after_an_empty_line() {
        assert_eq!(append_to_draft("", "> q\n"), "> q\n");
        assert_eq!(append_to_draft("  \n", "> q\n"), "> q\n");
        assert_eq!(append_to_draft("hello\n", "> q\n"), "hello\n\n> q\n");
    }
}
