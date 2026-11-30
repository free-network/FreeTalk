//! Local full-text search over what this client holds: every board in
//! `ROOMS` as the forum shows it (`board_view`: the room plus the board
//! index's categories). Nothing is fetched. `#/search` searches every board,
//! `#/board/<id>/search` starts on one.
//!
//! A message matches when every word of the query is in its title, text,
//! author name or (for a category) description, case-insensitively, and it
//! passes the filters: board, category (and its subcategories), author,
//! titled posts or posts with replies only, and a date range. Results link
//! to the message through its permalink (`permalink.rs`).

use super::routes::Route;
use super::{BoardView, ForumMessage};
use chrono::NaiveDate;
use dioxus::prelude::*;
use ed25519_dalek::VerifyingKey;
use river_core::room_state::message::MessageId;

/// The most results shown.
pub const MAX_RESULTS: usize = 200;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum KindFilter {
    /// Posts, replies and categories
    #[default]
    Any,
    /// Posts and replies with a title
    Titled,
    /// Posts that have replies
    WithReplies,
}

impl KindFilter {
    const ALL: [(KindFilter, &'static str, &'static str); 3] = [
        (KindFilter::Any, "any", "Everything"),
        (KindFilter::Titled, "titled", "With a title"),
        (KindFilter::WithReplies, "replied", "Posts with replies"),
    ];

    fn from_value(v: &str) -> Self {
        Self::ALL
            .iter()
            .find(|(_, value, _)| *value == v)
            .map(|(k, _, _)| *k)
            .unwrap_or_default()
    }

    fn value(self) -> &'static str {
        Self::ALL
            .iter()
            .find(|(k, _, _)| *k == self)
            .map(|(_, v, _)| *v)
            .unwrap_or("any")
    }
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Filters {
    pub category: Option<MessageId>,
    /// Part of the author's display name, any case
    pub author: String,
    pub kind: KindFilter,
    pub from: Option<NaiveDate>,
    /// Inclusive
    pub to: Option<NaiveDate>,
    pub oldest_first: bool,
}

impl Filters {
    /// Whether anything narrows the search beyond the board.
    fn narrows(&self) -> bool {
        self.category.is_some()
            || !self.author.trim().is_empty()
            || self.kind != KindFilter::Any
            || self.from.is_some()
            || self.to.is_some()
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum HitKind {
    Post,
    Reply,
    Category,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Hit {
    pub board: VerifyingKey,
    pub board_name: String,
    pub id: MessageId,
    pub kind: HitKind,
    pub title: String,
    pub snippet: String,
    pub author: String,
    pub time: chrono::DateTime<chrono::Utc>,
    /// The category path, "General › Help"
    pub place: String,
    pub route: Route,
}

/// `text` on one line, cut to `max` characters with an ellipsis.
pub fn snippet(text: &str, max: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() > max {
        let cut: String = flat.chars().take(max).collect();
        format!("{}…", cut.trim_end())
    } else {
        flat
    }
}

/// A snippet of `text` around the first of `words` it holds.
fn snippet_around(text: &str, words: &[String], max: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let lower = flat.to_lowercase();
    // Lowercasing can change byte lengths; fall back to the start then.
    let at = words
        .iter()
        .filter_map(|w| lower.find(w.as_str()))
        .min()
        .filter(|_| lower.len() == flat.len())
        .unwrap_or(0);
    let start_chars = flat[..at].chars().count().saturating_sub(max / 3);
    let rest: String = flat.chars().skip(start_chars).collect();
    let body = snippet(&rest, max);
    if start_chars > 0 {
        format!("…{body}")
    } else {
        body
    }
}

/// The query's words, lowercased.
pub fn words(query: &str) -> Vec<String> {
    query.split_whitespace().map(|w| w.to_lowercase()).collect()
}

/// The post whose thread `m` is in (itself for a post), and its category.
fn thread_root<'a>(board: &'a BoardView, m: &'a ForumMessage) -> &'a ForumMessage {
    let mut cur = m;
    let mut steps = 0;
    while let Some(parent) = cur
        .parent
        .as_ref()
        .and_then(|p| board.find(p))
        .filter(|p| !p.is_category())
    {
        cur = parent;
        steps += 1;
        if steps > 10_000 {
            break; // a parent cycle
        }
    }
    cur
}

/// The category `m` is filed in: a category's parent, a post's or reply's
/// thread's category.
fn category_of(board: &BoardView, m: &ForumMessage) -> Option<MessageId> {
    let root = if m.is_category() {
        m
    } else {
        thread_root(board, m)
    };
    root.parent
        .as_ref()
        .filter(|p| board.find(p).is_some_and(|c| c.is_category()))
        .cloned()
}

/// Whether `m` is filed in `category` or one of its subcategories (a
/// category matches itself too).
fn in_category(board: &BoardView, m: &ForumMessage, category: &MessageId) -> bool {
    if m.is_category() && &m.id == category {
        return true;
    }
    category_of(board, m)
        .map(|c| board.category_path(&c).iter().any(|p| &p.id == category))
        .unwrap_or(false)
}

fn kind_of(board: &BoardView, m: &ForumMessage) -> HitKind {
    if m.is_category() {
        HitKind::Category
    } else if m
        .parent
        .as_ref()
        .and_then(|p| board.find(p))
        .is_some_and(|p| !p.is_category())
    {
        HitKind::Reply
    } else {
        HitKind::Post
    }
}

fn route_of(board: &BoardView, m: &ForumMessage) -> Route {
    if m.is_category() {
        return Route::Category {
            board_id: board.board_id(),
            category_id: m.id_string(),
        };
    }
    super::permalink::permalink_for(board, &m.id)
        .route()
        .parse::<Route>()
        .unwrap_or(Route::Board {
            board_id: board.board_id(),
        })
}

/// Search one board. An empty query matches everything the filters let
/// through, but only when a filter narrows the search; otherwise nothing.
pub fn search_board(board: &BoardView, board_name: &str, query: &str, f: &Filters) -> Vec<Hit> {
    let words = words(query);
    if words.is_empty() && !f.narrows() {
        return Vec::new();
    }
    let author = f.author.trim().to_lowercase();
    board
        .messages
        .iter()
        .filter(|m| {
            let kind = kind_of(board, m);
            let kind_ok = match f.kind {
                KindFilter::Any => true,
                KindFilter::Titled => kind != HitKind::Category && !m.title.trim().is_empty(),
                KindFilter::WithReplies => {
                    kind == HitKind::Post && !board.replies_to(&m.id).is_empty()
                }
            };
            let date = m.time.date_naive();
            kind_ok
                && (author.is_empty() || m.author_name.to_lowercase().contains(&author))
                && f.from.is_none_or(|from| date >= from)
                && f.to.is_none_or(|to| date <= to)
                && f.category.as_ref().is_none_or(|c| in_category(board, m, c))
                && {
                    let hay = format!("{}\n{}\n{}", m.title, m.text, m.author_name).to_lowercase();
                    words.iter().all(|w| hay.contains(w.as_str()))
                }
        })
        .map(|m| {
            let place = category_of(board, m)
                .map(|c| {
                    board
                        .category_path(&c)
                        .iter()
                        .map(|p| p.title.clone())
                        .collect::<Vec<_>>()
                        .join(" › ")
                })
                .unwrap_or_default();
            let kind = kind_of(board, m);
            let title = match kind {
                HitKind::Reply if m.title.is_empty() => {
                    let root = thread_root(board, m);
                    if root.title.is_empty() {
                        "Reply".to_string()
                    } else {
                        format!("Re: {}", root.title)
                    }
                }
                _ if m.title.is_empty() => "Untitled post".to_string(),
                _ => m.title.clone(),
            };
            Hit {
                board: board.owner_vk,
                board_name: board_name.to_string(),
                id: m.id.clone(),
                kind,
                title,
                snippet: snippet_around(&m.text, &words, 160),
                author: m.author_name.clone(),
                time: m.time,
                place,
                route: route_of(board, m),
            }
        })
        .collect()
}

/// Sort hits by time (newest first unless `oldest_first`) and cap them.
pub fn finish(mut hits: Vec<Hit>, oldest_first: bool) -> (Vec<Hit>, bool) {
    hits.sort_by_key(|h| (h.time, h.id.0 .0));
    if !oldest_first {
        hits.reverse();
    }
    let more = hits.len() > MAX_RESULTS;
    hits.truncate(MAX_RESULTS);
    (hits, more)
}

/// Every board this client holds: (owner, name, the board as shown).
fn boards() -> Vec<(VerifyingKey, String, BoardView)> {
    crate::util::signal_guard::anchor();
    let Ok(rooms) = crate::components::app::ROOMS.try_read() else {
        crate::util::signal_guard::schedule_nudge();
        return Vec::new();
    };
    rooms
        .ordered_room_keys()
        .into_iter()
        .filter_map(|k| {
            let room = rooms.map.get(&k)?;
            if crate::category_rooms::is_category_room(room) {
                return None;
            }
            let index = crate::board_index::index_for(&k);
            // Phase 5: with the restricted categories this client reads.
            let extra: Vec<&crate::room_data::RoomData> = index
                .as_ref()
                .map(|ix| {
                    ix.view
                        .category_rooms
                        .values()
                        .filter_map(|c| rooms.map.get(&c.room_owner.0))
                        .collect()
                })
                .unwrap_or_default();
            Some((
                k,
                room.display_name(),
                super::board_view_merged(room, index.as_deref(), &extra),
            ))
        })
        .collect()
}

fn parse_date(s: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(s.trim(), "%Y-%m-%d").ok()
}

/// The search page. `board_id`: the board it starts on (`None`: all boards).
#[component]
pub fn SearchView(#[props(default)] board_id: Option<String>) -> Element {
    let mut query = use_signal(String::new);
    let mut board_filter = use_signal(|| board_id.clone().unwrap_or_default());
    let mut category = use_signal(String::new);
    let mut author = use_signal(String::new);
    let mut kind = use_signal(|| KindFilter::Any.value().to_string());
    let mut from = use_signal(String::new);
    let mut to = use_signal(String::new);
    let mut order = use_signal(|| "newest".to_string());

    let all = boards();
    let chosen = super::routes::parse_board(&board_filter.read());
    let filters = Filters {
        category: super::parse_id(&category.read()),
        author: author.read().clone(),
        kind: KindFilter::from_value(&kind.read()),
        from: parse_date(&from.read()),
        to: parse_date(&to.read()),
        oldest_first: order.read().as_str() == "oldest",
    };
    let q = query.read().clone();
    let searching = !words(&q).is_empty() || filters.narrows();
    let hits: Vec<Hit> = all
        .iter()
        .filter(|(k, _, _)| chosen.is_none_or(|c| c == *k))
        .flat_map(|(_, name, board)| search_board(board, name, &q, &filters))
        .collect();
    let (hits, more) = finish(hits, filters.oldest_first);
    // Categories of the chosen board, with their paths, for the filter.
    let categories: Vec<(String, String)> = chosen
        .and_then(|c| all.iter().find(|(k, _, _)| *k == c))
        .map(|(_, _, board)| {
            let mut v: Vec<(String, String)> = board
                .messages
                .iter()
                .filter(|m| m.is_category())
                .map(|m| {
                    let path = board
                        .category_path(&m.id)
                        .iter()
                        .map(|p| p.title.clone())
                        .collect::<Vec<_>>()
                        .join(" › ");
                    (m.id_string(), path)
                })
                .collect();
            v.sort_by(|a, b| a.1.cmp(&b.1));
            v
        })
        .unwrap_or_default();
    let input = "px-3 py-2 bg-surface border border-border rounded-lg text-text text-sm";
    let label = "flex flex-col gap-1 text-xs text-text-muted";

    rsx! {
        div { class: "flex-1 overflow-y-auto", "data-testid": "forum-search-view",
            div { class: "max-w-4xl mx-auto px-4 py-6 space-y-4",
                h1 { class: "text-2xl font-bold text-text", "Search" }
                input {
                    "data-testid": "forum-search-input",
                    r#type: "search",
                    class: "w-full px-4 py-2.5 bg-surface border border-border rounded-lg text-text",
                    placeholder: "Search posts, replies and categories on this device…",
                    value: "{query}",
                    oninput: move |e| query.set(e.value()),
                    onmounted: move |cx| {
                        let el = cx.data();
                        crate::util::safe_spawn_local(async move {
                            let _ = el.set_focus(true).await;
                        });
                    },
                }
                div { class: "grid grid-cols-2 md:grid-cols-4 gap-3", "data-testid": "forum-search-filters",
                    label { class: label,
                        "Board"
                        select {
                            "data-testid": "forum-search-board",
                            class: input,
                            value: "{board_filter}",
                            oninput: move |e| {
                                board_filter.set(e.value());
                                category.set(String::new());
                            },
                            option { value: "", "All boards" }
                            for (k, name, _) in all.iter() {
                                {
                                    let id = bs58::encode(k.as_bytes()).into_string();
                                    rsx! { option { key: "{id}", value: "{id}", "{name}" } }
                                }
                            }
                        }
                    }
                    label { class: label,
                        "Category"
                        select {
                            "data-testid": "forum-search-category",
                            class: input,
                            disabled: chosen.is_none(),
                            title: if chosen.is_none() { "Pick a board first" } else { "" },
                            value: "{category}",
                            oninput: move |e| category.set(e.value()),
                            option { value: "", "Any category" }
                            for (id, path) in categories {
                                option { key: "{id}", value: "{id}", "{path}" }
                            }
                        }
                    }
                    label { class: label,
                        "Author"
                        input {
                            "data-testid": "forum-search-author",
                            r#type: "text",
                            class: input,
                            placeholder: "Name",
                            value: "{author}",
                            oninput: move |e| author.set(e.value()),
                        }
                    }
                    label { class: label,
                        "Show"
                        select {
                            "data-testid": "forum-search-kind",
                            class: input,
                            value: "{kind}",
                            oninput: move |e| kind.set(e.value()),
                            for (_, value, text) in KindFilter::ALL {
                                option { key: "{value}", value: "{value}", "{text}" }
                            }
                        }
                    }
                    label { class: label,
                        "From"
                        input {
                            "data-testid": "forum-search-from",
                            r#type: "date",
                            class: input,
                            value: "{from}",
                            oninput: move |e| from.set(e.value()),
                        }
                    }
                    label { class: label,
                        "To"
                        input {
                            "data-testid": "forum-search-to",
                            r#type: "date",
                            class: input,
                            value: "{to}",
                            oninput: move |e| to.set(e.value()),
                        }
                    }
                    label { class: label,
                        "Order"
                        select {
                            "data-testid": "forum-search-order",
                            class: input,
                            value: "{order}",
                            oninput: move |e| order.set(e.value()),
                            option { value: "newest", "Newest first" }
                            option { value: "oldest", "Oldest first" }
                        }
                    }
                }
                if !searching {
                    p { class: "text-text-muted text-sm", "data-testid": "forum-search-hint",
                        "Type words to find, or pick a filter. Only what this device holds is searched."
                    }
                } else if hits.is_empty() {
                    p { class: "text-text-muted py-8 text-center", "data-testid": "forum-search-empty", "No results." }
                } else {
                    p { class: "text-xs text-text-muted", "data-testid": "forum-search-count",
                        if more { "Showing the first {hits.len()} results" } else if hits.len() == 1 { "1 result" } else { "{hits.len()} results" }
                    }
                }
                ul { class: "space-y-3", "data-testid": "forum-search-results",
                    for (hit_id, hit) in hits.into_iter().map(|h| (super::id_string(&h.id), h)) {
                        li { key: "{hit_id}",
                            Link {
                                to: hit.route.clone(),
                                "data-testid": "forum-search-result-{hit_id}",
                                class: "block bg-panel border border-border rounded-xl p-4 hover:border-accent/50",
                                div { class: "flex flex-wrap items-baseline gap-2 text-xs text-text-muted mb-1",
                                    span { class: "px-2 py-0.5 rounded bg-surface", "data-testid": "forum-search-hit-kind",
                                        match hit.kind { HitKind::Post => "Post", HitKind::Reply => "Reply", HitKind::Category => "Category" }
                                    }
                                    span { "{hit.board_name}" }
                                    if !hit.place.is_empty() {
                                        span { "· {hit.place}" }
                                    }
                                    span { "· {hit.author}" }
                                    span { title: "{crate::util::format_utc_as_full_datetime(hit.time.timestamp_millis())}",
                                        "· {crate::util::format_utc_as_local_time(hit.time.timestamp_millis())}"
                                    }
                                }
                                p { class: "font-semibold text-text", "{hit.title}" }
                                if !hit.snippet.is_empty() {
                                    p { class: "text-sm text-text-muted", "{hit.snippet}" }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{board, msg};
    use super::*;

    fn titled(mut m: ForumMessage, title: &str, text: &str, author: &str) -> ForumMessage {
        m.title = title.into();
        m.text = text.into();
        m.author_name = author.into();
        m
    }

    fn sample() -> BoardView {
        // 10 General (category); 11 Help under it; 20 a post in Help;
        // 21 a reply to it; 22 a reply to 21; 30 a root post, no replies.
        board(vec![
            titled(msg(10, None, true), "General", "Anything goes", "Owner"),
            titled(msg(11, Some(10), true), "Help", "", "Owner"),
            titled(
                msg(20, Some(11), false),
                "Build fails",
                "cargo make build fails on NixOS",
                "Bob",
            ),
            titled(
                msg(21, Some(20), false),
                "",
                "Run npm ci first. Then BUILD again.",
                "Alice",
            ),
            titled(msg(22, Some(21), false), "", "Thanks, it builds now", "Bob"),
            titled(msg(30, None, false), "Hello", "Just saying hello", "Dave"),
        ])
    }

    fn ids(hits: &[Hit]) -> Vec<i64> {
        let mut v: Vec<i64> = hits.iter().map(|h| h.id.0 .0).collect();
        v.sort();
        v
    }

    #[test]
    fn every_word_must_match_in_any_case() {
        let b = sample();
        let f = Filters::default();
        assert_eq!(
            ids(&search_board(&b, "B", "build", &f)),
            vec![20, 21, 22],
            "a word matches inside words"
        );
        assert_eq!(ids(&search_board(&b, "B", "BUILD nixos", &f)), vec![20]);
        assert_eq!(
            ids(&search_board(&b, "B", "alice", &f)),
            vec![21],
            "author names match"
        );
        assert!(
            search_board(&b, "B", "", &f).is_empty(),
            "no query, no filter: nothing"
        );
        assert!(search_board(&b, "B", "absent", &f).is_empty());
    }

    #[test]
    fn filters_narrow_by_category_author_kind_and_date() {
        let b = sample();
        let mid = |h| MessageId(freenet_scaffold::util::FastHash(h));
        let general = Filters {
            category: Some(mid(10)),
            ..Default::default()
        };
        // A subcategory's posts and their replies are in its parent too.
        assert_eq!(
            ids(&search_board(&b, "B", "", &general)),
            vec![10, 11, 20, 21, 22]
        );
        let by_bob = Filters {
            author: "bO".into(),
            ..Default::default()
        };
        assert_eq!(ids(&search_board(&b, "B", "", &by_bob)), vec![20, 22]);
        let titled = Filters {
            kind: KindFilter::Titled,
            ..Default::default()
        };
        assert_eq!(ids(&search_board(&b, "B", "", &titled)), vec![20, 30]);
        let replied = Filters {
            kind: KindFilter::WithReplies,
            ..Default::default()
        };
        assert_eq!(ids(&search_board(&b, "B", "", &replied)), vec![20]);
        // msg(id) is dated `id` seconds after the epoch: all on 1970-01-01.
        let day = NaiveDate::from_ymd_opt(1970, 1, 1).unwrap();
        let on_day = Filters {
            from: Some(day),
            to: Some(day),
            ..Default::default()
        };
        assert_eq!(search_board(&b, "B", "", &on_day).len(), 6);
        let later = Filters {
            from: day.succ_opt(),
            ..Default::default()
        };
        assert!(search_board(&b, "B", "", &later).is_empty());
    }

    #[test]
    fn hits_link_to_their_permalink_and_say_where_they_are() {
        let b = sample();
        let hits = search_board(&b, "Board", "thanks", &Filters::default());
        assert_eq!(hits.len(), 1);
        let h = &hits[0];
        assert_eq!(h.kind, HitKind::Reply);
        assert_eq!(h.title, "Re: Build fails");
        assert_eq!(h.place, "General › Help");
        assert_eq!(
            h.route.to_string(),
            format!("/board/{}/post/20/reply/22", b.board_id())
        );
        let cat = &search_board(&b, "Board", "anything", &Filters::default())[0];
        assert_eq!(cat.kind, HitKind::Category);
        assert!(matches!(cat.route, Route::Category { .. }));
    }

    #[test]
    fn results_are_ordered_and_capped() {
        let b = sample();
        let f = Filters {
            author: "o".into(),
            ..Default::default()
        };
        let hits = search_board(&b, "B", "", &f);
        let (newest, more) = finish(hits.clone(), false);
        assert!(!more);
        assert!(newest.windows(2).all(|w| w[0].time >= w[1].time));
        let (oldest, _) = finish(hits, true);
        assert!(oldest.windows(2).all(|w| w[0].time <= w[1].time));
    }

    #[test]
    fn snippets_are_one_line_and_centred_on_the_match() {
        assert_eq!(snippet("a\n b", 10), "a b");
        let long = format!("{} needle {}", "x ".repeat(200), "y ".repeat(200));
        let s = snippet_around(&long, &words("needle"), 60);
        assert!(s.starts_with('…') && s.contains("needle"));
    }
}
