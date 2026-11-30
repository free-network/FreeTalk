//! Read and unread posts, per board, category and thread.
//!
//! River keeps one read marker per room (`last_read_message_id`), which the
//! board list's badges, the tab title and River's notifications count from;
//! viewing a board moves it (`routes.rs`). That is too coarse for a forum,
//! so FreeTalk keeps its own marks beside it, per board ([`BoardMarks`]):
//!
//! - a **floor**: everything at or before it is read. A board's floor starts
//!   at River's marker the first time the forum shows the board, so what
//!   River counted as read stays read, and "Mark all read" moves it to the
//!   newest message;
//! - per **thread** (a post and every reply under it), the time up to which
//!   it was read: opening a post marks its thread read.
//!
//! A message is unread when it is not yours and its (clamped) time is after
//! both. Times are the senders' claimed times, so a reply backdated below a
//! mark shows as read: a display hint, never an authority decision.
//!
//! Stored under `freetalk:read:v1` (FREETALK.md): at most [`MAX_BOARDS`]
//! boards, each with at most [`MAX_THREADS`] thread marks; the oldest go.

use super::store;
use super::{BoardView, ForumMessage};
use dioxus::prelude::*;
use river_core::room_state::message::MessageId;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};

pub const MAX_BOARDS: usize = 32;
pub const MAX_THREADS: usize = 300;

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, Default)]
pub struct BoardMarks {
    /// Read up to here (ms since the epoch)
    pub floor_ms: i64,
    /// Post id (`forum::id_string`) -> read up to here
    #[serde(default)]
    pub threads: BTreeMap<String, i64>,
    /// When these marks last changed, for dropping the oldest board
    #[serde(default)]
    pub touched_ms: i64,
}

impl BoardMarks {
    pub fn new(floor_ms: i64) -> Self {
        BoardMarks {
            floor_ms,
            ..Default::default()
        }
    }

    /// Read up to here in the thread of post `post`.
    pub fn seen_until(&self, post: &MessageId) -> i64 {
        let t = self
            .threads
            .get(&super::id_string(post))
            .copied()
            .unwrap_or(i64::MIN);
        t.max(self.floor_ms)
    }

    pub fn mark_thread(&mut self, post: &MessageId, up_to_ms: i64) {
        if up_to_ms <= self.seen_until(post) {
            return;
        }
        self.threads.insert(super::id_string(post), up_to_ms);
        self.bound();
    }

    pub fn mark_all(&mut self, up_to_ms: i64) {
        self.floor_ms = self.floor_ms.max(up_to_ms);
        let floor = self.floor_ms;
        self.threads.retain(|_, t| *t > floor);
    }

    /// Keep the [`MAX_THREADS`] most recently read threads.
    fn bound(&mut self) {
        while self.threads.len() > MAX_THREADS {
            let oldest = self
                .threads
                .iter()
                .min_by_key(|(_, t)| **t)
                .map(|(k, _)| k.clone());
            match oldest {
                Some(k) => {
                    self.threads.remove(&k);
                }
                None => break,
            }
        }
    }
}

/// Board id (base58 owner key) -> its marks.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, Default)]
pub struct ReadMarks {
    pub boards: BTreeMap<String, BoardMarks>,
}

impl ReadMarks {
    /// Change `board`'s marks (created at `floor_ms` if absent).
    pub fn update(&mut self, board: &str, floor_ms: i64, f: impl FnOnce(&mut BoardMarks)) {
        let marks = self
            .boards
            .entry(board.to_string())
            .or_insert_with(|| BoardMarks::new(floor_ms));
        f(marks);
        marks.touched_ms = store::now_ms();
        while self.boards.len() > MAX_BOARDS {
            let oldest = self
                .boards
                .iter()
                .filter(|(k, _)| k.as_str() != board)
                .min_by_key(|(_, m)| m.touched_ms)
                .map(|(k, _)| k.clone());
            match oldest {
                Some(k) => {
                    self.boards.remove(&k);
                }
                None => break,
            }
        }
    }
}

fn storage_key() -> String {
    store::key("read", 1)
}

/// The read marks. Written only from `defer`.
pub static READ_MARKS: GlobalSignal<ReadMarks> =
    Global::new(|| store::load(&storage_key()).unwrap_or_default());

/// Change `board`'s marks and store them (deferred).
pub fn update_marks(board: String, floor_ms: i64, f: impl FnOnce(&mut BoardMarks) + 'static) {
    crate::util::defer(move || {
        READ_MARKS.with_mut(|m| {
            m.update(&board, floor_ms, f);
            store::save(&storage_key(), m);
        });
    });
}

/// Seed example marks (example data, sample board) for boards without any.
/// Writes storage; from `defer` also call [`reload_now`].
pub fn seed(board: String, marks: BoardMarks) {
    let mut all: ReadMarks = store::load(&storage_key()).unwrap_or_default();
    if all.boards.contains_key(&board) {
        return;
    }
    all.boards.insert(board, marks);
    store::save(&storage_key(), &all);
}

pub fn reload_now() {
    *READ_MARKS.write() = store::load(&storage_key()).unwrap_or_default();
}

/// Merges two stored sets of read marks (`store::merge_value`): per board
/// the higher floor, per thread the later mark. `None` when neither decodes.
pub fn merge_json(stored: &str, session: &str) -> Option<String> {
    let a: Option<ReadMarks> = serde_json::from_str(stored).ok();
    let b: Option<ReadMarks> = serde_json::from_str(session).ok();
    let mut out = match (a, b) {
        (None, None) => return None,
        (Some(m), None) | (None, Some(m)) => m,
        (Some(mut a), Some(b)) => {
            for (board, theirs) in b.boards {
                match a.boards.get_mut(&board) {
                    None => {
                        a.boards.insert(board, theirs);
                    }
                    Some(ours) => {
                        ours.floor_ms = ours.floor_ms.max(theirs.floor_ms);
                        ours.touched_ms = ours.touched_ms.max(theirs.touched_ms);
                        for (t, ms) in theirs.threads {
                            let e = ours.threads.entry(t).or_insert(ms);
                            *e = (*e).max(ms);
                        }
                        let floor = ours.floor_ms;
                        ours.threads.retain(|_, t| *t > floor);
                        ours.bound();
                    }
                }
            }
            a
        }
    };
    while out.boards.len() > MAX_BOARDS {
        let oldest = out
            .boards
            .iter()
            .min_by_key(|(_, m)| m.touched_ms)
            .map(|(k, _)| k.clone());
        match oldest {
            Some(k) => {
                out.boards.remove(&k);
            }
            None => break,
        }
    }
    serde_json::to_string(&out).ok()
}

/// `board`'s marks for a render: the stored ones, else a board seen for the
/// first time, read up to River's marker. `None` while the signal is busy
/// (a nudge re-renders).
pub fn marks_for(board: &BoardView) -> Option<BoardMarks> {
    crate::util::signal_guard::anchor();
    match READ_MARKS.try_read() {
        Ok(m) => Some(
            m.boards
                .get(&board.board_id())
                .cloned()
                .unwrap_or_else(|| BoardMarks::new(board.river_read_ms)),
        ),
        Err(_) => {
            crate::util::signal_guard::schedule_nudge();
            None
        }
    }
}

/// Whether `board`'s marks are stored (else the forum keeps the first-view
/// floor, [`ensure_board`]).
pub fn has_marks(board_id: &str) -> bool {
    READ_MARKS
        .try_read()
        .map(|m| m.boards.contains_key(board_id))
        .unwrap_or(true)
}

/// Store a board's first-view floor, so River's marker moving later (it
/// moves when the board is viewed) does not mark its posts read here.
pub fn ensure_board(board_id: String, floor_ms: i64) {
    crate::util::defer(move || {
        if READ_MARKS.peek().boards.contains_key(&board_id) {
            return;
        }
        READ_MARKS.with_mut(|m| {
            m.update(&board_id, floor_ms, |_| {});
            store::save(&storage_key(), m);
        });
    });
}

fn ms(m: &ForumMessage) -> i64 {
    m.time.timestamp_millis()
}

/// Unread counts for one board, computed in one pass.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct UnreadCounts {
    /// Post id -> unread messages in its thread (the post included)
    pub threads: HashMap<MessageId, usize>,
    /// Category id -> unread messages filed under it or its subcategories
    pub categories: HashMap<MessageId, usize>,
    /// Unread messages on the board
    pub total: usize,
    /// Every unread message's id
    pub unread: std::collections::HashSet<MessageId>,
}

impl UnreadCounts {
    pub fn thread(&self, post: &MessageId) -> usize {
        self.threads.get(post).copied().unwrap_or(0)
    }
    pub fn category(&self, category: &MessageId) -> usize {
        self.categories.get(category).copied().unwrap_or(0)
    }
    pub fn is_unread(&self, id: &MessageId) -> bool {
        self.unread.contains(id)
    }
}

/// Every post or reply's thread (its post) on `board`, by id.
pub fn thread_roots(board: &BoardView) -> HashMap<MessageId, MessageId> {
    let by_id: HashMap<&MessageId, &ForumMessage> =
        board.messages.iter().map(|m| (&m.id, m)).collect();
    let mut roots = HashMap::new();
    for m in board.messages.iter().filter(|m| !m.is_category()) {
        let mut cur = m;
        let mut steps = 0;
        while let Some(p) = cur
            .parent
            .as_ref()
            .and_then(|p| by_id.get(p))
            .filter(|p| !p.is_category())
        {
            cur = p;
            steps += 1;
            if steps > board.messages.len() {
                break; // a parent cycle
            }
        }
        roots.insert(m.id.clone(), cur.id.clone());
    }
    roots
}

/// What is unread on `board` under `marks`.
pub fn counts(board: &BoardView, marks: &BoardMarks) -> UnreadCounts {
    let roots = thread_roots(board);
    let mut out = UnreadCounts::default();
    for m in board
        .messages
        .iter()
        .filter(|m| !m.is_category() && !m.is_self)
    {
        let Some(root) = roots.get(&m.id) else {
            continue;
        };
        if ms(m) <= marks.seen_until(root) {
            continue;
        }
        out.unread.insert(m.id.clone());
        *out.threads.entry(root.clone()).or_default() += 1;
        out.total += 1;
        // The thread's category and every category above it.
        if let Some(cat) = board
            .find(root)
            .and_then(|r| r.parent.as_ref())
            .filter(|p| board.find(p).is_some_and(|c| c.is_category()))
        {
            for c in board.category_path(cat) {
                *out.categories.entry(c.id).or_default() += 1;
            }
        }
    }
    out
}

/// The newest message time in `post`'s thread.
pub fn thread_newest_ms(board: &BoardView, post: &MessageId) -> i64 {
    let roots = thread_roots(board);
    board
        .messages
        .iter()
        .filter(|m| roots.get(&m.id) == Some(post))
        .map(ms)
        .max()
        .unwrap_or(i64::MIN)
}

/// The newest post or reply time on `board`.
pub fn board_newest_ms(board: &BoardView) -> i64 {
    board
        .messages
        .iter()
        .filter(|m| !m.is_category())
        .map(ms)
        .max()
        .unwrap_or(0)
}

/// Mark every thread filed under `category` (or its subcategories) read.
pub fn mark_category(board: &BoardView, marks: &mut BoardMarks, category: &MessageId) {
    let roots = thread_roots(board);
    let mut newest: HashMap<MessageId, i64> = HashMap::new();
    for m in board.messages.iter().filter(|m| !m.is_category()) {
        if let Some(root) = roots.get(&m.id) {
            let t = newest.entry(root.clone()).or_insert(i64::MIN);
            *t = (*t).max(ms(m));
        }
    }
    for (root, t) in newest {
        let in_category = board
            .find(&root)
            .and_then(|r| r.parent.as_ref())
            .is_some_and(|p| board.category_path(p).iter().any(|c| &c.id == category));
        if in_category {
            marks.mark_thread(&root, t);
        }
    }
}

/// "N new", for a badge.
pub fn label(n: usize) -> String {
    format!("{n} new")
}

/// A small "N new" badge (nothing for zero).
#[component]
pub fn UnreadBadge(count: usize, testid: String) -> Element {
    if count == 0 {
        return rsx! {};
    }
    rsx! {
        span {
            "data-testid": "{testid}",
            class: "px-2 py-0.5 rounded-full bg-accent text-text-inverse text-xs font-semibold whitespace-nowrap",
            title: if count == 1 { "1 unread message".to_string() } else { format!("{count} unread messages") },
            "{label(count)}"
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{board, msg};
    use super::*;

    fn id(h: i64) -> MessageId {
        MessageId(freenet_scaffold::util::FastHash(h))
    }

    /// 10 a category, 11 its subcategory; 20 a post in 11 with replies 21
    /// and 22 (a reply to 21); 30 a post at the root; 40 your own post.
    /// `msg(id)` is dated `id` seconds after the epoch.
    fn sample() -> BoardView {
        let mut own = msg(40, None, false);
        own.is_self = true;
        board(vec![
            msg(10, None, true),
            msg(11, Some(10), true),
            msg(20, Some(11), false),
            msg(21, Some(20), false),
            msg(22, Some(21), false),
            msg(30, None, false),
            own,
        ])
    }

    #[test]
    fn threads_categories_and_the_board_count_unread_messages() {
        let b = sample();
        let c = counts(&b, &BoardMarks::new(0));
        assert_eq!(c.thread(&id(20)), 3);
        assert_eq!(c.thread(&id(30)), 1);
        assert_eq!(c.thread(&id(40)), 0, "your own posts are never unread");
        assert_eq!(c.category(&id(11)), 3);
        assert_eq!(c.category(&id(10)), 3, "a parent counts its subcategories");
        assert_eq!(c.total, 4);
        assert!(c.is_unread(&id(22)) && !c.is_unread(&id(10)));
    }

    #[test]
    fn a_thread_mark_and_the_floor_read_messages() {
        let b = sample();
        let mut m = BoardMarks::new(0);
        m.mark_thread(&id(20), 21_000);
        let c = counts(&b, &m);
        assert_eq!(c.thread(&id(20)), 1, "only 22 is after the mark");
        assert!(c.is_unread(&id(22)) && !c.is_unread(&id(21)));
        // A thread mark never moves back.
        m.mark_thread(&id(20), 1_000);
        assert_eq!(m.seen_until(&id(20)), 21_000);
        m.mark_all(25_000);
        let c = counts(&b, &m);
        assert_eq!(c.total, 1, "only 30 is after the floor");
        assert!(m.threads.is_empty(), "marks under the floor are dropped");
    }

    #[test]
    fn marking_a_category_reads_every_thread_under_it() {
        let b = sample();
        let mut m = BoardMarks::new(0);
        mark_category(&b, &mut m, &id(10));
        let c = counts(&b, &m);
        assert_eq!(c.category(&id(10)), 0);
        assert_eq!(
            c.thread(&id(30)),
            1,
            "posts outside the category stay unread"
        );
        assert_eq!(thread_newest_ms(&b, &id(20)), 22_000);
        assert_eq!(board_newest_ms(&b), 40_000);
    }

    #[test]
    fn marks_are_bounded() {
        let mut m = BoardMarks::new(0);
        for i in 0..(MAX_THREADS as i64 + 20) {
            m.mark_thread(&id(i), 1_000 + i);
        }
        assert_eq!(m.threads.len(), MAX_THREADS);
        assert!(!m.threads.contains_key("0"), "the oldest mark went");
        let mut all = ReadMarks::default();
        for i in 0..(MAX_BOARDS + 5) {
            all.update(&format!("b{i}"), 0, |_| {});
        }
        assert_eq!(all.boards.len(), MAX_BOARDS);
    }
}
