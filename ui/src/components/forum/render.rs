//! Post and reply text to HTML: River's message renderer, with headings
//! capped so a post cannot out-rank the page around it.
//!
//! Everything a forum view puts into `dangerous_inner_html` comes from
//! [`post_to_html`], so the tests below pin what River's renderer
//! (`conversation::markdown`) must keep doing for the forum: raw HTML stays
//! text, only safe link protocols reach an `href`, no attribute can be
//! injected, and nothing the reader's browser would fetch by itself
//! (images, frames, media, stylesheets) is ever emitted.

use crate::components::conversation::markdown::message_to_html;

/// The HTML for a post's or reply's text, as cards and the composer's
/// preview show it.
pub fn post_to_html(text: &str) -> String {
    clamp_headings(&message_to_html(text))
}

/// Cap heading levels: `#` and `##` render as `<h3>`, `#####` and `######`
/// as `<h4>`. The page's own headings (board, category, post title) stay
/// above anything a post can write. Raw HTML in the text is escaped
/// (`&lt;h1&gt;`), so a plain replacement only ever touches tags the renderer
/// wrote: bare ones, and the footnote label's `<h2 id=... class=...>`.
pub fn clamp_headings(html: &str) -> String {
    let mut out = html.to_string();
    for (from, to) in [("h1", "h3"), ("h2", "h3"), ("h5", "h4"), ("h6", "h4")] {
        out = out.replace(&format!("<{from}>"), &format!("<{to}>"));
        out = out.replace(&format!("<{from} "), &format!("<{to} "));
        out = out.replace(&format!("</{from}>"), &format!("</{to}>"));
    }
    out
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Tags the renderer may emit for a post. Anything else (img, iframe,
    /// script, style, video, audio, source, object, embed, link, form, svg,
    /// math, ...) is either active content or fetches a remote resource.
    const ALLOWED_TAGS: &[&str] = &[
        "p",
        "br",
        "strong",
        "em",
        "del",
        "code",
        "pre",
        "blockquote",
        "ul",
        "ol",
        "li",
        "a",
        "h3",
        "h4",
        "hr",
        "table",
        "thead",
        "tbody",
        "tr",
        "th",
        "td",
        "input",
        "sup",
        "section",
    ];

    /// Attributes the renderer may emit. No `on*`, `style`, `src`, `srcset`,
    /// `background`, `formaction`, ...
    const ALLOWED_ATTRS: &[&str] = &[
        "href",
        "target",
        "rel",
        "title",
        "class",
        "type",
        "disabled",
        "checked",
        "align",
        "start",
        "id",
        "data-footnotes",
        "data-footnote-ref",
        "data-footnote-backref",
        "aria-describedby",
        "aria-label",
    ];

    /// Every tag in `html` as (name, attributes). A minimal scanner: the
    /// renderer's output is well-formed, and text `<` is always `&lt;`.
    fn tags(html: &str) -> Vec<(String, Vec<(String, String)>)> {
        let mut out = Vec::new();
        let mut rest = html;
        while let Some(start) = rest.find('<') {
            let after = &rest[start + 1..];
            let end = after.find('>').expect("an unterminated tag");
            let inner = after[..end].trim_start_matches('/').trim_end_matches('/');
            let name: String = inner
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric())
                .collect();
            let mut attrs = Vec::new();
            let mut a = &inner[name.len()..];
            loop {
                a = a.trim_start();
                if a.is_empty() {
                    break;
                }
                let key_end = a.find(['=', ' ']).unwrap_or(a.len());
                let key = a[..key_end].to_string();
                a = &a[key_end..];
                let value = if let Some(v) = a.strip_prefix("=\"") {
                    let close = v.find('"').expect("an unterminated attribute");
                    let value = v[..close].to_string();
                    a = &v[close + 1..];
                    value
                } else {
                    String::new()
                };
                attrs.push((key, value));
            }
            out.push((name.to_ascii_lowercase(), attrs));
            rest = &after[end + 1..];
        }
        out
    }

    /// Hostile and ordinary inputs; every one must render inert.
    pub(crate) const HOSTILE: &[&str] = &[
        "<script>alert(1)</script>",
        "<img src=x onerror=alert(1)>",
        "<iframe src=\"https://evil.example\"></iframe>",
        "<svg onload=alert(1)>",
        "<a href=\"javascript:alert(1)\">x</a>",
        "<style>body{background:url(https://evil.example/t.png)}</style>",
        "<video src=\"https://evil.example/v.mp4\"></video>",
        "<link rel=stylesheet href=https://evil.example/s.css>",
        "[click](javascript:alert(1))",
        "[click](JaVaScRiPt:alert(1))",
        "[click](&#106;avascript:alert(1))",
        "[click](java\tscript:alert(1))",
        "[click](vbscript:msgbox(1))",
        "[click](data:text/html;base64,PHNjcmlwdD5hbGVydCgxKTwvc2NyaXB0Pg==)",
        "<javascript:alert(1)>",
        "[ref]\n\n[ref]: javascript:alert(1)",
        "[x](https://a.example/\"onmouseover=\"alert(1))",
        "[x](https://a.example \"t\\\" onclick=\\\"alert(1)\")",
        "[x](<https://a.example/\" onclick=\"alert(1)>)",
        "![tracker](https://evil.example/pixel.png)",
        "![tracker][p]\n\n[p]: https://evil.example/pixel.png",
        "![x](data:image/svg+xml,<svg/onload=alert(1)>)",
        "[![nested](https://evil.example/i.png)](https://a.example)",
        "https://evil.example/pixel.png",
        "`<img src=x>` and ```\n<script>\n```",
        "# Big\n## Bigger\n###### Small",
        "| a | b |\n|---|---|\n| <img src=x> | [x](javascript:1) |",
        "- [x] done\n- [ ] todo",
        "Text[^1]\n\n[^1]: <script>x</script>",
        "**bold** _it_ ~~del~~ `code` > quote",
    ];

    pub(crate) fn assert_inert(input: &str) {
        let html = post_to_html(input);
        for (name, attrs) in tags(&html) {
            assert!(
                ALLOWED_TAGS.contains(&name.as_str()),
                "<{name}> must not be emitted for {input:?}: {html}"
            );
            for (key, value) in attrs {
                assert!(
                    ALLOWED_ATTRS.contains(&key.as_str()),
                    "attribute {key} must not be emitted for {input:?}: {html}"
                );
                if key == "href" {
                    let lower = value.to_ascii_lowercase();
                    assert!(
                        value.is_empty()
                            || lower.starts_with("https://")
                            || lower.starts_with("http://")
                            || lower.starts_with("mailto:")
                            || lower.starts_with('#')
                            || lower.starts_with('/'),
                        "unsafe href {value:?} for {input:?}: {html}"
                    );
                }
                if key == "id" {
                    assert!(
                        value.starts_with("user-content-") || value == "footnote-label",
                        "an id that could clobber the page's: {value:?} for {input:?}"
                    );
                }
                if name == "input" && key == "type" {
                    assert_eq!(value, "checkbox", "only task-list checkboxes");
                }
            }
        }
    }

    #[test]
    fn hostile_inputs_render_inert() {
        for input in HOSTILE {
            assert_inert(input);
        }
    }

    #[test]
    fn raw_html_stays_text() {
        let html = post_to_html("<script>alert(1)</script>");
        assert!(!html.contains("<script"), "{html}");
        assert!(html.contains("&lt;script&gt;"), "{html}");
    }

    #[test]
    fn dangerous_link_protocols_lose_their_href() {
        for input in [
            "[click](javascript:alert(1))",
            "[click](JaVaScRiPt:alert(1))",
            "[click](vbscript:msgbox(1))",
            "[click](data:text/html,hi)",
            "<javascript:alert(1)>",
        ] {
            // The text may still read `javascript:...`; no href may.
            let html = post_to_html(input).to_ascii_lowercase();
            for (_, attrs) in tags(&html) {
                for (key, value) in attrs {
                    if key == "href" {
                        assert!(
                            value.is_empty() || value.starts_with("https://"),
                            "{input}: {html}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn markdown_images_never_load() {
        // A remote image would be fetched by every reader's browser: it
        // leaks their IP address and when they read the post.
        for input in [
            "![tracker](https://evil.example/pixel.png)",
            "![tracker][p]\n\n[p]: https://evil.example/pixel.png",
            "![](https://evil.example/pixel.png)",
        ] {
            let html = post_to_html(input);
            assert!(!html.contains("<img"), "{input}: {html}");
            assert!(!html.contains("src="), "{input}: {html}");
        }
        // The address stays readable as text.
        assert!(post_to_html("![tracker](https://evil.example/pixel.png)")
            .contains("evil.example/pixel.png"));
    }

    #[test]
    fn quotes_in_urls_cannot_add_attributes() {
        for input in [
            "[x](https://a.example/\"onmouseover=\"alert(1))",
            "[x](https://a.example \"t\\\" onclick=\\\"alert(1)\")",
        ] {
            let html = post_to_html(input);
            for (_, attrs) in tags(&html) {
                assert!(
                    attrs.iter().all(|(k, _)| !k.starts_with("on")),
                    "{input}: {html}"
                );
            }
        }
    }

    #[test]
    fn links_open_in_a_new_tab_without_a_referrer() {
        let html = post_to_html("[a](https://a.example)");
        assert!(
            html.contains("rel=\"noopener noreferrer\""),
            "no Referer or opener for the destination: {html}"
        );
    }

    #[test]
    fn headings_are_capped() {
        let html =
            post_to_html("# One\n\n## Two\n\n### Three\n\n#### Four\n\n##### Five\n\n###### Six");
        for tag in ["<h1>", "<h2>", "<h5>", "<h6>"] {
            assert!(!html.contains(tag), "{tag} survived: {html}");
        }
        assert_eq!(html.matches("<h3>").count(), 3, "{html}");
        assert_eq!(html.matches("<h4>").count(), 3, "{html}");
    }

    #[test]
    fn a_footnote_label_heading_stays_balanced() {
        let html = post_to_html("Text[^1]\n\n[^1]: note");
        assert_eq!(
            html.matches("<h3 ").count(),
            html.matches("</h3>").count(),
            "{html}"
        );
        assert!(!html.contains("<h2"), "{html}");
    }

    #[test]
    fn heading_markup_in_code_is_left_alone() {
        let html = post_to_html("`<h1>x</h1>`");
        assert!(html.contains("&lt;h1&gt;"), "{html}");
    }
}
