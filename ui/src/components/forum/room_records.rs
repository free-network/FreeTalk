//! FreeTalk's member-written records in the room (phase 3): reports and
//! topic-author moderation. They are River messages of content types River
//! does not know (`DecodedContent::Unknown`), so River's contract keeps them
//! as it keeps any message (signed by a member, under the room's caps, gone
//! with their author's ban or with pruning) and its WASM does not change.
//! River's views skip them ([`is_freetalk_record`], one guard in the
//! conversation and one in notifications).
//!
//! - **Report** ([`CONTENT_TYPE_REPORT`]): what is reported (post, reason
//!   code, text) sealed to the moderators' current key epoch in the board
//!   index (`freetalk_index_core::seal::seal_to`), so only its moderators
//!   read it. On a private board River seals the whole message again under
//!   the room secret.
//! - **Topic moderation** ([`CONTENT_TYPE_TOPIC_MOD`]): a thread's author
//!   opts the thread in, then hides (or unhides) replies in it. Readers
//!   honor only the thread author's own records, and order one author's
//!   records by their claimed time, which affects nobody but that author.
//!
//! - **Polls** (phase 4, `polls.rs`): polls (1003), votes (1004) and the
//!   poll author's edits and closes (1005). Votes and changes are collected
//!   here; polls themselves are posts and replies of the board
//!   (`forum::board_view`).
//!
//! Content types from 1000 on are FreeTalk's, clear of River's future ones
//! (`CONTENT_TYPE_BLOB = 6`, `CONTENT_TYPE_POLL = 7`, ...).

use std::collections::{BTreeMap, BTreeSet, HashMap};

use freetalk_index_core::{Bytes, ReasonCode, RecordId, SealedBox};
use river_core::room_state::member::MemberId;
use river_core::room_state::message::{MessageId, RoomMessageBody};
use serde::{Deserialize, Serialize};

use crate::room_data::RoomData;

/// A report sealed to the moderators ([`ReportContentV1`]).
pub const CONTENT_TYPE_REPORT: u32 = 1001;
/// A thread author's moderation of their thread ([`TopicModContentV1`]).
pub const CONTENT_TYPE_TOPIC_MOD: u32 = 1002;
pub const RECORD_VERSION: u32 = 1;
/// Content types FreeTalk owns.
pub const FREETALK_TYPES: std::ops::Range<u32> = 1000..2000;
/// Bytes of a report's text.
pub const MAX_REPORT_TEXT: usize = 500;

/// Whether River's views should skip this message: a FreeTalk record that is
/// not a post.
pub fn is_freetalk_record(body: &RoomMessageBody) -> bool {
    FREETALK_TYPES.contains(&body.content_type())
}

/// What a report says; sealed inside [`ReportContentV1`].
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct ReportBodyV1 {
    pub target: MessageId,
    pub code: ReasonCode,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
}

/// A report as the room holds it.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct ReportContentV1 {
    /// The moderators' key epoch it is sealed to.
    pub epoch: RecordId,
    /// The sender's ephemeral X25519 key.
    pub ephemeral: Bytes,
    /// The CBOR of a [`ReportBodyV1`].
    pub sealed: SealedBox,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub enum TopicModAction {
    /// The thread's author lets themself hide replies in it (or stops).
    OptIn {
        enabled: bool,
    },
    Hide {
        reply: MessageId,
    },
    Unhide {
        reply: MessageId,
    },
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct TopicModContentV1 {
    pub topic: MessageId,
    pub action: TopicModAction,
}

fn encode<T: Serialize>(v: &T) -> Vec<u8> {
    let mut out = Vec::new();
    ciborium::ser::into_writer(v, &mut out).expect("CBOR encoding into a Vec cannot fail");
    out
}

impl ReportBodyV1 {
    pub fn encode(&self) -> Vec<u8> {
        encode(self)
    }
}

impl ReportContentV1 {
    pub fn encode(&self) -> Vec<u8> {
        encode(self)
    }

    /// Seals `body` to the epoch `epoch` with public key `public`, by `sender`.
    pub fn seal(
        epoch: RecordId,
        public: &[u8; 32],
        sender: &ed25519_dalek::SigningKey,
        body: &ReportBodyV1,
    ) -> Self {
        let (eph, sealed) = freetalk_index_core::seal::seal_to(public, sender, &body.encode());
        ReportContentV1 {
            epoch,
            ephemeral: Bytes(eph.to_vec()),
            sealed,
        }
    }

    /// Opens it with the epoch's key.
    pub fn open(&self, key: &freetalk_index_core::seal::EpochKey) -> Option<ReportBodyV1> {
        let eph: [u8; 32] = self.ephemeral.0.as_slice().try_into().ok()?;
        let plain = freetalk_index_core::seal::open_from(key, &eph, &self.sealed)?;
        ciborium::de::from_reader(plain.as_slice()).ok()
    }
}

impl TopicModContentV1 {
    pub fn encode(&self) -> Vec<u8> {
        encode(self)
    }
}

/// One FreeTalk record in the room.
#[derive(Clone, PartialEq, Debug)]
pub struct RoomRecord<T> {
    pub id: MessageId,
    pub author: MemberId,
    /// The author's claimed time (ms): orders one author's own records only.
    pub time_ms: i64,
    pub content: T,
}

/// The room's FreeTalk records.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct RoomRecords {
    pub reports: Vec<RoomRecord<ReportContentV1>>,
    pub topic_mods: Vec<RoomRecord<TopicModContentV1>>,
    /// Phase 4: votes on polls (`polls.rs`)
    pub votes: Vec<RoomRecord<super::polls::VoteContentV1>>,
    /// Phase 4: poll authors' edits and closes (`polls.rs`)
    pub poll_changes: Vec<RoomRecord<super::polls::PollChangeContentV1>>,
}

/// A message's content type and bytes, opened with the room's secrets when
/// it is private.
pub(crate) fn raw(
    body: &RoomMessageBody,
    secrets: &HashMap<u32, [u8; 32]>,
) -> Option<(u32, Vec<u8>)> {
    match body {
        RoomMessageBody::Public {
            content_type, data, ..
        } => Some((*content_type, data.clone())),
        RoomMessageBody::Private {
            content_type,
            ciphertext,
            nonce,
            secret_version,
            ..
        } => {
            let secret = secrets.get(secret_version)?;
            let plain =
                crate::util::ecies::decrypt_with_symmetric_key(secret, ciphertext, nonce).ok()?;
            Some((*content_type, plain))
        }
    }
}

/// The room's reports, topic moderation, votes and poll changes (deleted
/// ones excluded), in the
/// room's (time, id) order.
pub fn collect(room: &RoomData) -> RoomRecords {
    let mut out = RoomRecords::default();
    for msg in room.room_state.recent_messages.display_messages() {
        let body = &msg.message.content;
        if !is_freetalk_record(body) {
            continue;
        }
        let Some((ty, bytes)) = raw(body, &room.secrets) else {
            continue;
        };
        let (id, author) = (msg.id(), msg.message.author);
        let time_ms = crate::util::utc_datetime(msg.message.time).timestamp_millis();
        match ty {
            CONTENT_TYPE_REPORT => {
                if let Ok(content) = ciborium::de::from_reader(bytes.as_slice()) {
                    out.reports.push(RoomRecord {
                        id,
                        author,
                        time_ms,
                        content,
                    });
                }
            }
            CONTENT_TYPE_TOPIC_MOD => {
                if let Ok(content) = ciborium::de::from_reader(bytes.as_slice()) {
                    out.topic_mods.push(RoomRecord {
                        id,
                        author,
                        time_ms,
                        content,
                    });
                }
            }
            super::polls::CONTENT_TYPE_VOTE => {
                if let Ok(content) = ciborium::de::from_reader(bytes.as_slice()) {
                    out.votes.push(RoomRecord {
                        id,
                        author,
                        time_ms,
                        content,
                    });
                }
            }
            super::polls::CONTENT_TYPE_POLL_CHANGE => {
                if let Ok(content) = ciborium::de::from_reader(bytes.as_slice()) {
                    out.poll_changes.push(RoomRecord {
                        id,
                        author,
                        time_ms,
                        content,
                    });
                }
            }
            _ => {}
        }
    }
    let order = |a: &i64, ai: &MessageId, b: &i64, bi: &MessageId| (a, ai.0 .0).cmp(&(b, bi.0 .0));
    out.reports
        .sort_by(|a, b| order(&a.time_ms, &a.id, &b.time_ms, &b.id));
    out.topic_mods
        .sort_by(|a, b| order(&a.time_ms, &a.id, &b.time_ms, &b.id));
    out.votes
        .sort_by(|a, b| order(&a.time_ms, &a.id, &b.time_ms, &b.id));
    out.poll_changes
        .sort_by(|a, b| order(&a.time_ms, &a.id, &b.time_ms, &b.id));
    out
}

/// What thread authors' records do now.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct AuthorModeration {
    /// Threads whose author opted in.
    pub opted_in: BTreeSet<MessageId>,
    /// Hidden replies, with their thread.
    pub hidden: BTreeMap<MessageId, MessageId>,
}

/// Applies the thread authors' records: `thread_author` names a thread's
/// author (`None`: not a thread this board shows), `thread_of` the thread a
/// reply is in. Only a thread's author's records count; of one author's
/// records on one subject, the latest (claimed time, then id) wins.
pub fn author_moderation(
    records: &[RoomRecord<TopicModContentV1>],
    thread_author: impl Fn(&MessageId) -> Option<MemberId>,
    thread_of: impl Fn(&MessageId) -> Option<MessageId>,
) -> AuthorModeration {
    // (subject) -> (time, id bits, record)
    let mut opt: BTreeMap<MessageId, (i64, i64, bool)> = BTreeMap::new();
    let mut hide: BTreeMap<(MessageId, MessageId), (i64, i64, bool)> = BTreeMap::new();
    for r in records {
        let topic = &r.content.topic;
        if thread_author(topic) != Some(r.author) {
            continue;
        }
        let stamp = |v: bool| (r.time_ms, r.id.0 .0, v);
        let newer = |old: Option<&(i64, i64, bool)>, new: &(i64, i64, bool)| {
            old.is_none_or(|o| (o.0, o.1) < (new.0, new.1))
        };
        match &r.content.action {
            TopicModAction::OptIn { enabled } => {
                let s = stamp(*enabled);
                if newer(opt.get(topic), &s) {
                    opt.insert(topic.clone(), s);
                }
            }
            TopicModAction::Hide { reply } | TopicModAction::Unhide { reply } => {
                if reply == topic || thread_of(reply).as_ref() != Some(topic) {
                    continue;
                }
                let s = stamp(matches!(r.content.action, TopicModAction::Hide { .. }));
                let k = (topic.clone(), reply.clone());
                if newer(hide.get(&k), &s) {
                    hide.insert(k, s);
                }
            }
        }
    }
    let opted_in: BTreeSet<MessageId> = opt
        .into_iter()
        .filter(|(_, (_, _, on))| *on)
        .map(|(t, _)| t)
        .collect();
    let hidden = hide
        .into_iter()
        .filter(|((t, _), (_, _, h))| *h && opted_in.contains(t))
        .map(|((t, r), _)| (r, t))
        .collect();
    AuthorModeration { opted_in, hidden }
}

/// The public body and the sealing input of a FreeTalk record.
pub fn bodies(
    content_type: u32,
    data: Vec<u8>,
) -> (
    RoomMessageBody,
    crate::components::conversation::seal::SealInput,
) {
    (
        RoomMessageBody::public_raw(content_type, RECORD_VERSION, data.clone()),
        crate::components::conversation::seal::SealInput::Raw(content_type, RECORD_VERSION, data),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use freenet_scaffold::util::FastHash;

    fn m(n: i64) -> MessageId {
        MessageId(FastHash(n))
    }

    fn hex(b: &[u8]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }

    /// The wire format of FreeTalk's room records is pinned: the room keeps
    /// them signed as they are.
    #[test]
    fn record_encodings_are_pinned() {
        let body = ReportBodyV1 {
            target: m(7),
            code: ReasonCode::Spam,
            text: String::new(),
        };
        assert_eq!(
            hex(&body.encode()),
            "a2667461726765740764636f6465645370616d"
        );
        let topic = TopicModContentV1 {
            topic: m(1),
            action: TopicModAction::Hide { reply: m(2) },
        };
        assert_eq!(
            hex(&topic.encode()),
            "a265746f7069630166616374696f6ea16448696465a1657265706c7902"
        );
        let decoded: TopicModContentV1 =
            ciborium::de::from_reader(topic.encode().as_slice()).unwrap();
        assert_eq!(decoded, topic);
    }

    #[test]
    fn a_report_opens_with_the_epoch_key_only() {
        use freetalk_index_core::seal::{derive_epoch_key, epoch_public};
        let scope = freetalk_index_core::EpochScope::Moderators;
        let k = derive_epoch_key(&[1; 32], &scope, 0);
        let other = derive_epoch_key(&[2; 32], &scope, 0);
        let sender = ed25519_dalek::SigningKey::from_bytes(&[9; 32]);
        let body = ReportBodyV1 {
            target: m(3),
            code: ReasonCode::Abuse,
            text: "rude".into(),
        };
        let r = ReportContentV1::seal(RecordId([4; 32]), &epoch_public(&k), &sender, &body);
        assert_eq!(r.open(&k), Some(body));
        assert_eq!(r.open(&other), None);
        let bytes = r.encode();
        let back: ReportContentV1 = ciborium::de::from_reader(bytes.as_slice()).unwrap();
        assert_eq!(back, r);
    }

    #[test]
    fn only_the_thread_author_hides_and_only_when_opted_in() {
        let (author, other) = (MemberId(FastHash(1)), MemberId(FastHash(2)));
        let rec = |id: i64, who: MemberId, t: i64, action| RoomRecord {
            id: m(id),
            author: who,
            time_ms: t,
            content: TopicModContentV1 {
                topic: m(100),
                action,
            },
        };
        let thread_author = |t: &MessageId| (*t == m(100)).then_some(author);
        let thread_of = |r: &MessageId| [m(101), m(102), m(103)].contains(r).then(|| m(100));
        let hide = |r| TopicModAction::Hide { reply: m(r) };
        let mut records = vec![
            rec(1, author, 10, hide(101)),
            rec(2, other, 11, TopicModAction::OptIn { enabled: true }),
        ];
        let v = author_moderation(&records, thread_author, thread_of);
        assert!(v.hidden.is_empty(), "not opted in by its author");
        records.push(rec(3, author, 12, TopicModAction::OptIn { enabled: true }));
        records.push(rec(4, other, 13, hide(102)));
        records.push(rec(5, author, 14, hide(103)));
        records.push(rec(6, author, 15, TopicModAction::Unhide { reply: m(103) }));
        records.push(rec(7, author, 16, hide(999)));
        let v = author_moderation(&records, thread_author, thread_of);
        assert_eq!(v.hidden.keys().collect::<Vec<_>>(), [&m(101)]);
        // Order of the list does not matter.
        records.reverse();
        assert_eq!(author_moderation(&records, thread_author, thread_of), v);
        records.push(rec(8, author, 17, TopicModAction::OptIn { enabled: false }));
        assert!(author_moderation(&records, thread_author, thread_of)
            .hidden
            .is_empty());
    }
}
