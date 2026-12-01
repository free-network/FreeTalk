//! Moderation (phase 2): what the board's moderation records do to the
//! room's posts. A pure function of the held record set and the room's posts
//! ([`BoardPosts`]), so every reader with the same room and index shows the
//! same board, whatever order either arrived in.
//!
//! # Authority
//!
//! A moderation record ([`IndexBody::Moderate`]) takes effect when its signer
//! held the power its action needs (see [`ModAction`]) for the category the
//! post was in **at the record's position**: the post's place in the room,
//! changed by the moves, merges and splits in the record's causal past. The
//! power is judged as for every ordinary record (`materialize.rs`): grants
//! and group entries in the causal past, every effective revocation counted,
//! never a claimed time. A grant on a category covers its subcategories
//! (`BoardPosts::categories`). Records that fail are held and ignored with a
//! reason; nothing here can make a merge fail.
//!
//! # Effect
//!
//! Records on one subject of one post ([`Subject`]) supersede those in their
//! causal past; of the concurrent ones left, the highest record id wins. An
//! ignored record supersedes nothing. A post whose place chain loops (two
//! merges into each other) keeps the room's place for the loop's post with
//! the lowest id.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

use ed25519_dalek::VerifyingKey;
use river_core::room_state::message::MessageId;

use crate::record::{IndexRecord, MAX_FRONTIER_ENTRIES, MAX_FRONTIER_PAGES};

use crate::materialize::{AuthorityView, Ctx, Eval, Reason};
use crate::record::{IndexBody, Key, ModAction, Power, RecordId, Subject};
use crate::state::IndexState;

/// Where a post is filed: in a category (`None`: the board root), or as a
/// reply to another post.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum Place {
    Category(Option<MessageId>),
    Reply(MessageId),
}

/// What the materializer needs from the room: every post and reply the
/// board shows, where the room files it, and the board's category tree.
#[derive(Clone, PartialEq, Eq, Hash, Debug, Default)]
pub struct BoardPosts {
    pub posts: BTreeMap<MessageId, Place>,
    /// Every category the board shows, with its parent (`None`: top level).
    pub categories: BTreeMap<MessageId, Option<MessageId>>,
    /// Leftovers: the room's own parent of each room category, before the
    /// index's records apply. A record's power is judged on the tree at its
    /// position: a category's parent is the one its index records in the
    /// record's causal past give, else the room's. Empty: the room's tree is
    /// `categories`.
    pub room_categories: BTreeMap<MessageId, Option<MessageId>>,
}

/// What the moderation records do now.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct ModerationView {
    /// Pinned threads, with the winning record.
    pub pinned: BTreeMap<MessageId, RecordId>,
    pub announced: BTreeMap<MessageId, RecordId>,
    /// Closed threads: the record and the replies that still count.
    pub closed: BTreeMap<MessageId, (RecordId, BTreeSet<MessageId>)>,
    pub hidden: BTreeMap<MessageId, RecordId>,
    pub trashed: BTreeMap<MessageId, RecordId>,
    /// Posts filed elsewhere than the room says (moves, merges, splits).
    pub places: BTreeMap<MessageId, (RecordId, Place)>,
    /// Thread titles set by a retitle or a split.
    pub titles: BTreeMap<MessageId, (RecordId, String)>,
    /// Replacement notices of purged posts: the record, the category they
    /// show under, the text.
    pub notices: BTreeMap<MessageId, (RecordId, Option<MessageId>, String)>,
    /// Phase 3: threads approved in a moderated category.
    pub approved: BTreeMap<MessageId, RecordId>,
    /// Phase 3: threads rejected in a moderated category.
    pub rejected: BTreeMap<MessageId, RecordId>,
    /// Every complete moderation record: whether it took effect, else why not.
    pub verdicts: BTreeMap<RecordId, Result<(), Reason>>,
}

impl IndexState {
    /// The authority view and what the moderation records do to `posts`.
    pub fn materialize_board(
        &self,
        board_owner: &VerifyingKey,
        posts: &BoardPosts,
    ) -> (AuthorityView, ModerationView) {
        let ev = Eval::new(self, Key(*board_owner));
        let authority = ev.view();
        let moderation = Moderation::new(&ev, posts).view();
        (authority, moderation)
    }

    /// [`Self::materialize_board`]'s moderation half.
    pub fn moderate(&self, board_owner: &VerifyingKey, posts: &BoardPosts) -> ModerationView {
        self.materialize_board(board_owner, posts).1
    }

    /// Signs a close of thread `post` counting `replies` (leftovers: paged
    /// close frontiers): the first [`MAX_FRONTIER_ENTRIES`] inline, the rest
    /// on [`IndexBody::ReplyPage`] records written side by side on the
    /// (folded) heads, which the close then lists as its only parents. At
    /// most [`MAX_FRONTIER_PAGES`] pages. Folds, pages and the close, in
    /// order; nothing is applied.
    pub fn sign_close(
        &self,
        board_owner: &VerifyingKey,
        post: MessageId,
        replies: BTreeSet<MessageId>,
        reason: crate::ModReason,
        key: &ed25519_dalek::SigningKey,
    ) -> Result<Vec<IndexRecord>, crate::IndexError> {
        let mut rest: Vec<MessageId> = replies.into_iter().collect();
        let inline: BTreeSet<MessageId> =
            rest.drain(..rest.len().min(MAX_FRONTIER_ENTRIES)).collect();
        if rest.is_empty() {
            return self.sign_next(
                board_owner,
                IndexBody::Moderate {
                    action: ModAction::Close {
                        post,
                        frontier: inline,
                        pages: BTreeSet::new(),
                    },
                    reason,
                },
                key,
            );
        }
        let chunks: Vec<BTreeSet<MessageId>> = rest
            .chunks(MAX_FRONTIER_ENTRIES)
            .map(|c| c.iter().cloned().collect())
            .collect();
        if chunks.len() > MAX_FRONTIER_PAGES {
            return Err(crate::IndexError::Malformed(format!(
                "a close counts at most {} replies",
                MAX_FRONTIER_ENTRIES * (MAX_FRONTIER_PAGES + 1)
            )));
        }
        let (mut out, heads) = self.folded_heads(board_owner, key)?;
        let mut pages = BTreeSet::new();
        for entries in chunks {
            let page = IndexRecord::sign(
                board_owner,
                heads.clone(),
                IndexBody::ReplyPage { entries },
                key,
            )?;
            pages.insert(page.id());
            out.push(page);
        }
        out.push(IndexRecord::sign(
            board_owner,
            pages.clone(),
            IndexBody::Moderate {
                action: ModAction::Close {
                    post,
                    frontier: inline,
                    pages,
                },
                reason,
            },
            key,
        )?);
        Ok(out)
    }

    /// Every held record, ancestors first (the audit log's order): by depth,
    /// then id. A pure function of the set.
    pub fn topological(&self) -> Vec<RecordId> {
        let dag = crate::dag::Dag::new(self.records());
        dag.order.iter().map(|&i| dag.ids[i]).collect()
    }
}

/// Bound on a place chain's length and on loop cuts per question.
const MAX_CHAIN: usize = 256;

struct Moderation<'e, 'a> {
    ev: &'e Eval<'a>,
    posts: &'e BoardPosts,
    /// Records by (subject, post), and each record's action.
    subjects: BTreeMap<(Subject, MessageId), Vec<usize>>,
    actions: BTreeMap<usize, &'a ModAction>,
    memo: RefCell<BTreeMap<usize, Result<(), Reason>>>,
}

impl<'e, 'a> Moderation<'e, 'a> {
    fn new(ev: &'e Eval<'a>, posts: &'e BoardPosts) -> Self {
        let mut subjects: BTreeMap<(Subject, MessageId), Vec<usize>> = BTreeMap::new();
        let mut actions = BTreeMap::new();
        for (i, r) in ev.dag.recs.iter().enumerate() {
            if let IndexBody::Moderate { action, .. } = &r.body {
                actions.insert(i, action);
                for s in action.subjects() {
                    subjects
                        .entry((*s, action.post().clone()))
                        .or_default()
                        .push(i);
                }
            }
        }
        Moderation {
            ev,
            posts,
            subjects,
            actions,
            memo: RefCell::new(BTreeMap::new()),
        }
    }

    /// `c` and its ancestors in the board's tree (a loop ends the walk).
    fn chain(&self, c: &Option<MessageId>) -> Vec<MessageId> {
        let mut out: Vec<MessageId> = Vec::new();
        let mut next = c.clone();
        while let Some(c) = next {
            if out.contains(&c) || out.len() >= MAX_CHAIN {
                break;
            }
            next = self.posts.categories.get(&c).cloned().flatten();
            out.push(c);
        }
        out
    }

    /// `c` and its ancestors in the tree at record `x`'s position: each
    /// category's parent from the winning valid index category record in
    /// `x`'s causal past, else the room's (a retired one ends the walk).
    fn chain_at(&self, c: &Option<MessageId>, x: usize) -> Vec<MessageId> {
        let room = if self.posts.room_categories.is_empty() {
            &self.posts.categories
        } else {
            &self.posts.room_categories
        };
        let mut out: Vec<MessageId> = Vec::new();
        let mut next = c.clone();
        while let Some(c) = next {
            if out.contains(&c) || out.len() >= MAX_CHAIN {
                break;
            }
            let at = self.ev.category_records.get(&c).and_then(|recs| {
                self.winner(recs, |j| {
                    self.ev.dag.before(j, x) && self.ev.valid(j, Ctx::All).is_ok()
                })
            });
            next = match at.map(|j| &self.ev.dag.recs[j].body) {
                Some(IndexBody::Category { content, .. }) => content
                    .as_ref()
                    .and_then(|content| content.parent_category_id.clone()),
                _ => room.get(&c).cloned().flatten(),
            };
            out.push(c);
        }
        out
    }

    /// The winner among `records` (ids of one subject) that pass `keep`:
    /// the maximal ones, then the highest id.
    fn winner(&self, records: &[usize], keep: impl Fn(usize) -> bool) -> Option<usize> {
        let live: Vec<usize> = records.iter().copied().filter(|&i| keep(i)).collect();
        live.iter()
            .copied()
            .filter(|&i| !live.iter().any(|&j| self.ev.dag.before(i, j)))
            .max_by_key(|&i| self.ev.dag.ids[i])
    }

    /// The winning record of (`subject`, `post`) among the valid ones in
    /// `x`'s causal past (`None`: among all valid ones).
    fn winner_at(&self, subject: Subject, post: &MessageId, x: Option<usize>) -> Option<usize> {
        let records = self.subjects.get(&(subject, post.clone()))?;
        self.winner(records, |i| {
            x.is_none_or(|x| self.ev.dag.before(i, x)) && self.valid(i).is_ok()
        })
    }

    fn place_of(&self, i: usize) -> Place {
        match self.actions[&i] {
            ModAction::Move { to, .. } | ModAction::Split { to, .. } => Place::Category(to.clone()),
            ModAction::Merge { into, .. } => Place::Reply(into.clone()),
            other => unreachable!("not a place record: {other:?}"),
        }
    }

    /// The category `post` is in at `x`'s position (`None` for `x`: now).
    /// `Err(UnknownTarget)` when the room does not hold it or a post it
    /// replies to.
    fn category_at(&self, post: &MessageId, x: Option<usize>) -> Result<Option<MessageId>, Reason> {
        let mut cut: BTreeSet<MessageId> = BTreeSet::new();
        'restart: for _ in 0..MAX_CHAIN {
            // Each post on the walk, and whether a record moved it.
            let mut path: Vec<(MessageId, bool)> = Vec::new();
            let mut q = post.clone();
            loop {
                if let Some(pos) = path.iter().position(|(p, _)| *p == q) {
                    // A loop always has a moved post: the room's replies
                    // name older messages.
                    let lowest = path[pos..]
                        .iter()
                        .filter(|(_, moved)| *moved)
                        .map(|(p, _)| p)
                        .min();
                    match lowest {
                        Some(l) => {
                            cut.insert(l.clone());
                            continue 'restart;
                        }
                        None => return Err(Reason::UnknownTarget),
                    }
                }
                if path.len() >= MAX_CHAIN {
                    return Err(Reason::UnknownTarget);
                }
                let moved = (!cut.contains(&q))
                    .then(|| self.winner_at(Subject::Place, &q, x))
                    .flatten()
                    .map(|w| self.place_of(w));
                path.push((q.clone(), moved.is_some()));
                match moved.or_else(|| self.posts.posts.get(&q).cloned()) {
                    None => return Err(Reason::UnknownTarget),
                    Some(Place::Category(c)) => return Ok(c),
                    Some(Place::Reply(r)) => q = r,
                }
            }
        }
        Err(Reason::UnknownTarget)
    }

    fn valid(&self, i: usize) -> Result<(), Reason> {
        if let Some(v) = self.memo.borrow().get(&i) {
            return *v;
        }
        let v = self.judge(i);
        self.memo.borrow_mut().insert(i, v);
        v
    }

    /// The (power, category) pairs record `i` needs, `None` meaning the
    /// whole board.
    fn needs(&self, i: usize) -> Result<Vec<(Power, Option<MessageId>)>, Reason> {
        let action = self.actions[&i];
        let here = |p: &MessageId| self.category_at(p, Some(i));
        let known_category = |c: &Option<MessageId>| match c {
            Some(c) if !self.posts.categories.contains_key(c) => Err(Reason::UnknownTarget),
            _ => Ok(()),
        };
        Ok(match action {
            ModAction::Pin { post } | ModAction::Unpin { post } => {
                vec![(Power::PinPosts, here(post)?)]
            }
            ModAction::Announce { post } | ModAction::Unannounce { post } => {
                here(post)?;
                vec![(Power::PinPosts, None)]
            }
            ModAction::Close { post, .. } | ModAction::Reopen { post } => {
                vec![(Power::ClosePosts, here(post)?)]
            }
            ModAction::Move { post, to } | ModAction::Split { post, to, .. } => {
                known_category(to)?;
                vec![
                    (Power::MovePosts, here(post)?),
                    (Power::MovePosts, to.clone()),
                ]
            }
            ModAction::Merge { post, into } => {
                if post == into {
                    return Err(Reason::UnknownTarget);
                }
                vec![
                    (Power::MovePosts, here(post)?),
                    (Power::MovePosts, here(into)?),
                ]
            }
            ModAction::Hide { post } => vec![(Power::HidePosts, here(post)?)],
            ModAction::Trash { post } => vec![(Power::ManageTrash, here(post)?)],
            ModAction::Restore { post } => {
                let at = here(post)?;
                let undoes_trash = self
                    .winner_at(Subject::Visibility, post, Some(i))
                    .is_some_and(|w| matches!(self.actions[&w], ModAction::Trash { .. }));
                let power = if undoes_trash {
                    Power::ManageTrash
                } else {
                    Power::HidePosts
                };
                vec![(power, at)]
            }
            ModAction::Retitle { post, .. } => vec![(Power::EditPosts, here(post)?)],
            ModAction::Approve { post } | ModAction::Reject { post } => {
                vec![(Power::ManageTrash, here(post)?)]
            }
            ModAction::Notice { post, category, .. } => {
                known_category(category)?;
                // A post the room still holds must be in that category.
                if self.posts.posts.contains_key(post) {
                    let at = here(post)?;
                    if category.is_some() && !self.chain(&at).contains(category.as_ref().unwrap()) {
                        return Err(Reason::UnknownTarget);
                    }
                }
                vec![(Power::HidePosts, category.clone())]
            }
        })
    }

    fn judge(&self, i: usize) -> Result<(), Reason> {
        if !self.ev.dag.complete[i] {
            return Err(Reason::NotAuthorized);
        }
        if self.ev.over_signer_cap.get(i) {
            return Err(Reason::SignerCap);
        }
        if let Some(ModAction::Close { pages, .. }) = self.actions.get(&i) {
            if self.close_pages(i, pages).is_none() {
                return Err(Reason::BadFrontier);
            }
        }
        let k = &self.ev.dag.recs[i].signer;
        for (power, category) in self.needs(i)? {
            let chain = self.chain_at(&category, i);
            let cats: Vec<&MessageId> = chain.iter().collect();
            if !self.ev.has_power(k, power, &cats, i, Ctx::All) {
                return Err(if self.ev.has_power(k, power, &cats, i, Ctx::Unrevoked) {
                    Reason::Revoked
                } else {
                    Reason::MissingPower(power)
                });
            }
        }
        Ok(())
    }

    /// The reply ids on a close's pages (leftovers: paged close
    /// frontiers): each page must be a parent of the close and a
    /// [`IndexBody::ReplyPage`] by the close's signer, else `None`.
    fn close_pages(&self, i: usize, pages: &BTreeSet<RecordId>) -> Option<BTreeSet<MessageId>> {
        let dag = &self.ev.dag;
        let r = dag.recs[i];
        let mut out = BTreeSet::new();
        for p in pages {
            if !r.parents.contains(p) {
                return None;
            }
            let page = dag.recs[*dag.index.get(p)?];
            match &page.body {
                IndexBody::ReplyPage { entries } if page.signer == r.signer => {
                    out.extend(entries.iter().cloned());
                }
                _ => return None,
            }
        }
        Some(out)
    }

    fn view(&self) -> ModerationView {
        let mut v = ModerationView::default();
        let dag = &self.ev.dag;
        // Ancestors first, so every question finds its past memoized.
        for &i in &dag.order {
            if dag.complete[i] && self.actions.contains_key(&i) {
                v.verdicts.insert(dag.ids[i], self.valid(i));
            }
        }
        for ((subject, post), records) in &self.subjects {
            let Some(w) = self.winner(records, |i| self.valid(i).is_ok()) else {
                continue;
            };
            let id = dag.ids[w];
            let post = post.clone();
            match (subject, self.actions[&w]) {
                (Subject::Pin, ModAction::Pin { .. }) => {
                    v.pinned.insert(post, id);
                }
                (Subject::Announce, ModAction::Announce { .. }) => {
                    v.announced.insert(post, id);
                }
                (
                    Subject::Close,
                    ModAction::Close {
                        frontier, pages, ..
                    },
                ) => {
                    let mut all = frontier.clone();
                    all.extend(self.close_pages(w, pages).unwrap_or_default());
                    v.closed.insert(post, (id, all));
                }
                (Subject::Visibility, ModAction::Hide { .. }) => {
                    v.hidden.insert(post, id);
                }
                (Subject::Visibility, ModAction::Trash { .. }) => {
                    v.trashed.insert(post, id);
                }
                (Subject::Place, _) => {
                    v.places.insert(post, (id, self.place_of(w)));
                }
                (Subject::Title, ModAction::Retitle { title, .. })
                | (Subject::Title, ModAction::Split { title, .. }) => {
                    v.titles.insert(post, (id, title.clone()));
                }
                // A sealed notice (private boards) stands with an empty
                // `text`; the reader opens `sealed_text` with the room's
                // secret (`notices` carries the record id).
                (
                    Subject::Notice,
                    ModAction::Notice {
                        category,
                        text,
                        sealed_text,
                        ..
                    },
                ) if !text.is_empty() || sealed_text.is_some() => {
                    v.notices.insert(post, (id, category.clone(), text.clone()));
                }
                (Subject::Approval, ModAction::Approve { .. }) => {
                    v.approved.insert(post, id);
                }
                (Subject::Approval, ModAction::Reject { .. }) => {
                    v.rejected.insert(post, id);
                }
                _ => {}
            }
        }
        cut_place_loops(&mut v.places, &self.posts.posts);
        v
    }
}

/// A place chain that loops (merges into each other) would file its posts
/// under nothing: the loop's post with the lowest id keeps the room's place.
/// Loops are found in the current graph and cut one at a time, lowest
/// starting post first, so the result does not depend on map order.
fn cut_place_loops(
    places: &mut BTreeMap<MessageId, (RecordId, Place)>,
    room: &BTreeMap<MessageId, Place>,
) {
    for _ in 0..MAX_CHAIN {
        let parent = |q: &MessageId| -> Option<MessageId> {
            match places.get(q).map(|(_, p)| p).or_else(|| room.get(q)) {
                Some(Place::Reply(r)) => Some(r.clone()),
                _ => None,
            }
        };
        let mut found = None;
        'starts: for start in places.keys() {
            let mut path = vec![start.clone()];
            let mut q = start.clone();
            while let Some(p) = parent(&q) {
                if let Some(pos) = path.iter().position(|x| *x == p) {
                    found = path[pos..]
                        .iter()
                        .filter(|x| places.contains_key(*x))
                        .min()
                        .cloned();
                    break 'starts;
                }
                if path.len() >= MAX_CHAIN {
                    break;
                }
                path.push(p.clone());
                q = p;
            }
        }
        match found {
            Some(lowest) => {
                places.remove(&lowest);
            }
            None => return,
        }
    }
}
