//! FreeTalk's own records in a board's room: their content types and wire
//! formats, shared by the UI (`ui/src/components/forum/{room_records,polls,repost}.rs`
//! re-export them) and riverctl's archivist. They are River messages of
//! content types River does not know (from 1000 on), so River's contract
//! keeps them as it keeps any message and its WASM does not change.
//!
//! - Reports (1001) and thread authors' moderation (1002), phase 3;
//! - polls (1003), votes (1004) and poll changes (1005), phase 4;
//! - reposts (1006), phase 5.
//!
//! What the records mean (tallies, hiding, moving) is the UI's; this module
//! holds only what both sides decode.

use std::collections::{BTreeSet, HashMap};

use freetalk_index_core::{Bytes, ReasonCode, RecordId, SealedBox};
use river_core::room_state::member::MemberId;
use river_core::room_state::message::{MessageId, RoomMessageBody};
use serde::{Deserialize, Serialize};

/// The contract's post-title rule: at most `max` bytes, no line breaks.
pub fn title_is_valid(title: &str, max: usize) -> bool {
    title.len() <= max && !title.contains(['\n', '\r'])
}

fn encode<T: Serialize>(v: &T) -> Vec<u8> {
    let mut out = Vec::new();
    ciborium::ser::into_writer(v, &mut out).expect("CBOR encoding into a Vec cannot fail");
    out
}

// Phase 3: reports and thread authors' moderation.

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

/// A message's content type and bytes, opened with the room's secrets when
/// it is private.
pub fn raw(body: &RoomMessageBody, secrets: &HashMap<u32, [u8; 32]>) -> Option<(u32, Vec<u8>)> {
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
                river_core::ecies::decrypt_with_symmetric_key(secret, ciphertext, nonce).ok()?;
            Some((*content_type, plain))
        }
    }
}

// Phase 4: polls.

/// A poll: a thread or reply with a question and options ([`PollContentV1`]).
pub const CONTENT_TYPE_POLL: u32 = 1003;
/// A member's vote ([`VoteContentV1`]).
pub const CONTENT_TYPE_VOTE: u32 = 1004;
/// The poll author's edit or close ([`PollChangeContentV1`]).
pub const CONTENT_TYPE_POLL_CHANGE: u32 = 1005;
/// Options a poll has at least.
pub const MIN_POLL_OPTIONS: usize = 2;
/// Options a poll has at most.
pub const MAX_POLL_OPTIONS: usize = 10;
/// Bytes of one option's text.
pub const MAX_OPTION_BYTES: usize = 120;
/// Votes a close or an edit names at most; a longer frontier is ignored.
pub const MAX_FRONTIER: usize = 4096;
/// Leftovers: votes one close message (or one close page) names at most,
/// so it fits River's forum message size (10,000 bytes, a vote id up to 9
/// bytes of CBOR); a larger close goes on pages ([`close_changes`]).
pub const MAX_CLOSE_PAGE_VOTES: usize = 900;

/// What a poll asks: everything an edit can change.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
pub struct PollSpec {
    /// The thread title (a reply's may be empty)
    pub title: String,
    /// The question, Markdown as a post's text
    pub question: String,
    pub options: Vec<String>,
    /// Several options may be chosen
    pub multi: bool,
    /// The UI shows results only to those who voted (a courtesy only)
    pub hide_results: bool,
}

/// Why a poll (or an edit's spec) is ignored.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SpecError {
    Title,
    Question,
    TooFewOptions,
    TooManyOptions,
    EmptyOption,
    LongOption,
    DuplicateOption,
}

impl SpecError {
    pub fn text(self) -> &'static str {
        match self {
            SpecError::Title => "The title is too long or has a line break.",
            SpecError::Question => "Ask a question.",
            SpecError::TooFewOptions => "A poll needs at least two options.",
            SpecError::TooManyOptions => "A poll has at most ten options.",
            SpecError::EmptyOption => "Fill in or remove the empty option.",
            SpecError::LongOption => "An option is longer than 120 bytes.",
            SpecError::DuplicateOption => "Two options are the same.",
        }
    }
}

impl PollSpec {
    /// The rules every reader holds a poll to; a poll or edit breaking one
    /// is ignored. `max_title`: the board's title limit.
    pub fn check(&self, max_title: usize) -> Result<(), SpecError> {
        if !crate::records::title_is_valid(&self.title, max_title) {
            return Err(SpecError::Title);
        }
        if self.question.trim().is_empty() {
            return Err(SpecError::Question);
        }
        if self.options.len() < MIN_POLL_OPTIONS {
            return Err(SpecError::TooFewOptions);
        }
        if self.options.len() > MAX_POLL_OPTIONS {
            return Err(SpecError::TooManyOptions);
        }
        let mut seen = BTreeSet::new();
        for o in &self.options {
            if o.trim().is_empty() {
                return Err(SpecError::EmptyOption);
            }
            if o.len() > MAX_OPTION_BYTES || o.contains(['\n', '\r']) {
                return Err(SpecError::LongOption);
            }
            if !seen.insert(o.trim()) {
                return Err(SpecError::DuplicateOption);
            }
        }
        Ok(())
    }

    /// Whether `choices` is a valid vote here: none (withdrawn), or distinct
    /// existing options, one only on a single-choice poll.
    pub fn accepts(&self, choices: &[u32]) -> bool {
        let distinct: BTreeSet<u32> = choices.iter().copied().collect();
        distinct.len() == choices.len()
            && choices.iter().all(|c| (*c as usize) < self.options.len())
            && (self.multi || choices.len() <= 1)
    }
}

/// A poll as the room holds it.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct PollContentV1 {
    /// The category, post or reply it is filed under (`None`: the board root)
    pub parent: Option<MessageId>,
    pub poll: PollSpec,
}

/// A vote: `choices` index the options of the version `version` (the poll's
/// id, or the id of the edit that made the version). Empty: withdrawn.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct VoteContentV1 {
    pub poll: MessageId,
    pub version: MessageId,
    pub choices: Vec<u32>,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub enum PollChange {
    /// A new version; `seen`: the votes on the poll its author had seen
    Edit {
        poll: PollSpec,
        seen: Vec<MessageId>,
    },
    /// No more votes; `counted`: the votes that count (the frontier)
    Close {
        counted: Vec<MessageId>,
        /// Leftovers: more of the frontier, on [`PollChange::ClosePage`]
        /// messages by the poll's author with this `set`. Left out when
        /// `None`, so an unpaged close encodes as before.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pages: Option<ClosePages>,
    },
    /// Leftovers: one page of a close's frontier (appended last). Counts only
    /// for a close by the same author naming its `set`.
    ClosePage { set: u64, counted: Vec<MessageId> },
}

/// Leftovers: which pages a paged poll close reads: at most `count`
/// [`PollChange::ClosePage`] messages of `set` by the poll's author.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
pub struct ClosePages {
    pub set: u64,
    pub count: u32,
}

/// The poll changes that close a poll counting `counted`: pages first
/// (when it does not fit one message), then the close. `set` ties them
/// together (a random number).
pub fn close_changes(counted: Vec<MessageId>, set: u64) -> Vec<PollChange> {
    if counted.len() <= MAX_CLOSE_PAGE_VOTES {
        return vec![PollChange::Close {
            counted,
            pages: None,
        }];
    }
    let mut chunks = counted.chunks(MAX_CLOSE_PAGE_VOTES);
    let inline = chunks.next().unwrap_or_default().to_vec();
    let mut out: Vec<PollChange> = chunks
        .map(|c| PollChange::ClosePage {
            set,
            counted: c.to_vec(),
        })
        .collect();
    let count = out.len() as u32;
    out.push(PollChange::Close {
        counted: inline,
        pages: Some(ClosePages { set, count }),
    });
    out
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct PollChangeContentV1 {
    pub poll: MessageId,
    pub change: PollChange,
}

impl PollContentV1 {
    pub fn encode(&self) -> Vec<u8> {
        encode(self)
    }
}

impl VoteContentV1 {
    pub fn encode(&self) -> Vec<u8> {
        encode(self)
    }
}

impl PollChangeContentV1 {
    pub fn encode(&self) -> Vec<u8> {
        encode(self)
    }
}

/// A poll message's content, opened with the room's secrets when private;
/// `None` for any other message or one that does not decode.
pub fn decode_poll(
    body: &RoomMessageBody,
    secrets: &HashMap<u32, [u8; 32]>,
) -> Option<PollContentV1> {
    if body.content_type() != CONTENT_TYPE_POLL {
        return None;
    }
    let (_, bytes) = raw(body, secrets)?;
    ciborium::de::from_reader(bytes.as_slice()).ok()
}

// Phase 5: reposts.

/// A moderator's copy of a moved post.
pub const CONTENT_TYPE_REPOST: u32 = 1006;

/// What the copy carries. Fields are wire format: append only.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct RepostContentV1 {
    /// Where the copy is filed (the destination category).
    pub parent: Option<MessageId>,
    /// The original post, in the room it came from.
    pub original: MessageId,
    /// Its author, credited, not signing.
    pub author: MemberId,
    pub author_name: String,
    /// The original's time (ms), as its author claimed it.
    pub time_ms: i64,
    pub title: String,
    pub text: String,
}

impl RepostContentV1 {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        ciborium::ser::into_writer(self, &mut out).expect("CBOR encoding into a Vec cannot fail");
        out
    }

    /// The line the copy shows above its text.
    pub fn credit(&self, reposter: &str) -> String {
        let when = chrono::DateTime::from_timestamp_millis(self.time_ms)
            .map(|t| t.format("%Y-%m-%d %H:%M UTC").to_string())
            .unwrap_or_default();
        format!(
            "Moved here by {reposter}: originally posted by {} on {when}. This copy is signed by {reposter}, not by {}.",
            self.author_name, self.author_name
        )
    }
}

/// A repost in a room message, opened with the room's secrets when private.
pub fn decode(body: &RoomMessageBody, secrets: &HashMap<u32, [u8; 32]>) -> Option<RepostContentV1> {
    if body.content_type() != CONTENT_TYPE_REPOST {
        return None;
    }
    let (_, bytes) = raw(body, secrets)?;
    ciborium::de::from_reader(bytes.as_slice()).ok()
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
    fn a_repost_encoding_is_pinned_and_round_trips() {
        let r = RepostContentV1 {
            parent: Some(m(7)),
            original: m(9),
            author: MemberId(FastHash(3)),
            author_name: "Bob".into(),
            time_ms: 1_000,
            title: "T".into(),
            text: "x".into(),
        };
        let bytes = r.encode();
        assert_eq!(hex(&bytes), "a766706172656e7407686f726967696e616c0966617574686f72036b617574686f725f6e616d6563426f626774696d655f6d731903e8657469746c65615464746578746178");
        let body = RoomMessageBody::public_raw(CONTENT_TYPE_REPOST, 1, bytes);
        assert_eq!(decode(&body, &HashMap::new()), Some(r.clone()));
        assert!(is_freetalk_record(&body));
        assert!(r.credit("Alice").contains("originally posted by Bob"));
        assert!(r.credit("Alice").contains("not by Bob"));
    }

    #[test]
    fn a_private_record_opens_with_its_secret_only() {
        let secret = [5u8; 32];
        let data = TopicModContentV1 {
            topic: m(1),
            action: TopicModAction::OptIn { enabled: true },
        }
        .encode();
        let (ciphertext, nonce) = river_core::ecies::encrypt_with_symmetric_key(&secret, &data);
        let body = RoomMessageBody::Private {
            content_type: CONTENT_TYPE_TOPIC_MOD,
            content_version: RECORD_VERSION,
            ciphertext,
            nonce,
            secret_version: 2,
        };
        let secrets = HashMap::from([(2, secret)]);
        assert_eq!(raw(&body, &secrets), Some((CONTENT_TYPE_TOPIC_MOD, data)));
        assert_eq!(raw(&body, &HashMap::from([(1, secret)])), None);
    }
}
