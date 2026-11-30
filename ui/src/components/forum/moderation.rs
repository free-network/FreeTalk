//! What the board index's moderation records (phase 2) do to the forum: a
//! pure step of `board_view` after the index's categories are folded in.
//!
//! `freetalk_index_core::moderation` decides which records count (the
//! signer's powers for the post's category at the record's DAG position)
//! and what stands now; this module applies that to the board's messages:
//! moves, merges and splits refile posts, retitles and splits rename them,
//! hidden and trashed posts leave the lists with their replies, a closed
//! thread keeps only the replies its close counted, and pinned, announced
//! and closed threads and purge notices are listed for the views. Nothing
//! is removed from the room: the posts stay there, and moderators see the
//! hidden and trashed ones in the admin view.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use freetalk_index_core::{BoardPosts, ModerationView, Place, RecordId};
use river_core::room_state::message::MessageId;

use super::ForumMessage;

/// A post moderation took out of the lists: hidden or trashed.
#[derive(Clone, PartialEq, Debug)]
pub struct RemovedPost {
    pub message: ForumMessage,
    pub trashed: bool,
    /// The record that hid or trashed it.
    pub record: RecordId,
    /// Its replies that left with it.
    pub replies: usize,
}

/// A replacement notice of a purged post, shown in `category`.
#[derive(Clone, PartialEq, Debug)]
pub struct PurgeNotice {
    pub post: MessageId,
    pub category: Option<MessageId>,
    pub text: String,
    pub record: RecordId,
}

/// The board's moderation as the views read it.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct BoardModeration {
    pub pinned: BTreeSet<MessageId>,
    pub announced: BTreeSet<MessageId>,
    pub closed: BTreeSet<MessageId>,
    /// Per closed thread: replies outside its close's frontier, not shown.
    pub late_replies: BTreeMap<MessageId, usize>,
    pub removed: Vec<RemovedPost>,
    pub notices: Vec<PurgeNotice>,
    /// The materialized moderation (verdicts, records), for the audit log.
    pub view: Option<Arc<ModerationView>>,
}

/// The posts and categories of `messages` as the materializer reads them:
/// a post's parent is a category, a post, or (missing, or none) the root.
pub fn board_posts(messages: &[ForumMessage]) -> BoardPosts {
    let kinds: HashMap<&MessageId, bool> =
        messages.iter().map(|m| (&m.id, m.is_category())).collect();
    let mut b = BoardPosts::default();
    for m in messages {
        let parent = m
            .parent
            .as_ref()
            .and_then(|p| kinds.get(p).map(|c| (p, *c)));
        if m.is_category() {
            let p = parent.filter(|(_, c)| *c).map(|(p, _)| p.clone());
            b.categories.insert(m.id.clone(), p);
        } else {
            let place = match parent {
                Some((p, true)) => Place::Category(Some(p.clone())),
                Some((p, false)) => Place::Reply(p.clone()),
                None => Place::Category(None),
            };
            b.posts.insert(m.id.clone(), place);
        }
    }
    b
}

/// Applies `v` to `messages` (see the module docs).
pub fn apply(messages: &mut Vec<ForumMessage>, v: Arc<ModerationView>) -> BoardModeration {
    for m in messages.iter_mut() {
        if m.is_category() {
            continue;
        }
        if let Some((_, place)) = v.places.get(&m.id) {
            m.parent = match place {
                Place::Category(c) => c.clone(),
                Place::Reply(r) => Some(r.clone()),
            };
        }
        if let Some((_, title)) = v.titles.get(&m.id) {
            m.title = title.clone();
        }
    }
    let children = |messages: &[ForumMessage]| {
        let mut c: HashMap<MessageId, Vec<MessageId>> = HashMap::new();
        for m in messages.iter().filter(|m| !m.is_category()) {
            if let Some(p) = &m.parent {
                c.entry(p.clone()).or_default().push(m.id.clone());
            }
        }
        c
    };
    let subtree = |kids: &HashMap<MessageId, Vec<MessageId>>, root: &MessageId| {
        let mut out = BTreeSet::new();
        let mut stack = vec![root.clone()];
        while let Some(x) = stack.pop() {
            if out.insert(x.clone()) {
                stack.extend(kids.get(&x).into_iter().flatten().cloned());
            }
        }
        out
    };

    let mut out = BoardModeration::default();
    // Hidden and trashed posts leave with their replies.
    let kids = children(messages);
    let mut gone: BTreeSet<MessageId> = BTreeSet::new();
    for (map, trashed) in [(&v.hidden, false), (&v.trashed, true)] {
        for (post, record) in map {
            let Some(m) = messages.iter().find(|m| &m.id == post && !m.is_category()) else {
                continue;
            };
            if gone.contains(post) {
                continue;
            }
            let tree = subtree(&kids, post);
            out.removed.push(RemovedPost {
                message: m.clone(),
                trashed,
                record: *record,
                replies: tree.len() - 1,
            });
            gone.extend(tree);
        }
    }
    messages.retain(|m| !gone.contains(&m.id));
    // A closed thread keeps the replies its close counted (and the counted
    // ones' own counted replies).
    let kids = children(messages);
    let mut late: BTreeSet<MessageId> = BTreeSet::new();
    for (post, (_, frontier)) in &v.closed {
        if !messages.iter().any(|m| &m.id == post) {
            continue;
        }
        out.closed.insert(post.clone());
        let mut hidden_here = 0;
        let mut stack: Vec<MessageId> = kids.get(post).cloned().unwrap_or_default();
        while let Some(x) = stack.pop() {
            if frontier.contains(&x) {
                stack.extend(kids.get(&x).into_iter().flatten().cloned());
            } else {
                let tree = subtree(&kids, &x);
                hidden_here += tree.len();
                late.extend(tree);
            }
        }
        if hidden_here > 0 {
            out.late_replies.insert(post.clone(), hidden_here);
        }
    }
    messages.retain(|m| !late.contains(&m.id));
    let shown: BTreeSet<&MessageId> = messages.iter().map(|m| &m.id).collect();
    out.pinned = v
        .pinned
        .keys()
        .filter(|p| shown.contains(p))
        .cloned()
        .collect();
    out.announced = v
        .announced
        .keys()
        .filter(|p| shown.contains(p))
        .cloned()
        .collect();
    out.notices = v
        .notices
        .iter()
        .filter(|(post, _)| !shown.contains(post))
        .map(|(post, (record, category, text))| PurgeNotice {
            post: post.clone(),
            category: category.clone(),
            text: text.clone(),
            record: *record,
        })
        .collect();
    out.removed
        .sort_by_key(|r| (r.message.time, r.message.id.0 .0));
    out.view = Some(v);
    out
}
