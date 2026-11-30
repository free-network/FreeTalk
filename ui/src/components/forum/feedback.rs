//! One feedback layer for every forum action: post, reply, edit, delete,
//! reaction, category create and edit, and board index writes. Each action
//! gets a [`Record`] whose [`Outcome`] moves
//!
//! ```text
//! Signing ──► Sent (on this device, waiting for the node) ──► Confirmed
//!    │                                     └─► Local (no node: a local board or an offline build)
//!    └─► Failed(reason) ──Retry──► Signing
//! ```
//!
//! - **Signing / Failed** come from River's outbox (`conversation::outbox`):
//!   the entry the action was queued as. A failed post stays in the outbox
//!   (River's Retry signs it again); a failed action is dropped by River,
//!   so Retry here performs it again.
//! - **Sent**: the entry left the outbox and its messages are in the board
//!   (found by author and timestamp, which signing does not change).
//! - **Confirmed**: the node showed it holds them: an `UpdateResponse`
//!   summary, or a GET or update notification state, that lists their ids
//!   ([`observe_summary`], [`observe_state`], [`observe_update`], called
//!   from River's response handlers). Until then a post shows "Pending".
//! - **Board index writes** follow the index's own anti-entropy
//!   (`board_index::sync`): confirmed once the network shows the records
//!   back, failed after unconfirmed pushes or when this client may not
//!   write them.
//!
//! Failures raise a toast with Retry; the board sync chip ([`SyncChip`])
//! shows the board's and its index's sync state and the recent actions.
//! Records are memory only, like River's outbox: at most [`MAX_RECORDS`].

use crate::components::app::freenet_api::freenet_synchronizer::SynchronizerStatus;
use crate::components::app::sync_info::RoomSyncStatus;
use crate::components::conversation::outbox::{PendingState, OUTBOX};
use dioxus::prelude::*;
use ed25519_dalek::VerifyingKey;
use river_core::room_state::content::CategoryEditPayload;
use river_core::room_state::member::MemberId;
use river_core::room_state::message::MessageId;
use river_core::SignedTime;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

/// The most records kept (newest first).
pub const MAX_RECORDS: usize = 50;
/// Unconfirmed index pushes before an index write counts as failed.
pub const INDEX_FAILURES: u32 = 3;

/// What the user did, with what Retry needs to do it again.
#[derive(Clone, PartialEq, Debug)]
pub enum ForumAction {
    /// A post (`reply_to`: the category it is filed in, or `None`) or a
    /// reply (`reply_to`: the post or reply it answers)
    Post {
        title: String,
        text: String,
        reply_to: Option<MessageId>,
        is_reply: bool,
    },
    Category {
        name: String,
        description: Option<String>,
        icon: Option<String>,
        color: String,
        parent: Option<MessageId>,
    },
    Edit {
        target: MessageId,
        title: String,
        text: String,
    },
    CategoryEdit {
        target: MessageId,
        edit: CategoryEditPayload,
    },
    Delete {
        target: MessageId,
    },
    Reaction {
        target: MessageId,
        emoji: String,
        remove: bool,
    },
    /// A FreeTalk record in the room (phase 3: a report, a thread author's
    /// moderation; phase 4: a poll, a vote, a poll's edit or close), about
    /// `about` (`None`: a poll at the board root)
    Record {
        label: &'static str,
        content_type: u32,
        data: Vec<u8>,
        about: Option<MessageId>,
    },
    /// Records written to the board index (category edits)
    IndexWrite {
        /// `IndexSync::refused` when the write was queued
        refused_before: u32,
    },
}

impl ForumAction {
    pub fn label(&self) -> &'static str {
        match self {
            ForumAction::Post { is_reply: true, .. } => "reply",
            ForumAction::Post { .. } => "post",
            ForumAction::Category { .. } => "new category",
            ForumAction::Edit { .. } => "edit",
            ForumAction::CategoryEdit { .. } => "category edit",
            ForumAction::Delete { .. } => "delete",
            ForumAction::Reaction { remove: true, .. } => "reaction removal",
            ForumAction::Reaction { .. } => "reaction",
            ForumAction::Record { label, .. } => label,
            ForumAction::IndexWrite { .. } => "board index write",
        }
    }

    /// The message it is about, for a link (not for a new post).
    pub fn target(&self) -> Option<&MessageId> {
        match self {
            ForumAction::Edit { target, .. }
            | ForumAction::CategoryEdit { target, .. }
            | ForumAction::Delete { target }
            | ForumAction::Reaction { target, .. } => Some(target),
            ForumAction::Record { about, .. } => about.as_ref(),
            ForumAction::Post { reply_to, .. } => reply_to.as_ref(),
            _ => None,
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub enum Outcome {
    /// Being signed
    Signing,
    /// On the board on this device; waiting for the node to confirm it
    Sent,
    /// The node holds it
    Confirmed,
    /// Kept on this device only: a local board, or a build without a node
    Local,
    Failed(String),
}

impl Outcome {
    pub fn value(&self) -> &'static str {
        match self {
            Outcome::Signing => "signing",
            Outcome::Sent => "sent",
            Outcome::Confirmed => "confirmed",
            Outcome::Local => "local",
            Outcome::Failed(_) => "failed",
        }
    }

    pub fn is_final(&self) -> bool {
        matches!(self, Outcome::Confirmed | Outcome::Local)
    }

    pub fn text(&self) -> String {
        match self {
            Outcome::Signing => "Signing…".into(),
            Outcome::Sent => "Pending: waiting for the node".into(),
            Outcome::Confirmed => "Confirmed by the node".into(),
            Outcome::Local => "Kept on this device only".into(),
            Outcome::Failed(reason) => format!("Not sent: {reason}"),
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Record {
    pub id: u64,
    pub board: VerifyingKey,
    pub action: ForumAction,
    /// The outbox entry, while it exists
    pub outbox: Option<u64>,
    pub author: Option<MemberId>,
    /// The messages' signed times (author + time finds them once committed)
    pub times: Vec<SignedTime>,
    /// The messages, once on the board
    pub messages: Vec<MessageId>,
    pub outcome: Outcome,
    pub updated_ms: i64,
    /// Example data: shown as it is, never reconciled
    pub example: bool,
}

/// The records, newest first. Written only from `defer`.
pub static FEEDBACK: GlobalSignal<Vec<Record>> = Global::new(|| SEEDED.with(|s| s.take()));

/// Bumped when the node confirmed something, so the reconciler runs.
pub static CONFIRM_TICK: GlobalSignal<u64> = Global::new(|| 0);

thread_local! {
    /// Example records seeded before `FEEDBACK` was first read.
    static SEEDED: RefCell<Vec<Record>> = const { RefCell::new(Vec::new()) };
    /// Ids awaiting the node, per board: what the observers look for.
    static AWAITED: RefCell<HashMap<VerifyingKey, HashSet<MessageId>>> = RefCell::new(HashMap::new());
    /// Awaited ids the node has shown, per board.
    static CONFIRMED: RefCell<HashMap<VerifyingKey, HashSet<MessageId>>> = RefCell::new(HashMap::new());
    static NEXT_ID: std::cell::Cell<u64> = const { std::cell::Cell::new(1) };
}

fn next_id() -> u64 {
    NEXT_ID.with(|n| {
        let id = n.get();
        n.set(id + 1);
        id
    })
}

/// Whether actions on `board` never reach a node.
fn local_only(board: &VerifyingKey) -> bool {
    cfg!(feature = "no-sync")
        || crate::local_only::is_local_only(board)
        || crate::board_index::local_index(board).is_some()
}

fn push(list: &mut Vec<Record>, r: Record) {
    list.retain(|x| x.id != r.id);
    list.insert(0, r);
    // Drop the oldest finished records first, never one still in flight.
    while list.len() > MAX_RECORDS {
        match list.iter().rposition(|r| r.outcome.is_final()) {
            Some(i) => {
                list.remove(i);
            }
            None => {
                list.pop();
            }
        }
    }
}

/// Record an action just queued in River's outbox as entry `outbox`. From
/// `defer` (forum::submit).
pub fn track_now(
    board: VerifyingKey,
    action: ForumAction,
    outbox: u64,
    author: MemberId,
    times: Vec<SignedTime>,
    replaces: Option<u64>,
) {
    let r = Record {
        id: replaces.unwrap_or_else(next_id),
        board,
        action,
        outbox: Some(outbox),
        author: Some(author),
        times,
        messages: Vec::new(),
        outcome: Outcome::Signing,
        updated_ms: super::store::now_ms(),
        example: false,
    };
    FEEDBACK.with_mut(|l| push(l, r));
}

/// Record a board index write (a category edit queued for the index).
pub fn track_index_write(board: VerifyingKey) {
    crate::util::defer(move || {
        let refused_before = crate::board_index::INDEX_SYNC
            .peek()
            .get(&board)
            .map(|s| s.refused)
            .unwrap_or(0);
        let outcome = if local_only(&board) {
            Outcome::Local
        } else {
            Outcome::Sent
        };
        let r = Record {
            id: next_id(),
            board,
            action: ForumAction::IndexWrite { refused_before },
            outbox: None,
            author: None,
            times: Vec::new(),
            messages: Vec::new(),
            outcome,
            updated_ms: super::store::now_ms(),
            example: false,
        };
        FEEDBACK.with_mut(|l| push(l, r));
    });
}

/// Seed example records (example data, sample board).
pub fn seed(records: Vec<(VerifyingKey, ForumAction, Vec<MessageId>, Outcome)>) {
    let made: Vec<Record> = records
        .into_iter()
        .map(|(board, action, messages, outcome)| Record {
            id: next_id(),
            board,
            action,
            outbox: None,
            author: None,
            times: Vec::new(),
            messages,
            outcome,
            updated_ms: super::store::now_ms(),
            example: true,
        })
        .collect();
    SEEDED.with(|s| s.borrow_mut().extend(made));
}

/// Move seeded records into `FEEDBACK` (from `defer`, once it may have
/// been read already).
pub fn flush_seeded_now() {
    let seeded = SEEDED.with(|s| s.take());
    if !seeded.is_empty() {
        FEEDBACK.with_mut(|l| {
            for r in seeded.into_iter().rev() {
                push(l, r);
            }
        });
    }
}

/// What the outbox says about a record's entry.
#[derive(Clone, PartialEq, Debug)]
pub struct EntryView {
    pub failed: Option<String>,
    pub times: Vec<SignedTime>,
}

/// One reconciliation step for `r`, given its outbox entry (`None`: gone),
/// a lookup of the board's messages by author and time, whether the node
/// confirmed ids, and the board's index status. `None`: unchanged.
pub fn step(
    r: &Record,
    entry: Option<EntryView>,
    held: &dyn Fn(MemberId, SignedTime) -> Option<MessageId>,
    node_holds: &dyn Fn(&MessageId) -> bool,
    index: Option<crate::board_index::IndexSync>,
    local: bool,
) -> Option<Outcome> {
    if r.example {
        return None;
    }
    let next = match (&r.action, &r.outcome) {
        (ForumAction::IndexWrite { refused_before }, Outcome::Sent | Outcome::Failed(_)) => {
            let s = index?;
            if s.refused > *refused_before {
                Outcome::Failed("you may not edit this category in the board index".into())
            } else if s.writer_stopped {
                Outcome::Failed("this device stopped writing the board index".into())
            } else if s.answered && s.unconfirmed == 0 {
                Outcome::Confirmed
            } else if s.push_failures >= INDEX_FAILURES {
                Outcome::Failed("the node has not confirmed the board index write".into())
            } else {
                Outcome::Sent
            }
        }
        (ForumAction::IndexWrite { .. }, _) => return None,
        (_, Outcome::Confirmed | Outcome::Local) => return None,
        (_, Outcome::Sent) => {
            if !r.messages.is_empty() && r.messages.iter().all(node_holds) {
                Outcome::Confirmed
            } else {
                return None;
            }
        }
        (_, Outcome::Signing | Outcome::Failed(_)) => match entry {
            Some(e) => match e.failed {
                Some(reason) => Outcome::Failed(reason),
                None => Outcome::Signing,
            },
            None if r.outbox.is_none() => return None, // failed, nothing to retry in the outbox
            None => {
                let author = r.author?;
                let found: Vec<MessageId> =
                    r.times.iter().filter_map(|t| held(author, *t)).collect();
                if !found.is_empty() && found.len() == r.times.len() {
                    if local {
                        Outcome::Local
                    } else if found.iter().all(node_holds) {
                        Outcome::Confirmed
                    } else {
                        Outcome::Sent
                    }
                } else {
                    Outcome::Failed("the board did not take it".into())
                }
            }
        },
    };
    (next != r.outcome).then_some(next)
}

/// Bring every record up to date with the outbox, the boards and the node.
/// Run from the reconciler effect in [`FeedbackHost`].
fn reconcile() -> Vec<(
    u64,
    Outcome,
    Option<Vec<SignedTime>>,
    Option<Vec<MessageId>>,
)> {
    let records = FEEDBACK.peek().clone();
    if records.iter().all(|r| r.outcome.is_final() || r.example) {
        return Vec::new();
    }
    let (Ok(outbox), Ok(rooms), Ok(index)) = (
        OUTBOX.try_read(),
        crate::components::app::ROOMS.try_read(),
        crate::board_index::INDEX_SYNC.try_read(),
    ) else {
        crate::util::signal_guard::schedule_nudge();
        return Vec::new();
    };
    let mut changes = Vec::new();
    for r in records
        .iter()
        .filter(|r| !r.outcome.is_final() && !r.example)
    {
        let entry = r
            .outbox
            .and_then(|id| outbox.entry(&r.board, id))
            .map(|e| EntryView {
                failed: match &e.state {
                    PendingState::Failed(reason) => Some(reason.clone()),
                    PendingState::Signing => None,
                },
                times: e.messages.iter().map(|m| m.message.time).collect(),
            });
        let new_times = entry
            .as_ref()
            .filter(|e| e.times != r.times)
            .map(|e| e.times.clone());
        let messages = rooms
            .map
            .get(&r.board)
            .map(|room| &room.room_state.recent_messages.messages);
        let held = |author: MemberId, t: SignedTime| {
            messages?
                .iter()
                .find(|m| m.message.author == author && m.message.time == t)
                .map(|m| m.id())
        };
        let confirmed = CONFIRMED.with(|c| c.borrow().get(&r.board).cloned().unwrap_or_default());
        let node_holds = |id: &MessageId| confirmed.contains(id);
        let mut probe = r.clone();
        if let Some(t) = &new_times {
            probe.times = t.clone();
        }
        let outcome = step(
            &probe,
            entry,
            &held,
            &node_holds,
            index.get(&r.board).copied(),
            local_only(&r.board),
        );
        let found = (r.messages.is_empty())
            .then(|| {
                let author = r.author?;
                let ids: Vec<MessageId> = probe
                    .times
                    .iter()
                    .filter_map(|t| held(author, *t))
                    .collect();
                (!ids.is_empty() && ids.len() == probe.times.len()).then_some(ids)
            })
            .flatten();
        if outcome.is_some() || new_times.is_some() || found.is_some() {
            changes.push((
                r.id,
                outcome.unwrap_or_else(|| r.outcome.clone()),
                new_times,
                found,
            ));
        }
    }
    changes
}

fn apply_changes(
    changes: Vec<(
        u64,
        Outcome,
        Option<Vec<SignedTime>>,
        Option<Vec<MessageId>>,
    )>,
) {
    let mut failed = Vec::new();
    FEEDBACK.with_mut(|list| {
        for (id, outcome, times, messages) in changes {
            let Some(r) = list.iter_mut().find(|r| r.id == id) else {
                continue;
            };
            if let Some(t) = times {
                r.times = t;
            }
            if let Some(m) = messages {
                r.messages = m;
            }
            if r.outcome != outcome {
                if matches!(outcome, Outcome::Failed(_)) && !matches!(r.outcome, Outcome::Failed(_))
                {
                    failed.push((r.id, r.action.label()));
                }
                // Done with the outbox: a failed action is gone from it.
                if outcome != Outcome::Signing && !matches!(outcome, Outcome::Failed(_)) {
                    r.outbox = None;
                }
                r.outcome = outcome;
                r.updated_ms = super::store::now_ms();
            }
        }
        // What the observers look for: ids still waiting for the node.
        AWAITED.with(|a| {
            let mut a = a.borrow_mut();
            a.clear();
            for r in list.iter().filter(|r| r.outcome == Outcome::Sent) {
                a.entry(r.board)
                    .or_default()
                    .extend(r.messages.iter().cloned());
            }
        });
    });
    for (id, label) in failed {
        crate::components::toast::show_toast(
            format!("Your {label} could not be sent"),
            Some(crate::components::toast::ToastAction::new(
                "Retry",
                move || retry(id),
            )),
        );
    }
}

/// Note ids the node showed for `board`: the awaited ones become confirmed.
fn note_held(board: VerifyingKey, ids: impl Iterator<Item = MessageId>) {
    let awaited = AWAITED.with(|a| a.borrow().get(&board).cloned());
    let Some(awaited) = awaited.filter(|a| !a.is_empty()) else {
        return;
    };
    let hits: Vec<MessageId> = ids.filter(|id| awaited.contains(id)).collect();
    if hits.is_empty() {
        return;
    }
    CONFIRMED.with(|c| c.borrow_mut().entry(board).or_default().extend(hits));
    crate::util::defer(|| *CONFIRM_TICK.write() += 1);
}

/// The board whose room contract `id` is, if this client awaits anything
/// on it (so nothing is decoded otherwise).
fn awaiting_board(id: &freenet_stdlib::prelude::ContractInstanceId) -> Option<VerifyingKey> {
    let board = crate::components::app::sync_info::SYNC_INFO
        .try_read()
        .ok()?
        .get_owner_vk_for_instance_id(id)?;
    AWAITED
        .with(|a| a.borrow().get(&board).is_some_and(|s| !s.is_empty()))
        .then_some(board)
}

/// River's `UpdateResponse` handler: the summary the node returned.
pub fn observe_summary(id: &freenet_stdlib::prelude::ContractInstanceId, summary: &[u8]) {
    let Some(board) = awaiting_board(id) else {
        return;
    };
    if let Ok(s) =
        ciborium::de::from_reader::<river_core::room_state::ChatRoomStateV1Summary, _>(summary)
    {
        note_held(board, s.recent_messages.message_ids.into_iter());
    }
}

/// River's GET response handler: a room state the network returned.
pub fn observe_state(id: &freenet_stdlib::prelude::ContractInstanceId, state: &[u8]) {
    let Some(board) = awaiting_board(id) else {
        return;
    };
    if let Ok(s) = ciborium::de::from_reader::<river_core::ChatRoomStateV1, _>(state) {
        note_held(board, s.recent_messages.messages.iter().map(|m| m.id()));
    }
}

/// River's update-notification handler: a state or delta from the network.
pub fn observe_update(
    id: &freenet_stdlib::prelude::ContractInstanceId,
    update: &freenet_stdlib::prelude::UpdateData,
) {
    use freenet_stdlib::prelude::UpdateData;
    match update {
        UpdateData::State(s) | UpdateData::StateAndDelta { state: s, .. } => {
            observe_state(id, s.as_ref())
        }
        UpdateData::Delta(d) => {
            let Some(board) = awaiting_board(id) else {
                return;
            };
            if let Ok(delta) = ciborium::de::from_reader::<
                river_core::room_state::ChatRoomStateV1Delta,
                _,
            >(d.as_ref())
            {
                if let Some(msgs) = delta.recent_messages {
                    note_held(board, msgs.iter().map(|m| m.id()));
                }
            }
        }
        _ => {}
    }
}

/// Retry record `id`: sign its outbox entry again, push the board index
/// again, or perform the action again.
pub fn retry(id: u64) {
    crate::util::defer(move || {
        let Some(r) = FEEDBACK.peek().iter().find(|r| r.id == id).cloned() else {
            return;
        };
        if let ForumAction::IndexWrite { .. } = r.action {
            crate::board_index::sync::push_now(&r.board);
            FEEDBACK.with_mut(|l| {
                if let Some(x) = l.iter_mut().find(|x| x.id == id) {
                    x.outcome = Outcome::Sent;
                }
            });
            return;
        }
        let in_outbox = r
            .outbox
            .is_some_and(|o| OUTBOX.peek().entry(&r.board, o).is_some());
        if in_outbox {
            crate::components::conversation::outbox_commit::retry(
                r.board,
                r.outbox.unwrap_or_default(),
            );
            return;
        }
        if let Err(e) = super::perform(r.board, r.action.clone(), Some(id)) {
            crate::components::toast::show_toast(format!("Retry failed: {e}"), None);
        }
    });
}

/// Forget record `id` (a failed post is discarded from the outbox too).
pub fn dismiss(id: u64) {
    crate::util::defer(move || {
        let r = FEEDBACK.peek().iter().find(|r| r.id == id).cloned();
        if let Some(Record {
            board,
            outbox: Some(o),
            outcome: Outcome::Failed(_),
            ..
        }) = r
        {
            crate::components::conversation::outbox_commit::discard(board, o);
        }
        FEEDBACK.with_mut(|l| l.retain(|r| r.id != id));
    });
}

/// The records for a render (fallible: a busy signal reads as none).
pub fn records_snapshot() -> Vec<Record> {
    crate::util::signal_guard::anchor();
    match FEEDBACK.try_read() {
        Ok(r) => r.clone(),
        Err(_) => {
            crate::util::signal_guard::schedule_nudge();
            Vec::new()
        }
    }
}

/// What a post or reply on the board shows about its own action: the
/// outcome of the newest record that produced or targets it.
pub fn outcome_of(records: &[Record], board: &VerifyingKey, id: &MessageId) -> Option<Outcome> {
    records
        .iter()
        .filter(|r| &r.board == board)
        .find(|r| {
            r.messages.contains(id)
                && matches!(
                    r.action,
                    ForumAction::Post { .. } | ForumAction::Edit { .. }
                )
                || matches!(&r.action, ForumAction::Edit { target, .. } if target == id)
        })
        .map(|r| r.outcome.clone())
}

/// Posts and replies not on the board yet (signing, or failed before they
/// got there), filed under one of `targets` (a category, a post or reply,
/// or `None` for the board root), oldest first.
pub fn unsent_posts(
    records: &[Record],
    board: &VerifyingKey,
    targets: &[Option<MessageId>],
) -> Vec<Record> {
    let mut v: Vec<Record> = records
        .iter()
        .filter(|r| &r.board == board && r.messages.is_empty())
        .filter(|r| matches!(r.outcome, Outcome::Signing | Outcome::Failed(_)))
        .filter(|r| matches!(&r.action, ForumAction::Post { reply_to, .. } if targets.contains(reply_to)))
        .cloned()
        .collect();
    v.reverse();
    v
}

/// Mounted once (forum layout): runs the reconciler on every outbox, board,
/// index or confirmation change.
#[component]
pub fn FeedbackHost() -> Element {
    use_effect(move || {
        crate::util::signal_guard::anchor();
        // Subscriptions: what can move a record on.
        if CONFIRM_TICK.try_read().is_err() {
            crate::util::signal_guard::schedule_nudge();
        }
        if FEEDBACK.try_read().is_err() {
            crate::util::signal_guard::schedule_nudge();
        }
        // Example records seeded after FEEDBACK was first read.
        if SEEDED.with(|s| !s.borrow().is_empty()) {
            crate::util::defer(flush_seeded_now);
        }
        let changes = reconcile();
        if !changes.is_empty() {
            crate::util::defer(move || apply_changes(changes));
        }
    });
    rsx! {}
}

/// The board's sync state, as the chip says it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ChipState {
    Local,
    Offline,
    Syncing,
    Synced,
    Error,
}

impl ChipState {
    fn value(self) -> &'static str {
        match self {
            ChipState::Local => "local",
            ChipState::Offline => "offline",
            ChipState::Syncing => "syncing",
            ChipState::Synced => "synced",
            ChipState::Error => "error",
        }
    }
}

/// The chip's state from the connection, the room's and the index's sync
/// status, and the board's records.
pub fn chip_state(
    local: bool,
    connected: bool,
    room: Option<&RoomSyncStatus>,
    index: Option<crate::board_index::IndexSync>,
    records: &[Record],
) -> ChipState {
    if local {
        return ChipState::Local;
    }
    if records
        .iter()
        .any(|r| matches!(r.outcome, Outcome::Failed(_)) && !r.example)
        || matches!(room, Some(RoomSyncStatus::Error(_)))
    {
        return ChipState::Error;
    }
    if !connected {
        return ChipState::Offline;
    }
    let pending = records
        .iter()
        .any(|r| matches!(r.outcome, Outcome::Signing | Outcome::Sent) && !r.example);
    let index_pending = index.is_some_and(|s| !s.answered || s.unconfirmed > 0);
    if pending || index_pending || !matches!(room, Some(RoomSyncStatus::Subscribed)) {
        ChipState::Syncing
    } else {
        ChipState::Synced
    }
}

fn room_status_text(room: Option<&RoomSyncStatus>, local: bool) -> String {
    if local {
        return "Local only: never sent to the network".into();
    }
    match room {
        Some(RoomSyncStatus::Subscribed) => "Subscribed: live updates from the node".into(),
        Some(RoomSyncStatus::Subscribing) => "Subscribing…".into(),
        Some(RoomSyncStatus::Disconnected) | None => "Not connected".into(),
        Some(RoomSyncStatus::Error(e)) => format!("Error: {}", e.summary),
    }
}

fn index_status_text(index: Option<crate::board_index::IndexSync>, local: bool) -> String {
    if local {
        return "Local only: never sent to the network".into();
    }
    let Some(s) = index else {
        return "Not asked yet".into();
    };
    if !s.answered {
        return "Asking the node…".into();
    }
    let base = match (s.on_network, s.subscribed) {
        (Some(false), _) => "Not on the network yet".to_string(),
        (_, true) => "Subscribed".to_string(),
        _ => "Found, subscribing…".to_string(),
    };
    if s.unconfirmed > 0 {
        format!("{base}; {} record(s) waiting for the node", s.unconfirmed)
    } else {
        base
    }
}

/// The board sync chip and its panel: the board's and its index's sync
/// state, and the recent actions on the board with their outcomes.
#[component]
pub fn SyncChip(owner_vk: VerifyingKey) -> Element {
    let mut open = use_signal(|| false);
    crate::util::signal_guard::anchor();
    let connected = match crate::components::app::SYNC_STATUS.try_read() {
        Ok(s) => matches!(*s, SynchronizerStatus::Connected),
        Err(_) => {
            crate::util::signal_guard::schedule_nudge();
            false
        }
    };
    let room = match crate::components::app::sync_info::SYNC_INFO.try_read() {
        Ok(s) => s.get_sync_status(&owner_vk).cloned(),
        Err(_) => {
            crate::util::signal_guard::schedule_nudge();
            None
        }
    };
    let index = match crate::board_index::INDEX_SYNC.try_read() {
        Ok(s) => s.get(&owner_vk).copied(),
        Err(_) => {
            crate::util::signal_guard::schedule_nudge();
            None
        }
    };
    let records: Vec<Record> = records_snapshot()
        .into_iter()
        .filter(|r| r.board == owner_vk)
        .collect();
    let local = local_only(&owner_vk);
    let state = chip_state(local, connected, room.as_ref(), index, &records);
    let in_flight = records
        .iter()
        .filter(|r| matches!(r.outcome, Outcome::Signing | Outcome::Sent) && !r.example)
        .count();
    let failed = records
        .iter()
        .filter(|r| matches!(r.outcome, Outcome::Failed(_)) && !r.example)
        .count();
    let (dot, label) = match state {
        ChipState::Local => ("bg-amber-500", "Local".to_string()),
        ChipState::Offline => ("bg-gray-400", "Offline".to_string()),
        ChipState::Syncing if in_flight > 0 => ("bg-yellow-400", format!("Syncing {in_flight}…")),
        ChipState::Syncing => ("bg-yellow-400", "Syncing…".to_string()),
        ChipState::Synced => ("bg-green-500", "Synced".to_string()),
        ChipState::Error if failed > 0 => ("bg-red-500", format!("{failed} failed")),
        ChipState::Error => ("bg-red-500", "Sync error".to_string()),
    };
    let board_id = bs58::encode(owner_vk.as_bytes()).into_string();
    rsx! {
        div { class: "relative",
            button {
                "data-testid": "board-sync-chip",
                "data-state": "{state.value()}",
                class: "flex items-center gap-1.5 px-2 py-0 leading-4 hover:bg-surface-hover text-text-muted hover:text-text text-xs rounded whitespace-nowrap",
                title: "{label}: board sync and your recent actions",
                "aria-expanded": if open() { "true" } else { "false" },
                onclick: move |_| open.set(!open()),
                span { class: "w-2 h-2 rounded-full {dot}" }
                span { "data-testid": "board-sync-chip-label", "{label}" }
            }
            if open() {
                div { class: "fixed inset-0 z-10", onclick: move |_| open.set(false) }
                div {
                    "data-testid": "board-sync-panel",
                    class: "absolute left-0 bottom-full mb-2 bg-panel shadow-lg rounded-xl z-20 w-80 max-w-[90vw] max-h-[70vh] overflow-y-auto p-3 space-y-3 text-sm",
                    div { class: "space-y-1",
                        p { class: "font-semibold text-text", "Board" }
                        p { class: "text-text-muted", "data-testid": "board-sync-room", "{room_status_text(room.as_ref(), local)}" }
                        p { class: "font-semibold text-text", "Board index" }
                        p { class: "text-text-muted", "data-testid": "board-sync-index", "{index_status_text(index, local)}" }
                    }
                    div { class: "space-y-2",
                        p { class: "font-semibold text-text", "Your recent actions" }
                        if records.is_empty() {
                            p { class: "text-text-muted", "data-testid": "feedback-empty", "Nothing yet." }
                        }
                        ul { class: "space-y-2", "data-testid": "feedback-list",
                            for r in records {
                                FeedbackRow { key: "{r.id}", record: r.clone(), board_id: board_id.clone() }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn FeedbackRow(record: Record, board_id: String) -> Element {
    let r = record;
    let id = r.id;
    let failed = matches!(r.outcome, Outcome::Failed(_));
    let when = crate::util::format_utc_as_local_time(r.updated_ms);
    let label = {
        let mut l = r.action.label().to_string();
        if let Some(first) = l.get_mut(0..1) {
            first.make_ascii_uppercase();
        }
        l
    };
    let _ = &board_id;
    rsx! {
        li {
            "data-testid": "feedback-item-{id}",
            "data-outcome": "{r.outcome.value()}",
            "data-action": "{r.action.label()}",
            class: "border border-border rounded-lg px-2 py-1.5",
            div { class: "flex items-center justify-between gap-2",
                span { class: "font-medium text-text", "{label}" }
                span { class: "text-xs text-text-muted", "{when}" }
            }
            p {
                "data-testid": "feedback-outcome",
                class: if failed { "text-xs text-red-500" } else { "text-xs text-text-muted" },
                "{r.outcome.text()}"
            }
            div { class: "flex gap-2 mt-1",
                if failed {
                    button {
                        "data-testid": "feedback-retry",
                        class: "text-xs font-semibold text-accent hover:underline",
                        onclick: move |_| retry(id),
                        "Retry"
                    }
                }
                button {
                    "data-testid": "feedback-dismiss",
                    class: "text-xs text-text-muted hover:underline",
                    onclick: move |_| dismiss(id),
                    if failed { "Discard" } else { "Dismiss" }
                }
            }
        }
    }
}

/// A post's or reply's own badge: pending until the node confirms it, local
/// on a board that never syncs, failed with Retry.
#[component]
pub fn OutcomeBadge(outcome: Outcome, record: Option<u64>) -> Element {
    let (class, text) = match &outcome {
        Outcome::Signing => ("text-xs text-text-muted", "Signing…".to_string()),
        Outcome::Sent => ("text-xs text-amber-600", "⏳ Pending".to_string()),
        Outcome::Local => ("text-xs text-amber-600", "This device only".to_string()),
        Outcome::Failed(_) => ("text-xs text-red-500", "Not sent".to_string()),
        Outcome::Confirmed => ("text-xs text-green-600", "✓ Confirmed".to_string()),
    };
    rsx! {
        span {
            "data-testid": "forum-outcome-badge",
            "data-outcome": "{outcome.value()}",
            class: class,
            title: "{outcome.text()}",
            "{text}"
        }
        if let (Outcome::Failed(_), Some(id)) = (&outcome, record) {
            button {
                "data-testid": "forum-outcome-retry",
                class: "text-xs font-semibold text-accent hover:underline",
                onclick: move |e| {
                    e.stop_propagation();
                    retry(id);
                },
                "Retry"
            }
        }
    }
}

/// Posts and replies being sent (or failed before reaching the board),
/// shown where they will land.
#[component]
pub fn UnsentPosts(owner_vk: VerifyingKey, targets: Vec<Option<MessageId>>) -> Element {
    let records = unsent_posts(&records_snapshot(), &owner_vk, &targets);
    if records.is_empty() {
        return rsx! {};
    }
    rsx! {
        div { class: "space-y-3 mb-4", "data-testid": "forum-unsent-posts",
            for r in records {
                {
                    let (title, text) = match &r.action {
                        ForumAction::Post { title, text, .. } => (title.clone(), text.clone()),
                        _ => (String::new(), String::new()),
                    };
                    let failed = matches!(r.outcome, Outcome::Failed(_));
                    let id = r.id;
                    rsx! {
                        div {
                            key: "{id}",
                            "data-testid": "forum-unsent-post",
                            "data-outcome": "{r.outcome.value()}",
                            class: if failed { "rounded-xl border border-red-400 bg-panel p-4 opacity-90" } else { "rounded-xl border border-dashed border-border bg-panel p-4 opacity-80" },
                            div { class: "flex items-center gap-2 mb-1",
                                OutcomeBadge { outcome: r.outcome.clone(), record: Some(id) }
                                if failed {
                                    button {
                                        "data-testid": "forum-unsent-discard",
                                        class: "text-xs text-text-muted hover:underline",
                                        onclick: move |_| dismiss(id),
                                        "Discard"
                                    }
                                }
                            }
                            if !title.is_empty() {
                                p { class: "font-semibold text-text", "{title}" }
                            }
                            p { class: "text-sm text-text-muted whitespace-pre-wrap", "{super::search::snippet(&text, 300)}" }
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

    fn vk() -> VerifyingKey {
        ed25519_dalek::SigningKey::from_bytes(&[3; 32]).verifying_key()
    }
    fn mid(h: i64) -> MessageId {
        MessageId(freenet_scaffold::util::FastHash(h))
    }
    fn t(ms: u64) -> SignedTime {
        crate::forum_fixture::signed_time(ms)
    }
    fn post() -> Record {
        Record {
            id: 1,
            board: vk(),
            action: ForumAction::Post {
                title: "T".into(),
                text: "x".into(),
                reply_to: None,
                is_reply: false,
            },
            outbox: Some(7),
            author: Some(MemberId(freenet_scaffold::util::FastHash(9))),
            times: vec![t(1000)],
            messages: Vec::new(),
            outcome: Outcome::Signing,
            updated_ms: 0,
            example: false,
        }
    }
    fn none(_: MemberId, _: SignedTime) -> Option<MessageId> {
        None
    }
    fn found(_: MemberId, _: SignedTime) -> Option<MessageId> {
        Some(mid(5))
    }
    fn nobody(_: &MessageId) -> bool {
        false
    }
    fn everybody(_: &MessageId) -> bool {
        true
    }

    #[test]
    fn a_post_goes_from_signing_to_sent_to_confirmed() {
        let mut r = post();
        let signing = Some(EntryView {
            failed: None,
            times: r.times.clone(),
        });
        assert_eq!(
            step(&r, signing, &none, &nobody, None, false),
            None,
            "still signing"
        );
        let next = step(&r, None, &found, &nobody, None, false);
        assert_eq!(
            next,
            Some(Outcome::Sent),
            "committed, the node has not answered"
        );
        r.outcome = Outcome::Sent;
        r.messages = vec![mid(5)];
        assert_eq!(step(&r, None, &found, &nobody, None, false), None);
        assert_eq!(
            step(&r, None, &found, &everybody, None, false),
            Some(Outcome::Confirmed)
        );
    }

    #[test]
    fn a_failed_entry_fails_and_its_retry_signs_again() {
        let mut r = post();
        let failed = Some(EntryView {
            failed: Some("delegate gone".into()),
            times: r.times.clone(),
        });
        assert_eq!(
            step(&r, failed, &none, &nobody, None, false),
            Some(Outcome::Failed("delegate gone".into()))
        );
        r.outcome = Outcome::Failed("delegate gone".into());
        let retried = Some(EntryView {
            failed: None,
            times: vec![t(2000)],
        });
        assert_eq!(
            step(&r, retried, &none, &nobody, None, false),
            Some(Outcome::Signing)
        );
        // An entry gone without its message reaching the board failed.
        r.outcome = Outcome::Signing;
        assert!(matches!(
            step(&r, None, &none, &nobody, None, false),
            Some(Outcome::Failed(_))
        ));
    }

    #[test]
    fn local_boards_and_examples_never_wait_for_a_node() {
        let r = post();
        assert_eq!(
            step(&r, None, &found, &nobody, None, true),
            Some(Outcome::Local)
        );
        let mut ex = post();
        ex.example = true;
        assert_eq!(step(&ex, None, &found, &everybody, None, false), None);
    }

    #[test]
    fn index_writes_follow_the_index_sync_status() {
        use crate::board_index::IndexSync;
        let mut r = post();
        r.action = ForumAction::IndexWrite { refused_before: 0 };
        r.outcome = Outcome::Sent;
        let s = |unconfirmed, push_failures, refused| IndexSync {
            answered: true,
            on_network: Some(true),
            subscribed: true,
            unconfirmed,
            push_failures,
            refused,
            writer_stopped: false,
        };
        assert_eq!(
            step(&r, None, &none, &nobody, Some(s(1, 0, 0)), false),
            None
        );
        assert_eq!(
            step(&r, None, &none, &nobody, Some(s(0, 0, 0)), false),
            Some(Outcome::Confirmed)
        );
        assert!(matches!(
            step(
                &r,
                None,
                &none,
                &nobody,
                Some(s(1, INDEX_FAILURES, 0)),
                false
            ),
            Some(Outcome::Failed(_))
        ));
        assert!(matches!(
            step(&r, None, &none, &nobody, Some(s(0, 0, 1)), false),
            Some(Outcome::Failed(_))
        ));
    }

    #[test]
    fn the_chip_says_local_offline_syncing_synced_or_error() {
        let sub = RoomSyncStatus::Subscribed;
        assert_eq!(chip_state(true, false, None, None, &[]), ChipState::Local);
        assert_eq!(
            chip_state(false, false, Some(&sub), None, &[]),
            ChipState::Offline
        );
        assert_eq!(
            chip_state(false, true, Some(&sub), None, &[]),
            ChipState::Synced
        );
        let mut r = post();
        r.outcome = Outcome::Sent;
        assert_eq!(
            chip_state(false, true, Some(&sub), None, std::slice::from_ref(&r)),
            ChipState::Syncing
        );
        r.outcome = Outcome::Failed("x".into());
        assert_eq!(
            chip_state(false, true, Some(&sub), None, &[r]),
            ChipState::Error
        );
        assert_eq!(
            chip_state(false, true, Some(&RoomSyncStatus::Subscribing), None, &[]),
            ChipState::Syncing
        );
    }

    #[test]
    fn records_are_bounded_keeping_those_in_flight() {
        let mut list = Vec::new();
        for i in 0..(MAX_RECORDS as u64 + 10) {
            let mut r = post();
            r.id = i;
            r.outcome = if i == 0 {
                Outcome::Sent
            } else {
                Outcome::Confirmed
            };
            push(&mut list, r);
        }
        assert_eq!(list.len(), MAX_RECORDS);
        assert!(list.iter().any(|r| r.id == 0), "the in-flight record stays");
    }

    #[test]
    fn unsent_posts_are_listed_where_they_will_land() {
        let mut r = post();
        r.action = ForumAction::Post {
            title: String::new(),
            text: "x".into(),
            reply_to: Some(mid(4)),
            is_reply: true,
        };
        let list = vec![r];
        assert_eq!(unsent_posts(&list, &vk(), &[Some(mid(4))]).len(), 1);
        assert!(unsent_posts(&list, &vk(), &[None]).is_empty());
    }
}
