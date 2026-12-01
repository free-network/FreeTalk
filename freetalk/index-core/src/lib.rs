//! FreeTalk's board index: the control plane of a board.
//!
//! A board index is a DAG of signed [`IndexRecord`]s (memvault-style
//! collection, `docs/freetalk-plaza-port.md`). This crate holds the record
//! types and the checks a record decides alone (`record`), the held set and
//! how sets merge (`state`), and the authority view every peer computes from
//! the same set (`materialize`). The contract (`freetalk/index-contract`) and,
//! from phase 0b, the UI use it.

#[cfg(feature = "seal")]
pub mod category_room;
mod dag;
pub mod fixtures;
pub mod materialize;
pub mod moderation;
pub mod record;
#[cfg(feature = "seal")]
pub mod seal;
pub mod state;

use std::fmt;

use ed25519_dalek::VerifyingKey;
use river_core::room_state::message::MessageId;
use serde::{Deserialize, Serialize};

pub use materialize::{
    ArchivistView, AuthorityView, CategoryRoomView, CategoryView, EpochView, FileDenyView,
    GrantView, GroupView, MemberNote, Reason, ResolutionView,
};
pub use moderation::{BoardPosts, ModerationView, Place};
pub use record::{
    ArchiveHead, Bytes, CategoryLayout, EpochScope, Frontier, GroupRole, IndexBody, IndexRecord,
    Key, Kind, MemberAction, ModAction, ModReason, Power, Principal, ReasonCode, RecordId,
    ReportAction, Sealed, SealedBox, Subject, WrappedKey,
};
pub use state::{IndexDelta, IndexState, IndexSummary, MAX_DELTA_RECORDS, MAX_RECORDS};

/// The protocol version this crate implements; selects the contract code.
pub const PROTOCOL: u16 = 1;

/// Parameters of an archive/index contract (`docs/freetalk-archive.md`).
/// River's `MessageId` is a 64-bit hash, so the board-level index is
/// `category: None` rather than `[0; 32]`.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct IndexParamsV1 {
    pub protocol: u16,
    pub board_owner: VerifyingKey,
    pub category: Option<MessageId>,
    pub segment: u32,
}

impl IndexParamsV1 {
    /// The board index of `board_owner`'s board: a deterministic genesis
    /// every client derives.
    pub fn board_index(board_owner: VerifyingKey) -> Self {
        IndexParamsV1 {
            protocol: PROTOCOL,
            board_owner,
            category: None,
            segment: 0,
        }
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        ciborium::ser::into_writer(self, &mut out).expect("CBOR encoding into a Vec cannot fail");
        out
    }

    /// Protocol 1 serves only the board-level index. Category indexes and
    /// segments (`freetalk-archive.md` phase 2) come with a later protocol.
    pub fn check_supported(&self) -> Result<(), IndexError> {
        if self.protocol != PROTOCOL {
            return Err(IndexError::Unsupported(format!(
                "protocol {} (this code is {PROTOCOL})",
                self.protocol
            )));
        }
        if self.category.is_some() || self.segment != 0 {
            return Err(IndexError::Unsupported(
                "only the board-level index (category None, segment 0)".into(),
            ));
        }
        Ok(())
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum IndexError {
    Decode(String),
    Malformed(String),
    TooManyParents(usize),
    BadSignature(RecordId),
    WorkBound(String),
    NotCanonical(String),
    Unsupported(String),
}

impl fmt::Display for IndexError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            IndexError::Decode(e) => write!(f, "cannot decode: {e}"),
            IndexError::Malformed(e) => write!(f, "malformed record: {e}"),
            IndexError::TooManyParents(n) => {
                write!(f, "{n} parents, at most {}", record::MAX_PARENTS)
            }
            IndexError::BadSignature(id) => write!(f, "bad signature on record {id:?}"),
            IndexError::WorkBound(e) => write!(f, "work bound exceeded: {e}"),
            IndexError::NotCanonical(e) => write!(f, "state not canonical: {e}"),
            IndexError::Unsupported(e) => write!(f, "unsupported parameters: {e}"),
        }
    }
}

impl std::error::Error for IndexError {}
