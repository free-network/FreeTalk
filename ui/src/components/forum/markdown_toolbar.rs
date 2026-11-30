//! The composer's markdown toolbar: bold, italic, code, link, quote, list and
//! heading, applied to the textarea's selection.
//!
//! [`apply`] is pure (byte offsets in, new text and selection out) and
//! tested; [`MarkdownToolbar`] reads the textarea's selection (UTF-16
//! offsets), applies it, and puts the caret back.

use dioxus::prelude::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Format {
    Bold,
    Italic,
    Code,
    Link,
    Quote,
    List,
    Heading,
}

impl Format {
    pub const ALL: [Format; 7] = [
        Format::Bold,
        Format::Italic,
        Format::Code,
        Format::Link,
        Format::Quote,
        Format::List,
        Format::Heading,
    ];

    /// The button's `data-testid` suffix.
    pub fn name(self) -> &'static str {
        match self {
            Format::Bold => "bold",
            Format::Italic => "italic",
            Format::Code => "code",
            Format::Link => "link",
            Format::Quote => "quote",
            Format::List => "list",
            Format::Heading => "heading",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Format::Bold => "B",
            Format::Italic => "I",
            Format::Code => "</>",
            Format::Link => "🔗",
            Format::Quote => "❝",
            Format::List => "•",
            Format::Heading => "H",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Format::Bold => "Bold",
            Format::Italic => "Italic",
            Format::Code => "Code",
            Format::Link => "Link",
            Format::Quote => "Quote",
            Format::List => "List",
            Format::Heading => "Heading",
        }
    }
}

/// The heading the toolbar writes. Posts render `#` and `##` as this level
/// anyway (`render::clamp_headings`), so the toolbar offers only what shows.
const HEADING: &str = "### ";

/// Wrap `sel` in `mark`, or insert `mark placeholder mark` with the
/// placeholder selected.
fn wrap(text: &str, start: usize, end: usize, mark: &str, placeholder: &str) -> Edit {
    let sel = &text[start..end];
    let inner = if sel.is_empty() { placeholder } else { sel };
    let new = format!("{}{mark}{inner}{mark}{}", &text[..start], &text[end..]);
    let s = start + mark.len();
    Edit {
        text: new,
        start: s,
        end: s + inner.len(),
    }
}

/// Start of the line holding byte `at`.
fn line_start(text: &str, at: usize) -> usize {
    text[..at].rfind('\n').map_or(0, |i| i + 1)
}

/// End of the line holding byte `at` (before its `\n`).
fn line_end(text: &str, at: usize) -> usize {
    text[at..].find('\n').map_or(text.len(), |i| at + i)
}

/// Prefix every line the selection touches with `prefix` (or remove it from
/// all of them when every one already has it); the whole block is selected.
fn prefix_lines(text: &str, start: usize, end: usize, prefix: &str) -> Edit {
    let from = line_start(text, start);
    // A selection ending right after a line break does not take the next line.
    let last = if end > start && text[..end].ends_with('\n') {
        end - 1
    } else {
        end
    };
    let to = line_end(text, last.max(from));
    let block = &text[from..to];
    let lines: Vec<&str> = block.split('\n').collect();
    let all_prefixed = lines.iter().all(|l| l.starts_with(prefix));
    let new_block = lines
        .iter()
        .map(|l| {
            if all_prefixed {
                l[prefix.len()..].to_string()
            } else {
                format!("{prefix}{l}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    let new = format!("{}{new_block}{}", &text[..from], &text[to..]);
    Edit {
        text: new,
        start: from,
        end: from + new_block.len(),
    }
}

/// The text after an edit, and the selection to restore (byte offsets).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Edit {
    pub text: String,
    pub start: usize,
    pub end: usize,
}

/// Apply `format` to the selection `start..end` (byte offsets on char
/// boundaries; clamped and ordered here).
pub fn apply(text: &str, start: usize, end: usize, format: Format) -> Edit {
    let clamp = |i: usize| {
        let mut i = i.min(text.len());
        while !text.is_char_boundary(i) {
            i -= 1;
        }
        i
    };
    let (start, end) = {
        let (a, b) = (clamp(start), clamp(end));
        (a.min(b), a.max(b))
    };
    let sel = &text[start..end];
    match format {
        Format::Bold => wrap(text, start, end, "**", "bold text"),
        Format::Italic => wrap(text, start, end, "_", "italic text"),
        Format::Code if sel.contains('\n') => {
            let fence = if sel.contains("```") { "````" } else { "```" };
            let lead = if start == 0 || text[..start].ends_with('\n') {
                ""
            } else {
                "\n"
            };
            let block = format!("{lead}{fence}\n{sel}\n{fence}");
            let s = start + lead.len() + fence.len() + 1;
            Edit {
                text: format!("{}{block}{}", &text[..start], &text[end..]),
                start: s,
                end: s + sel.len(),
            }
        }
        Format::Code => {
            let mark = if sel.contains('`') { "``" } else { "`" };
            wrap(text, start, end, mark, "code")
        }
        Format::Link => {
            let label = if sel.is_empty() { "link text" } else { sel };
            let url = "https://";
            let new = format!("{}[{label}]({url}){}", &text[..start], &text[end..]);
            // Select what still has to be typed: the label when there was
            // none, else the address.
            let (s, e) = if sel.is_empty() {
                (start + 1, start + 1 + label.len())
            } else {
                let s = start + 1 + label.len() + 2;
                (s, s + url.len())
            };
            Edit {
                text: new,
                start: s,
                end: e,
            }
        }
        Format::Quote => prefix_lines(text, start, end, "> "),
        Format::List => prefix_lines(text, start, end, "- "),
        Format::Heading => prefix_lines(text, start, end, HEADING),
    }
}

/// Byte offset of UTF-16 offset `units` in `text` (the textarea's
/// `selectionStart`/`End` count UTF-16 code units).
pub fn utf16_to_byte(text: &str, units: usize) -> usize {
    let mut seen = 0;
    for (i, c) in text.char_indices() {
        if seen >= units {
            return i;
        }
        seen += c.len_utf16();
    }
    text.len()
}

/// UTF-16 offset of byte offset `byte` in `text`.
pub fn byte_to_utf16(text: &str, byte: usize) -> usize {
    text[..byte.min(text.len())].encode_utf16().count()
}

/// Toolbar over the textarea with DOM id `textarea_id`, whose value is `text`.
/// `testid`: the toolbar's `data-testid`, and its buttons' prefix.
#[component]
pub fn MarkdownToolbar(
    text: Signal<String>,
    textarea_id: String,
    #[props(default = "compose-toolbar".to_string())] testid: String,
) -> Element {
    rsx! {
        div {
            "data-testid": "{testid}",
            class: "flex flex-wrap items-center gap-1",
            for format in Format::ALL {
                button {
                    key: "{format.name()}",
                    "data-testid": "{testid}-{format.name()}",
                    r#type: "button",
                    class: if format == Format::Italic {
                        "min-w-8 h-8 px-2 rounded hover:bg-surface text-text-muted hover:text-text text-sm italic"
                    } else if format == Format::Bold {
                        "min-w-8 h-8 px-2 rounded hover:bg-surface text-text-muted hover:text-text text-sm font-bold"
                    } else {
                        "min-w-8 h-8 px-2 rounded hover:bg-surface text-text-muted hover:text-text text-sm"
                    },
                    title: "{format.title()}",
                    // Keep the textarea's focus and selection.
                    onmousedown: move |e| e.prevent_default(),
                    onclick: {
                        let id = textarea_id.clone();
                        move |_| format_textarea(&id, text, format)
                    },
                    "{format.label()}"
                }
            }
        }
    }
}

/// Apply `format` to the textarea's selection: the new value goes to the
/// DOM and to `text` at once (the controlled field's local signal is written
/// synchronously, dioxus-signal-safety.md), then the selection is restored.
fn format_textarea(id: &str, mut text: Signal<String>, format: Format) {
    let current = text.peek().clone();
    #[cfg(target_arch = "wasm32")]
    let area = {
        use wasm_bindgen::JsCast;
        web_sys::window()
            .and_then(|w| w.document())
            .and_then(|d| d.get_element_by_id(id))
            .and_then(|e| e.dyn_into::<web_sys::HtmlTextAreaElement>().ok())
    };
    #[cfg(target_arch = "wasm32")]
    let (start, end) = match &area {
        Some(a) => (
            utf16_to_byte(
                &current,
                a.selection_start().ok().flatten().unwrap_or(0) as usize,
            ),
            utf16_to_byte(
                &current,
                a.selection_end().ok().flatten().unwrap_or(0) as usize,
            ),
        ),
        None => (current.len(), current.len()),
    };
    #[cfg(not(target_arch = "wasm32"))]
    let (start, end) = {
        let _ = id;
        (current.len(), current.len())
    };
    let edit = apply(&current, start, end, format);
    #[cfg(target_arch = "wasm32")]
    if let Some(a) = &area {
        a.set_value(&edit.text);
        let _ = a.focus();
        let _ = a.set_selection_range(
            byte_to_utf16(&edit.text, edit.start) as u32,
            byte_to_utf16(&edit.text, edit.end) as u32,
        );
    }
    text.set(edit.text);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(text: &str, sel: (usize, usize), f: Format) -> (String, String) {
        let e = apply(text, sel.0, sel.1, f);
        let selected = e.text[e.start..e.end].to_string();
        (e.text, selected)
    }

    #[test]
    fn inline_formats_wrap_the_selection() {
        assert_eq!(
            run("say hi now", (4, 6), Format::Bold),
            ("say **hi** now".into(), "hi".into())
        );
        assert_eq!(
            run("say hi now", (4, 6), Format::Italic),
            ("say _hi_ now".into(), "hi".into())
        );
        assert_eq!(
            run("say hi now", (4, 6), Format::Code),
            ("say `hi` now".into(), "hi".into())
        );
        assert_eq!(
            run("a `b` c", (0, 7), Format::Code),
            ("``a `b` c``".into(), "a `b` c".into())
        );
    }

    #[test]
    fn with_nothing_selected_a_placeholder_is_inserted_and_selected() {
        assert_eq!(
            run("x ", (2, 2), Format::Bold),
            ("x **bold text**".into(), "bold text".into())
        );
        assert_eq!(
            run("", (0, 0), Format::Link),
            ("[link text](https://)".into(), "link text".into())
        );
    }

    #[test]
    fn a_link_selects_the_address_to_type() {
        assert_eq!(
            run("see docs", (4, 8), Format::Link),
            ("see [docs](https://)".into(), "https://".into())
        );
    }

    #[test]
    fn multi_line_code_is_fenced() {
        assert_eq!(
            run("run:\nmake\ntest", (5, 14), Format::Code),
            ("run:\n```\nmake\ntest\n```".into(), "make\ntest".into())
        );
        assert_eq!(run("x a\nb", (2, 5), Format::Code).0, "x \n```\na\nb\n```");
    }

    #[test]
    fn line_formats_prefix_every_selected_line_and_toggle_back() {
        let (text, sel) = run("one\ntwo\nthree", (1, 5), Format::Quote);
        assert_eq!(text, "> one\n> two\nthree");
        assert_eq!(sel, "> one\n> two");
        assert_eq!(run(&text, (0, 11), Format::Quote).0, "one\ntwo\nthree");
        assert_eq!(run("a\nb", (0, 3), Format::List).0, "- a\n- b");
        assert_eq!(run("Title", (2, 2), Format::Heading).0, "### Title");
        // A selection ending at a line break does not take the next line.
        assert_eq!(run("a\nb", (0, 2), Format::List).0, "- a\nb");
    }

    #[test]
    fn every_toolbar_construct_renders() {
        let html = super::super::render::post_to_html(
            "**b** _i_ `c` [l](https://example.org)\n\n> q\n\n- li\n\n### h\n\n```\nblock\n```",
        );
        for tag in [
            "<strong>",
            "<em>",
            "<code>",
            "<a ",
            "<blockquote>",
            "<li>",
            "<h3>",
            "<pre>",
        ] {
            assert!(html.contains(tag), "{tag} missing: {html}");
        }
    }

    #[test]
    fn offsets_convert_between_utf16_and_bytes() {
        let t = "a😀é b";
        // 😀 is 2 UTF-16 units and 4 bytes; é 1 unit and 2 bytes.
        assert_eq!(utf16_to_byte(t, 0), 0);
        assert_eq!(utf16_to_byte(t, 1), 1);
        assert_eq!(utf16_to_byte(t, 3), 5);
        assert_eq!(utf16_to_byte(t, 4), 7);
        assert_eq!(utf16_to_byte(t, 99), t.len());
        for b in [0, 1, 5, 7, t.len()] {
            assert_eq!(utf16_to_byte(t, byte_to_utf16(t, b)), b);
        }
        // A selection inside a multi-byte character is clamped, not a panic.
        let e = apply(t, 2, 3, Format::Bold);
        assert!(e.text.contains("**"));
    }
}
