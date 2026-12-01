//! Phase 3 in `board_view`: the approval queue of moderated categories,
//! thread authors' hidden replies, reports (opened for moderators), warnings
//! and suspensions. A pure step after the index's moderation (`moderation.rs`).
//!
//! - **Approval.** A thread filed directly in a category whose index layout
//!   is `moderated` shows only once an approval record names it, unless its
//!   author holds `ManageTrash` there now (the owner, admins, approvers). A
//!   rejected one stays hidden. The author still sees their own pending or
//!   rejected thread, marked. Moderators see the waiting ones in the admin
//!   view's queue.
//! - **Thread authors** hide replies in a thread that opted in
//!   (`room_records::author_moderation`); the replies leave the thread with
//!   their own replies, and the thread shows how many.
//! - **Reports** are listed for moderators only, opened with the keyring of
//!   this client's key (`freetalk_index_core::seal::Keyring`).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use chrono::{DateTime, Utc};
use ed25519_dalek::SigningKey;
use freetalk_index_core::seal::Keyring;
use freetalk_index_core::{
    EpochScope, Key, MemberAction, ModReason, ModerationView, Power, RecordId, ResolutionView,
};
use river_core::room_state::member::MemberId;
use river_core::room_state::message::MessageId;

use super::room_records::{ReportBodyV1, RoomRecords};
use super::ForumMessage;
use crate::board_index::BoardIndex;

/// A report as a moderator's queue shows it.
#[derive(Clone, PartialEq, Debug)]
pub struct BoardReport {
    pub id: MessageId,
    pub author_id: MemberId,
    pub author_name: String,
    pub time: DateTime<Utc>,
    pub epoch: RecordId,
    /// `None`: this client holds no key that opens it.
    pub body: Option<ReportBodyV1>,
    pub resolution: Option<ResolutionView>,
}

impl BoardReport {
    pub fn is_open(&self) -> bool {
        !self.resolution.as_ref().is_some_and(|r| r.resolved)
    }
}

/// A warning or suspension, with names.
#[derive(Clone, PartialEq, Debug)]
pub struct MemberNoteView {
    pub record: RecordId,
    pub member: Key,
    pub member_id: MemberId,
    pub member_name: String,
    pub by_name: String,
    pub reason: ModReason,
    /// Suspensions: the intended end (unix seconds).
    pub until: Option<u64>,
    /// Suspensions: River still bans the member.
    pub banned: bool,
}

impl MemberNoteView {
    /// A suspension whose end has passed (by this device's clock: a hint for
    /// the owner or an admin, never an authority).
    pub fn due(&self, now_secs: u64) -> bool {
        self.until.is_some_and(|u| now_secs >= u)
    }
}

/// Where a thread in a moderated category stands for its author.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Approval {
    Pending,
    Rejected,
}

/// Phase 3 as the views read it.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct BoardQueue {
    /// This client's key is a moderator of the board (owner, admin, or a
    /// `HidePosts` holder) on a public board.
    pub is_moderator: bool,
    /// The epoch a report is sealed to now, and its public key; `None` when
    /// there is none or it still reaches a removed moderator.
    pub report_epoch: Option<(RecordId, [u8; 32])>,
    /// Reports, oldest first (moderators only).
    pub reports: Vec<BoardReport>,
    /// Threads waiting for approval (moderators only).
    pub pending: Vec<ForumMessage>,
    /// Rejected threads, with the record (moderators only).
    pub rejected: Vec<(ForumMessage, RecordId)>,
    /// Your own threads that wait or were rejected (shown to you, marked).
    pub own: BTreeMap<MessageId, Approval>,
    pub warnings: Vec<MemberNoteView>,
    pub suspensions: Vec<MemberNoteView>,
    /// Threads whose author may hide replies in them.
    pub author_moderated: BTreeSet<MessageId>,
    /// Per thread, the replies its author hid (each with its own replies).
    pub author_hidden: BTreeMap<MessageId, Vec<ForumMessage>>,
}

impl BoardQueue {
    pub fn approval(&self, id: &MessageId) -> Option<Approval> {
        self.own.get(id).copied()
    }

    /// Warnings addressed to `me`.
    pub fn warnings_for(&self, me: Option<MemberId>) -> Vec<MemberNoteView> {
        self.warnings
            .iter()
            .filter(|w| Some(w.member_id) == me)
            .cloned()
            .collect()
    }

    pub fn open_reports(&self) -> usize {
        self.reports.iter().filter(|r| r.is_open()).count()
    }
}

/// `r` as this client reads it (leftovers: private boards): a sealed text
/// opened, or [`super::sealed::SEALED_REASON`] in its place. The code and
/// the sealed box stay.
pub fn shown_reason(
    r: &ModReason,
    ring: Option<&Keyring>,
    secrets: &HashMap<u32, [u8; 32]>,
) -> ModReason {
    let mut out = r.clone();
    if r.sealed.is_some() {
        out.text = super::sealed::reason_text(r, ring, secrets)
            .unwrap_or_else(|| super::sealed::SEALED_REASON.to_string());
    }
    out
}

/// What [`apply`] reads from the room besides the messages.
pub struct QueueInputs<'a> {
    pub index: Option<&'a BoardIndex>,
    pub moderation: Option<&'a ModerationView>,
    /// Categories' layouts from the index.
    pub moderated: BTreeSet<MessageId>,
    pub records: RoomRecords,
    pub self_id: Option<MemberId>,
    pub self_sk: Option<&'a SigningKey>,
    pub public: bool,
    /// The room's secrets, to open what a private board seals to it.
    pub secrets: &'a HashMap<u32, [u8; 32]>,
    pub member_key: &'a dyn Fn(MemberId) -> Option<Key>,
    pub name_of: &'a dyn Fn(MemberId) -> String,
    pub banned: BTreeSet<MemberId>,
}

thread_local! {
    /// The last keyring per board: (index fingerprint, key) -> keyring.
    static KEYRINGS: std::cell::RefCell<HashMap<[u8; 32], (u64, Arc<Keyring>)>> =
        Default::default();
}

pub(crate) fn keyring(ix: &BoardIndex, sk: &SigningKey) -> Arc<Keyring> {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    sk.verifying_key().as_bytes().hash(&mut h);
    for (scope, epochs) in &ix.view.epochs {
        format!("{scope:?}").hash(&mut h);
        for id in epochs.keys() {
            id.0.hash(&mut h);
        }
    }
    let fp = h.finish();
    let owner = ix.owner.to_bytes();
    if let Some(k) = KEYRINGS.with(|m| {
        m.borrow()
            .get(&owner)
            .filter(|(f, _)| *f == fp)
            .map(|(_, k)| k.clone())
    }) {
        return k;
    }
    let k = Arc::new(Keyring::open(&ix.state, &ix.view, sk));
    KEYRINGS.with(|m| m.borrow_mut().insert(owner, (fp, k.clone())));
    k
}

/// The thread `id` is in: itself when its parent is a category or nothing.
fn thread_of(by_id: &HashMap<MessageId, &ForumMessage>, id: &MessageId) -> Option<MessageId> {
    let mut cur = by_id.get(id)?;
    for _ in 0..256 {
        if cur.is_category() {
            return None;
        }
        match cur.parent.as_ref().and_then(|p| by_id.get(p)) {
            Some(p) if !p.is_category() => cur = p,
            _ => return Some(cur.id.clone()),
        }
    }
    None
}

fn subtree(messages: &[ForumMessage], root: &MessageId) -> BTreeSet<MessageId> {
    let mut kids: HashMap<&MessageId, Vec<&MessageId>> = HashMap::new();
    for m in messages.iter().filter(|m| !m.is_category()) {
        if let Some(p) = &m.parent {
            kids.entry(p).or_default().push(&m.id);
        }
    }
    let mut out = BTreeSet::new();
    let mut stack = vec![root];
    while let Some(x) = stack.pop() {
        if out.insert(x.clone()) {
            stack.extend(kids.get(x).into_iter().flatten().copied());
        }
    }
    out
}

/// Applies phase 3 to `messages` (see the module docs).
pub fn apply(messages: &mut Vec<ForumMessage>, input: QueueInputs<'_>) -> BoardQueue {
    let mut q = BoardQueue::default();
    let view = input.index.map(|ix| &ix.view);
    let self_key = input.self_sk.map(|sk| Key(sk.verifying_key()));
    q.is_moderator =
        matches!((view, &self_key), (Some(v), Some(k)) if v.is_moderator(k));

    // Approval in moderated categories.
    let categories: BTreeSet<MessageId> = messages
        .iter()
        .filter(|m| m.is_category())
        .map(|m| m.id.clone())
        .collect();
    let mut gone: BTreeSet<MessageId> = BTreeSet::new();
    if let Some(v) = view {
        for m in messages.iter() {
            let Some(cat) = m.parent.as_ref() else {
                continue;
            };
            if m.is_category() || !categories.contains(cat) || !input.moderated.contains(cat) {
                continue;
            }
            let approved = input
                .moderation
                .is_some_and(|mv| mv.approved.contains_key(&m.id));
            let trusted = (input.member_key)(m.author_id)
                .is_some_and(|k| v.has_power(&k, Power::ManageTrash, Some(cat)));
            if approved || trusted {
                continue;
            }
            let rejected = input.moderation.and_then(|mv| mv.rejected.get(&m.id));
            let state = if rejected.is_some() {
                Approval::Rejected
            } else {
                Approval::Pending
            };
            if q.is_moderator {
                match rejected {
                    Some(r) => q.rejected.push((m.clone(), *r)),
                    None => q.pending.push(m.clone()),
                }
            }
            if m.is_self {
                q.own.insert(m.id.clone(), state);
            } else {
                gone.insert(m.id.clone());
            }
        }
    }
    let mut hidden: BTreeSet<MessageId> = BTreeSet::new();
    for id in &gone {
        hidden.extend(subtree(messages, id));
    }
    messages.retain(|m| !hidden.contains(&m.id));

    // Thread authors' hidden replies.
    {
        let by_id: HashMap<MessageId, &ForumMessage> =
            messages.iter().map(|m| (m.id.clone(), m)).collect();
        let am = super::room_records::author_moderation(
            &input.records.topic_mods,
            |t| {
                by_id
                    .get(t)
                    .filter(|m| thread_of(&by_id, &m.id).as_ref() == Some(t))
                    .map(|m| m.author_id)
            },
            |r| thread_of(&by_id, r),
        );
        q.author_moderated = am.opted_in;
        let mut out: BTreeSet<MessageId> = BTreeSet::new();
        for (reply, thread) in &am.hidden {
            if out.contains(reply) {
                continue;
            }
            if let Some(m) = by_id.get(reply) {
                q.author_hidden
                    .entry(thread.clone())
                    .or_default()
                    .push((*m).clone());
            }
            out.extend(subtree(messages, reply));
        }
        messages.retain(|m| !out.contains(&m.id));
    }

    let Some(v) = view else {
        return q;
    };
    // Reports: the epoch to seal to, and the queue for moderators.
    // Leftovers: private boards report too (River seals the message again).
    {
        q.report_epoch = v.sealable_epoch(&EpochScope::Moderators).and_then(|id| {
            v.epochs
                .get(&EpochScope::Moderators)
                .and_then(|m| m.get(&id))
                .map(|e| (id, e.public))
        });
    }
    if q.is_moderator {
        let ring = match (input.index, input.self_sk) {
            (Some(ix), Some(sk)) => Some(keyring(ix, sk)),
            _ => None,
        };
        for r in &input.records.reports {
            let body = ring
                .as_ref()
                .and_then(|k| k.get(&r.content.epoch))
                .and_then(|key| r.content.open(key));
            q.reports.push(BoardReport {
                id: r.id.clone(),
                author_id: r.author,
                author_name: (input.name_of)(r.author),
                time: DateTime::from_timestamp_millis(r.time_ms).unwrap_or_default(),
                epoch: r.content.epoch,
                body,
                resolution: v.resolutions.get(&r.id).cloned().map(|mut res| {
                    res.reason = shown_reason(&res.reason, ring.as_deref(), input.secrets);
                    res
                }),
            });
        }
    }

    // Warnings and suspensions, with names.
    // A banned member's nickname leaves the room with them: name the key.
    let named = |k: &Key, id: MemberId| {
        let n = (input.name_of)(id);
        if n == crate::util::display_name::UNKNOWN_MEMBER {
            format!("key {}", super::index_panel::key_short(k))
        } else {
            n
        }
    };
    let note_ring = match (input.index, input.self_sk) {
        (Some(ix), Some(sk)) => Some(keyring(ix, sk)),
        _ => None,
    };
    let note = |n: &freetalk_index_core::MemberNote| {
        let member = *n.action.member();
        let member_id = MemberId::from(&member.0);
        MemberNoteView {
            record: n.record,
            member,
            member_id,
            member_name: named(&member, member_id),
            by_name: (input.name_of)(MemberId::from(&n.signer.0)),
            reason: shown_reason(&n.reason, note_ring.as_deref(), input.secrets),
            until: match n.action {
                MemberAction::Suspend { until, .. } => Some(until),
                _ => None,
            },
            banned: input.banned.contains(&member_id),
        }
    };
    q.warnings = v.warnings.values().map(note).collect();
    q.suspensions = v.suspensions.values().map(note).collect();
    let _ = input.self_id;
    q
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::components::forum::tests::msg;

    #[test]
    fn thread_of_walks_replies_to_their_thread() {
        let messages = vec![
            msg(1, None, true),
            msg(2, Some(1), false),
            msg(3, Some(2), false),
        ];
        let by_id: HashMap<MessageId, &ForumMessage> =
            messages.iter().map(|m| (m.id.clone(), m)).collect();
        let id = |n| {
            messages
                .iter()
                .find(|m| m.id == msg(n, None, false).id)
                .unwrap()
                .id
                .clone()
        };
        assert_eq!(thread_of(&by_id, &id(3)), Some(id(2)));
        assert_eq!(thread_of(&by_id, &id(2)), Some(id(2)));
        assert_eq!(thread_of(&by_id, &id(1)), None);
    }
}
