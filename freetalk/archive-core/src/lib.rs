//! FreeTalk archive segments (`docs/freetalk-archive.md`, phases 2 to 5;
//! `docs/freetalk-plaza-port.md`, "Phase 6 decisions").
//!
//! A board's room keeps only its newest `max_recent_messages` messages.
//! Before River prunes a thread, an **archivist** (the board owner, or a key
//! the owner granted in the board index) copies its messages, byte for
//! byte, into an archive contract:
//!
//! - one **category index** per category (`segment: 0`): a header per
//!   archived thread, so readers list archived threads without fetching
//!   them;
//! - **segments** (`segment >= 1`): the threads' signed River messages,
//!   with the member records their signatures need. A segment holds at most
//!   [`MAX_SEGMENT_MESSAGES`] messages and [`MAX_SEGMENT_BYTES`] bytes; the
//!   archivist seals a full one and continues in the next.
//!
//! Everything an archive holds authorizes itself: archivist batches are
//! signed and name their grant, which is an owner-signed board index record
//! carried in the archive; messages keep their River signatures and are
//! checked against the invite chain the archive carries, **and** must be
//! listed with their digest by an admitted batch, so nobody can inject a
//! message the archivist did not see in the room. A revoked archivist's
//! batches count only at or below the owner's frontier.
//!
//! Merges are set unions followed by one deterministic normalization
//! ([`state`]), so the result never depends on arrival order.

#[cfg(feature = "client")]
pub mod archivist;
pub mod batch;
#[cfg(feature = "client")]
pub mod fixtures;
pub mod state;

use std::fmt;

use ed25519_dalek::VerifyingKey;
use river_core::room_state::message::MessageId;
use serde::{Deserialize, Serialize};

pub use batch::{ArchiveBatch, BatchBody, BatchId, Digest, Entry, ThreadHeader};
pub use state::{ArchiveDelta, ArchiveState, ArchiveSummary, ArchiveView, ArchivistStats, Ignored};

/// The protocol version this crate implements; selects the contract code.
pub const PROTOCOL: u16 = 1;

/// Domain tag of a batch's signed bytes.
pub const SIGNING_DOMAIN: &str = "freetalk-archive/v1";

/// Messages one segment holds (admitted batches' entries).
pub const MAX_SEGMENT_MESSAGES: usize = 2000;
/// Bytes of messages one segment holds (admitted batches' entry lengths).
pub const MAX_SEGMENT_BYTES: u64 = 2 * 1024 * 1024;
/// Admitted batches in one archive.
pub const MAX_BATCHES: usize = 512;
/// Messages, headers or tombstones one batch lists.
pub const MAX_BATCH_ENTRIES: usize = 512;
/// Member records one batch lists.
pub const MAX_BATCH_MEMBERS: usize = 1024;
/// Header entries a category index holds (admitted batches' headers).
pub const MAX_HEADERS: usize = 4096;
/// Tombstones one segment holds.
pub const MAX_TOMBSTONES: usize = MAX_SEGMENT_MESSAGES;
/// Owner-signed index records one archive carries (a work bound).
pub const MAX_AUTHORITY: usize = 256;
/// Member records one archive holds (a work bound).
pub const MAX_MEMBERS: usize = 4096;
/// Messages one delta carries; the rest follows in later rounds.
pub const MAX_DELTA_MESSAGES: usize = 512;
/// Bytes of a header's (sealed) title.
pub const MAX_TITLE_BYTES: usize = 1024;

/// Parameters of an archive contract. The key is
/// `ContractKey::from_params_and_code(params, archive WASM)`, so every reader
/// derives every archive of a board from the owner's key and a category id.
/// `category: None` holds threads filed at the board root (a different
/// contract code than the board index, so no clash with its parameters).
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct ArchiveParamsV1 {
    pub protocol: u16,
    pub board_owner: VerifyingKey,
    pub category: Option<MessageId>,
    /// 0: the category index; 1 and up: segments.
    pub segment: u32,
}

impl ArchiveParamsV1 {
    pub fn new(board_owner: VerifyingKey, category: Option<MessageId>, segment: u32) -> Self {
        ArchiveParamsV1 {
            protocol: PROTOCOL,
            board_owner,
            category,
            segment,
        }
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        ciborium::ser::into_writer(self, &mut out).expect("CBOR encoding into a Vec cannot fail");
        out
    }

    pub fn is_index(&self) -> bool {
        self.segment == 0
    }

    pub fn check_supported(&self) -> Result<(), ArchiveError> {
        if self.protocol != PROTOCOL {
            return Err(ArchiveError::Unsupported(format!(
                "protocol {} (this code is {PROTOCOL})",
                self.protocol
            )));
        }
        Ok(())
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum ArchiveError {
    Decode(String),
    Malformed(String),
    BadSignature(String),
    WorkBound(String),
    NotCanonical(String),
    Unsupported(String),
}

impl fmt::Display for ArchiveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ArchiveError::Decode(e) => write!(f, "cannot decode: {e}"),
            ArchiveError::Malformed(e) => write!(f, "malformed record: {e}"),
            ArchiveError::BadSignature(e) => write!(f, "bad signature: {e}"),
            ArchiveError::WorkBound(e) => write!(f, "work bound exceeded: {e}"),
            ArchiveError::NotCanonical(e) => write!(f, "state not canonical: {e}"),
            ArchiveError::Unsupported(e) => write!(f, "unsupported parameters: {e}"),
        }
    }
}

impl std::error::Error for ArchiveError {}

/// 16-byte BLAKE3 digest of a value's CBOR encoding.
pub fn digest_of<T: Serialize>(v: &T) -> Digest {
    let mut out = Vec::new();
    ciborium::ser::into_writer(v, &mut out).expect("CBOR encoding into a Vec cannot fail");
    Digest::of_bytes(&out)
}

/// The CBOR encoding of a value.
pub fn encode<T: Serialize>(v: &T) -> Vec<u8> {
    let mut out = Vec::new();
    ciborium::ser::into_writer(v, &mut out).expect("CBOR encoding into a Vec cannot fail");
    out
}
