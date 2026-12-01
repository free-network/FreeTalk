//! Archivist batches: the signed records that admit messages, headers,
//! tombstones and seals into an archive.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use ed25519_dalek::{Signature, Signer, SigningKey};
use freetalk_index_core::{Key, ModReason, RecordId};
use river_core::room_state::direct_messages::SignatureBytes;
use river_core::room_state::member::MemberId;
use river_core::room_state::message::MessageId;
use river_core::room_state::privacy::SealedBytes;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::{
    ArchiveError, ArchiveParamsV1, MAX_BATCH_ENTRIES, MAX_BATCH_MEMBERS, MAX_TITLE_BYTES,
    SIGNING_DOMAIN,
};

/// `blake3` of a batch's CBOR encoding (signature included), the same type
/// as a board index record id: revocation frontiers name batches by it.
pub type BatchId = RecordId;

/// A 16-byte BLAKE3 digest, encoded as a CBOR byte string.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Digest(pub [u8; 16]);

impl Digest {
    pub fn of_bytes(bytes: &[u8]) -> Self {
        let h = blake3::hash(bytes);
        let mut out = [0u8; 16];
        out.copy_from_slice(&h.as_bytes()[..16]);
        Digest(out)
    }
}

impl fmt::Debug for Digest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for b in &self.0[..6] {
            write!(f, "{b:02x}")?;
        }
        Ok(())
    }
}

impl Serialize for Digest {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_bytes(&self.0)
    }
}

impl<'de> Deserialize<'de> for Digest {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let b = freetalk_index_core::Bytes::deserialize(d)?;
        let arr: [u8; 16] =
            b.0.as_slice()
                .try_into()
                .map_err(|_| serde::de::Error::custom("expected a 16-byte digest"))?;
        Ok(Digest(arr))
    }
}

/// What a batch says about one message: the digest and length of its
/// encoding (`AuthorizedMessageV1`, signature included).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Serialize, Deserialize)]
pub struct Entry {
    pub digest: Digest,
    pub len: u32,
}

/// One archived thread as its category index lists it. Everything but the
/// segments is the archivist's description, for listing only: readers show
/// the messages the segments hold.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct ThreadHeader {
    /// Per thread, the highest `(version, digest)` wins.
    pub version: u32,
    /// The root post's title, sealed with the room's secret on a private
    /// board (River's `SealedBytes`).
    pub title: SealedBytes,
    pub author: MemberId,
    /// Claimed times (unix seconds) of the root and the newest message:
    /// display only.
    pub created: u64,
    pub last_activity: u64,
    pub replies: u32,
    /// The segments holding the thread's messages.
    pub segments: BTreeSet<u32>,
    /// The thread was purged (its root tombstoned): readers list nothing.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub removed: bool,
}

/// What a batch admits. Variant names are wire format.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub enum BatchBody {
    /// Segments only: messages, by id with their digest, and the member
    /// records (by id and digest) their invite chains need.
    Messages {
        messages: BTreeMap<MessageId, Entry>,
        members: BTreeMap<MemberId, Digest>,
    },
    /// Category indexes only: thread headers by root id.
    Headers {
        headers: BTreeMap<MessageId, ThreadHeader>,
    },
    /// Segments only: these messages' bodies are dropped (a purge); their
    /// ids stay, so the archive never takes them again.
    Tombstones {
        messages: BTreeSet<MessageId>,
        reason: ModReason,
    },
    /// Segments only: this segment is full, the archive continues at
    /// segment `next`. Informational: readers cache a sealed segment.
    Seal { next: u32 },
}

/// One archivist batch. Batches by one signer chain through `prev`, so a
/// revocation's frontier decides which of them count.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct ArchiveBatch {
    /// The signer's previous batch in this archive (`None`: its first).
    pub prev: Option<BatchId>,
    /// The `ArchivistGrant` this batch is written under; `None` for the
    /// board owner.
    pub grant: Option<RecordId>,
    pub signer: Key,
    pub body: BatchBody,
    pub signature: SignatureBytes,
}

/// What a batch's signature covers: the domain, the archive (board owner,
/// category, segment; not the protocol, so a state copies to a later
/// protocol's key unchanged), the chain link, the grant, the signer and the
/// body.
pub fn signed_bytes(
    params: &ArchiveParamsV1,
    prev: &Option<BatchId>,
    grant: &Option<RecordId>,
    signer: &Key,
    body: &BatchBody,
) -> Vec<u8> {
    crate::encode(&(
        SIGNING_DOMAIN,
        Key(params.board_owner),
        &params.category,
        params.segment,
        prev,
        grant,
        signer,
        body,
    ))
}

impl BatchBody {
    /// Entries the cap counts.
    pub fn len(&self) -> usize {
        match self {
            BatchBody::Messages { messages, .. } => messages.len(),
            BatchBody::Headers { headers } => headers.len(),
            BatchBody::Tombstones { messages, .. } => messages.len(),
            BatchBody::Seal { .. } => 0,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Bytes of messages the batch admits.
    pub fn bytes(&self) -> u64 {
        match self {
            BatchBody::Messages { messages, .. } => messages.values().map(|e| e.len as u64).sum(),
            _ => 0,
        }
    }

    /// Everything the body decides alone, for the archive `params` names.
    pub(crate) fn check(&self, params: &ArchiveParamsV1) -> Result<(), String> {
        let index = params.is_index();
        match self {
            BatchBody::Headers { headers } => {
                if !index {
                    return Err("headers outside a category index".into());
                }
                if headers.is_empty() || headers.len() > MAX_BATCH_ENTRIES {
                    return Err("header batch empty or too large".into());
                }
                for h in headers.values() {
                    let len = match &h.title {
                        SealedBytes::Public { value } => value.len(),
                        SealedBytes::Private { ciphertext, .. } => ciphertext.len(),
                    };
                    if len > MAX_TITLE_BYTES || h.segments.contains(&0) || h.segments.len() > 64 {
                        return Err("malformed thread header".into());
                    }
                }
                Ok(())
            }
            _ if index => Err("messages, tombstones or a seal in a category index".into()),
            BatchBody::Messages { messages, members } => {
                if messages.is_empty() || messages.len() > MAX_BATCH_ENTRIES {
                    return Err("message batch empty or too large".into());
                }
                if members.len() > MAX_BATCH_MEMBERS {
                    return Err("message batch lists too many members".into());
                }
                Ok(())
            }
            BatchBody::Tombstones { messages, reason } => {
                if messages.is_empty() || messages.len() > MAX_BATCH_ENTRIES {
                    return Err("tombstone batch empty or too large".into());
                }
                if reason.text.len() > freetalk_index_core::record::MAX_REASON_BYTES {
                    return Err("tombstone reason too long".into());
                }
                Ok(())
            }
            BatchBody::Seal { next } => {
                if *next <= params.segment {
                    return Err("a seal must continue at a later segment".into());
                }
                Ok(())
            }
        }
    }
}

impl ArchiveBatch {
    pub fn sign(
        params: &ArchiveParamsV1,
        prev: Option<BatchId>,
        grant: Option<RecordId>,
        body: BatchBody,
        key: &SigningKey,
    ) -> Result<Self, ArchiveError> {
        body.check(params).map_err(ArchiveError::Malformed)?;
        let signer = Key(key.verifying_key());
        let sig: Signature = key.sign(&signed_bytes(params, &prev, &grant, &signer, &body));
        Ok(ArchiveBatch {
            prev,
            grant,
            signer,
            body,
            signature: SignatureBytes(sig.to_bytes()),
        })
    }

    pub fn encode(&self) -> Vec<u8> {
        crate::encode(self)
    }

    pub fn id(&self) -> BatchId {
        RecordId(*blake3::hash(&self.encode()).as_bytes())
    }

    /// Everything a batch decides alone: its shape, its limits and its
    /// signature. Failing this is a merge `Err`.
    pub fn check(&self, params: &ArchiveParamsV1) -> Result<(), ArchiveError> {
        self.body.check(params).map_err(ArchiveError::Malformed)?;
        let msg = signed_bytes(params, &self.prev, &self.grant, &self.signer, &self.body);
        let sig = Signature::from_bytes(&self.signature.0);
        self.signer
            .0
            .verify_strict(&msg, &sig)
            .map_err(|_| ArchiveError::BadSignature(format!("batch {:?}", self.id())))
    }
}
