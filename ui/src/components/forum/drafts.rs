//! Composer drafts that survive closing the composer and reloading the page
//! (where storage allows, `store.rs`), one per board and target: the board
//! root, a category, or the post or reply being answered. The composer loads
//! a target's draft when it opens for it and saves on every keystroke; a
//! sent post discards its draft. [`DraftsView`] (`#/drafts`) lists them all
//! to resume or discard.
//!
//! Stored under `freetalk:drafts:v1` (FREETALK.md): at most [`MAX_DRAFTS`],
//! newest first, each cut to [`MAX_DRAFT_BYTES`].

use super::routes::Route;
use super::store;
use dioxus::prelude::*;
use river_core::room_state::message::MessageId;
use serde::{Deserialize, Serialize};

/// The most drafts kept; saving another drops the oldest.
pub const MAX_DRAFTS: usize = 50;
/// The most bytes of a draft's title and text kept (each).
pub const MAX_DRAFT_BYTES: usize = 32 * 1024;

/// One draft. `board` is the board's base58 owner key, `target` the reply
/// target or category (`forum::id_string`), `None` for the board root.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Draft {
    pub board: String,
    pub target: Option<String>,
    pub title: String,
    pub text: String,
    pub updated_ms: i64,
    /// What the composer said it was ("New post in Help", "Reply to Alice"),
    /// for the list when the target is no longer on the board.
    #[serde(default)]
    pub context: String,
}

impl Draft {
    pub fn is_empty(&self) -> bool {
        self.title.trim().is_empty() && self.text.trim().is_empty()
    }

    pub fn same_slot(&self, board: &str, target: Option<&str>) -> bool {
        self.board == board && self.target.as_deref() == target
    }

    /// The draft's `data-testid` suffix: board and target.
    pub fn slot_id(&self) -> String {
        format!(
            "{}-{}",
            self.board,
            self.target.as_deref().unwrap_or("root")
        )
    }
}

fn storage_key() -> String {
    store::key("drafts", 1)
}

/// Every saved draft, newest first. Loaded from storage on first read;
/// written only from `defer`.
pub static DRAFTS: GlobalSignal<Vec<Draft>> = Global::new(load);

pub fn load() -> Vec<Draft> {
    let mut v: Vec<Draft> = store::load(&storage_key()).unwrap_or_default();
    v.retain(|d| !d.is_empty());
    v.sort_by_key(|d| std::cmp::Reverse(d.updated_ms));
    v.truncate(MAX_DRAFTS);
    v
}

fn persist(list: &[Draft]) {
    store::save(&storage_key(), &list);
}

/// Cut `s` to at most `max` bytes, on a character boundary.
fn cut(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_string()
}

/// Put `draft` in its slot (board, target), newest first; an empty draft
/// removes the slot. Keeps at most [`MAX_DRAFTS`].
pub fn upsert(list: &mut Vec<Draft>, mut draft: Draft) {
    list.retain(|d| !d.same_slot(&draft.board, draft.target.as_deref()));
    if draft.is_empty() {
        return;
    }
    draft.title = cut(&draft.title, MAX_DRAFT_BYTES);
    draft.text = cut(&draft.text, MAX_DRAFT_BYTES);
    list.insert(0, draft);
    list.truncate(MAX_DRAFTS);
}

/// The draft in a slot.
pub fn find<'a>(list: &'a [Draft], board: &str, target: Option<&str>) -> Option<&'a Draft> {
    list.iter().find(|d| d.same_slot(board, target))
}

/// Save the composer's text for a slot (from an event handler: deferred).
pub fn save_draft(
    board: String,
    target: Option<MessageId>,
    title: String,
    text: String,
    context: String,
) {
    let draft = Draft {
        board,
        target: target.as_ref().map(super::id_string),
        title,
        text,
        updated_ms: store::now_ms(),
        context,
    };
    crate::util::defer(move || {
        DRAFTS.with_mut(|list| {
            upsert(list, draft);
            persist(list);
        });
    });
}

/// Drop a slot's draft (deferred).
pub fn discard_draft(board: String, target: Option<String>) {
    crate::util::defer(move || {
        DRAFTS.with_mut(|list| {
            let before = list.len();
            list.retain(|d| !d.same_slot(&board, target.as_deref()));
            if list.len() != before {
                persist(list);
            }
        });
    });
}

/// Move a slot's draft to another slot (the composer's reply turned into a
/// post), unless that one holds a draft already. Call from `defer`.
pub fn move_draft_now(board: &str, from: Option<String>, to: Option<String>) {
    DRAFTS.with_mut(|list| {
        if find(list, board, to.as_deref()).is_some() {
            return;
        }
        if let Some(d) = list
            .iter_mut()
            .find(|d| d.same_slot(board, from.as_deref()))
        {
            d.target = to;
            persist(list);
        }
    });
}

/// Seed example drafts (example data, sample board) when no drafts were
/// ever stored here (an emptied list stays empty). Writes storage;
/// [`reload_now`] brings `DRAFTS` up to date.
pub fn seed(examples: Vec<Draft>) {
    if store::get_raw(&storage_key()).is_some() {
        return;
    }
    let mut list = Vec::new();
    for d in examples {
        upsert(&mut list, d);
    }
    list.sort_by_key(|d| std::cmp::Reverse(d.updated_ms));
    persist(&list);
}

/// Merges two stored draft lists (`store::merge_value`): every slot either
/// holds, the newer draft where both do. `None` when neither decodes.
pub fn merge_json(stored: &str, session: &str) -> Option<String> {
    let a: Option<Vec<Draft>> = serde_json::from_str(stored).ok();
    let b: Option<Vec<Draft>> = serde_json::from_str(session).ok();
    if a.is_none() && b.is_none() {
        return None;
    }
    let mut all: Vec<Draft> = a.into_iter().chain(b).flatten().collect();
    all.sort_by_key(|d| std::cmp::Reverse(d.updated_ms));
    let mut list: Vec<Draft> = Vec::new();
    for d in all {
        if !d.is_empty() && find(&list, &d.board, d.target.as_deref()).is_none() {
            list.push(d);
        }
    }
    list.truncate(MAX_DRAFTS);
    serde_json::to_string(&list).ok()
}

/// Re-read `DRAFTS` from storage. From `defer`.
pub fn reload_now() {
    *DRAFTS.write() = load();
}

/// The drafts, read fallibly for a render.
pub fn drafts_snapshot() -> Vec<Draft> {
    crate::util::signal_guard::anchor();
    match DRAFTS.try_read() {
        Ok(d) => d.clone(),
        Err(_) => {
            crate::util::signal_guard::schedule_nudge();
            Vec::new()
        }
    }
}

/// Where a draft resumes, and what it is, against the board as it is now.
struct Resume {
    route: Route,
    target: Option<MessageId>,
    label: String,
    board_name: String,
}

fn resume_of(d: &Draft) -> Option<Resume> {
    let owner = super::routes::parse_board(&d.board)?;
    let index = crate::board_index::index_for(&owner);
    let (board_name, board) = match crate::components::app::ROOMS.try_read() {
        Ok(rooms) => {
            let room = rooms.map.get(&owner)?;
            (
                room.display_name(),
                super::board_view(room, index.as_deref()),
            )
        }
        Err(_) => {
            crate::util::signal_guard::schedule_nudge();
            return None;
        }
    };
    let board_id = d.board.clone();
    let Some(target) = d.target.as_deref().and_then(super::parse_id) else {
        return Some(Resume {
            route: Route::Board { board_id },
            target: None,
            label: "New post".into(),
            board_name,
        });
    };
    let m = board.find(&target)?;
    let (route, label) = if m.is_category() {
        (
            Route::Category {
                board_id,
                category_id: m.id_string(),
            },
            format!("New post in {}", m.title),
        )
    } else {
        let link = super::permalink::permalink_for(&board, &target);
        (
            link.route().parse::<Route>().ok()?,
            format!("Reply to {}", m.author_name),
        )
    };
    Some(Resume {
        route,
        target: Some(target),
        label,
        board_name,
    })
}

/// `#/drafts`: every saved draft, to resume or discard.
#[component]
pub fn DraftsView() -> Element {
    let nav = navigator();
    let drafts = drafts_snapshot();
    rsx! {
        div {
            class: "flex-1 overflow-y-auto",
            "data-testid": "forum-drafts-view",
            "data-storage": store::backend_name(),
            div { class: "max-w-3xl mx-auto px-4 py-6 space-y-4",
                h1 { class: "text-2xl font-bold text-text", "Saved drafts" }
                p { class: "text-sm text-text-muted",
                    if store::persistent() {
                        "Drafts are kept on this device until you send or discard them."
                    } else {
                        "This browser does not allow FreeTalk to store data, so drafts last until the page is reloaded."
                    }
                }
                if drafts.is_empty() {
                    p { "data-testid": "forum-drafts-empty", class: "text-text-muted py-8 text-center",
                        "No saved drafts."
                    }
                }
                ul { class: "space-y-3", "data-testid": "forum-drafts-list",
                    for d in drafts {
                        {
                            let resume = resume_of(&d);
                            let when = crate::util::format_utc_as_full_datetime(d.updated_ms);
                            let label = resume.as_ref().map(|r| r.label.clone()).unwrap_or_else(|| {
                                if d.context.is_empty() { "Draft".to_string() } else { d.context.clone() }
                            });
                            let board_name = resume.as_ref().map(|r| r.board_name.clone()).unwrap_or_default();
                            let preview = super::search::snippet(&d.text, 140);
                            let (board, target) = (d.board.clone(), d.target.clone());
                            rsx! {
                                li {
                                    key: "{d.slot_id()}",
                                    "data-testid": "draft-item-{d.slot_id()}",
                                    class: "bg-panel border border-border rounded-xl p-4 space-y-2",
                                    div { class: "flex flex-wrap items-baseline justify-between gap-2",
                                        span { class: "font-medium text-text", "data-testid": "draft-label", "{label}" }
                                        span { class: "text-xs text-text-muted", "{board_name} · {when}" }
                                    }
                                    if !d.title.is_empty() {
                                        p { class: "font-semibold text-text", "data-testid": "draft-title", "{d.title}" }
                                    }
                                    p { class: "text-sm text-text-muted", "data-testid": "draft-preview", "{preview}" }
                                    div { class: "flex gap-2",
                                        if let Some(r) = resume {
                                            button {
                                                "data-testid": "draft-resume-button",
                                                class: "px-3 py-1 rounded-lg bg-accent text-text-inverse text-sm",
                                                onclick: move |_| {
                                                    nav.push(r.route.clone());
                                                    super::compose::open_compose(r.target.clone());
                                                },
                                                "Resume"
                                            }
                                        } else {
                                            span { class: "text-xs text-text-muted", "data-testid": "draft-unavailable",
                                                "Its board or the message it answers is not on this device now."
                                            }
                                        }
                                        button {
                                            "data-testid": "draft-discard-button",
                                            class: "px-3 py-1 rounded-lg bg-surface hover:bg-surface-hover text-text text-sm",
                                            onclick: move |_| discard_draft(board.clone(), target.clone()),
                                            "Discard"
                                        }
                                    }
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
    use super::*;

    fn d(board: &str, target: Option<&str>, text: &str, t: i64) -> Draft {
        Draft {
            board: board.into(),
            target: target.map(str::to_string),
            title: String::new(),
            text: text.into(),
            updated_ms: t,
            context: String::new(),
        }
    }

    #[test]
    fn one_draft_per_slot_newest_first_and_empty_ones_go() {
        let mut list = Vec::new();
        upsert(&mut list, d("b", None, "one", 1));
        upsert(&mut list, d("b", Some("5"), "two", 2));
        upsert(&mut list, d("c", None, "three", 3));
        upsert(&mut list, d("b", None, "one, edited", 4));
        let texts: Vec<_> = list.iter().map(|x| x.text.as_str()).collect();
        assert_eq!(texts, ["one, edited", "three", "two"]);
        assert_eq!(find(&list, "b", Some("5")).unwrap().text, "two");
        upsert(&mut list, d("b", Some("5"), "  ", 5));
        assert!(find(&list, "b", Some("5")).is_none());
        assert_eq!(list.len(), 2);
    }

    #[test]
    fn drafts_are_bounded_in_number_and_size() {
        let mut list = Vec::new();
        for i in 0..(MAX_DRAFTS as i64 + 10) {
            upsert(&mut list, d("b", Some(&i.to_string()), "x", i));
        }
        assert_eq!(list.len(), MAX_DRAFTS);
        assert!(find(&list, "b", Some("0")).is_none(), "the oldest went");
        upsert(&mut list, d("b", None, &"é".repeat(MAX_DRAFT_BYTES), 99));
        let big = find(&list, "b", None).unwrap();
        assert!(big.text.len() <= MAX_DRAFT_BYTES);
        assert!(big.text.chars().all(|c| c == 'é'));
    }

    #[test]
    fn seeding_happens_only_where_nothing_was_stored() {
        store::remove(&storage_key());
        seed(vec![
            d("b", None, "seeded", 1),
            d("b", Some("7"), "seeded", 2),
        ]);
        assert_eq!(load().len(), 2);
        let mut list = load();
        upsert(&mut list, d("b", None, "mine", 3));
        list.retain(|x| x.target.is_none());
        persist(&list);
        seed(vec![d("c", None, "seeded again", 4)]);
        let list = load();
        assert_eq!(list.len(), 1, "a list the reader changed is left alone");
        assert_eq!(find(&list, "b", None).unwrap().text, "mine");
        store::remove(&storage_key());
    }
}
