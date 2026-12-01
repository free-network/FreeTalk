//! FreeTalk file contracts (phase 7, images; `docs/freetalk-plaza-port.md`,
//! "Images" and "Phase 7 decisions").
//!
//! A file is memvault's §3 file: a **genesis** that fixes everything about
//! it (MIME type, size, chunk size and count, the content hash and every
//! chunk's hash), plus its **chunks** as leaf records. The contract's only
//! parameter besides the protocol is the file's id, the BLAKE3 hash of the
//! genesis's canonical encoding, so:
//!
//! - **everything a file contract holds authorizes itself by its hash**: the
//!   genesis must hash to the parameter, each chunk to its entry in the
//!   genesis. Nobody can put other bytes under a key, and no signature is
//!   needed (AGENTS.md's authorization rule, met by content addressing);
//! - **identical uploads collapse**: the genesis is a deterministic function
//!   of the bytes (and, on a private board, of the room secret), so two
//!   uploads of one image derive one key and merge into one contract;
//! - merge is a set union of verified chunks under a fixed genesis, so it is
//!   commutative, associative and idempotent by construction.
//!
//! Whether a reader *shows* a file is not the contract's business: the board
//! index decides (the `AttachImages` power, the owner's public-uploads
//! switch, the denylist), and readers never fetch a denied file.
//!
//! On a private board the chunks are sealed (the `client` feature): the
//! content hash is a BLAKE3 keyed hash under a key derived from the room
//! secret, so the file's id says nothing about its plaintext to anyone
//! without the secret, and the chunks are AES-256-GCM under a key derived
//! from that keyed hash (deterministic, so identical uploads in one room
//! still collapse). The genesis then carries no MIME type, only the room
//! secret's version.

#[cfg(feature = "client")]
pub mod client;
#[cfg(feature = "client")]
pub mod media;
pub mod state;

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

pub use state::{FileDelta, FileState, FileSummary};

/// The protocol version this crate implements; selects the contract code.
pub const PROTOCOL: u16 = 1;

/// The chunk size clients write. A genesis may name any size in
/// [`MIN_CHUNK_SIZE`]..=[`MAX_CHUNK_SIZE`], but uploads of one file must
/// agree on it to collapse, so clients always use this one.
pub const CHUNK_SIZE: u32 = 64 * 1024;
pub const MIN_CHUNK_SIZE: u32 = 4 * 1024;
pub const MAX_CHUNK_SIZE: u32 = 256 * 1024;
/// The largest file (plaintext bytes). Small on purpose: Freenet nodes evict
/// contracts only when their store (about 1 GB) is full, so the cap keeps a
/// board's images cheap to hold, and to PUT again on a miss.
pub const MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;
/// The most chunks a genesis may name (`MAX_FILE_BYTES / MIN_CHUNK_SIZE`).
pub const MAX_CHUNKS: u32 = (MAX_FILE_BYTES / MIN_CHUNK_SIZE as u64) as u32;
/// AES-GCM's tag on a sealed chunk.
pub const SEAL_TAG_BYTES: u32 = 16;
/// Chunk bytes one delta carries; the rest follows in later rounds.
pub const MAX_DELTA_BYTES: usize = 1024 * 1024;

/// The MIME types a public genesis may name: raster formats browsers decode
/// without running anything. No SVG (it is a document that can script and
/// fetch), no HEIC (no maintained browser-side decoder; see the UI).
pub const MIME_TYPES: [&str; 4] = ["image/png", "image/jpeg", "image/webp", "image/gif"];

/// 32 bytes, encoded as a CBOR byte string.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Hash32(pub [u8; 32]);

impl fmt::Debug for Hash32 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for b in &self.0[..6] {
            write!(f, "{b:02x}")?;
        }
        Ok(())
    }
}

impl Serialize for Hash32 {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_bytes(&self.0)
    }
}

impl<'de> Deserialize<'de> for Hash32 {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let bytes = Bytes::deserialize(d)?;
        let arr: [u8; 32] = bytes
            .0
            .as_slice()
            .try_into()
            .map_err(|_| serde::de::Error::custom("expected 32 bytes"))?;
        Ok(Hash32(arr))
    }
}

impl Hash32 {
    pub fn of(bytes: &[u8]) -> Self {
        Hash32(*blake3::hash(bytes).as_bytes())
    }
}

/// A file's id: the BLAKE3 hash of its genesis's canonical encoding. Shown
/// as base58 in post references (`freetalk-file:<id>`).
pub type FileId = Hash32;

impl Hash32 {
    pub fn to_base58(&self) -> String {
        base58_encode(&self.0)
    }

    pub fn from_base58(s: &str) -> Option<Self> {
        let v = base58_decode(s)?;
        Some(Hash32(v.as_slice().try_into().ok()?))
    }
}

/// A byte string (CBOR major type 2, not an array of integers).
#[derive(Clone, PartialEq, Eq, Default)]
pub struct Bytes(pub Vec<u8>);

impl fmt::Debug for Bytes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Bytes({})", self.0.len())
    }
}

impl Serialize for Bytes {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_bytes(&self.0)
    }
}

impl<'de> Deserialize<'de> for Bytes {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> serde::de::Visitor<'de> for V {
            type Value = Bytes;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a byte string")
            }
            fn visit_bytes<E: serde::de::Error>(self, v: &[u8]) -> Result<Bytes, E> {
                Ok(Bytes(v.to_vec()))
            }
            fn visit_byte_buf<E: serde::de::Error>(self, v: Vec<u8>) -> Result<Bytes, E> {
                Ok(Bytes(v))
            }
        }
        d.deserialize_bytes(V)
    }
}

/// Parameters of a file contract. The key is
/// `ContractKey::from_params_and_code(params, file WASM)`: a reader derives
/// it from the id in a post's reference.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct FileParamsV1 {
    pub protocol: u16,
    pub file: FileId,
}

impl FileParamsV1 {
    pub fn new(file: FileId) -> Self {
        FileParamsV1 {
            protocol: PROTOCOL,
            file,
        }
    }

    pub fn encode(&self) -> Vec<u8> {
        encode(self)
    }

    pub fn check_supported(&self) -> Result<(), FileError> {
        if self.protocol != PROTOCOL {
            return Err(FileError::Unsupported(format!(
                "protocol {} (this code is {PROTOCOL})",
                self.protocol
            )));
        }
        Ok(())
    }
}

/// Everything about a file but its bytes. Its hash is the file's id.
///
/// Fields are wire format: never rename or reorder; new fields go last with
/// `serde(default, skip_serializing_if)` and a golden test.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Genesis {
    /// One of [`MIME_TYPES`]; empty on a sealed file (the type would say
    /// something about the plaintext; readers sniff it after opening).
    pub mime: String,
    /// Plaintext bytes.
    pub size: u64,
    pub chunk_size: u32,
    pub chunk_count: u32,
    /// BLAKE3 of the plaintext; on a sealed file a BLAKE3 keyed hash under
    /// the room's file key (`client::room_file_key`).
    pub content_hash: Hash32,
    /// BLAKE3 of each stored chunk (the ciphertext on a sealed file).
    pub chunk_hashes: Vec<Hash32>,
    /// The River room secret's version the chunks are sealed under, or
    /// `None` for a public file.
    pub sealed: Option<u32>,
}

impl Genesis {
    pub fn encode(&self) -> Vec<u8> {
        encode(self)
    }

    pub fn id(&self) -> FileId {
        Hash32::of(&self.encode())
    }

    /// What a genesis decides alone.
    pub fn check(&self) -> Result<(), FileError> {
        let bad = |s: &str| Err(FileError::Malformed(s.to_string()));
        if self.size == 0 || self.size > MAX_FILE_BYTES {
            return bad("file size out of range");
        }
        if !(MIN_CHUNK_SIZE..=MAX_CHUNK_SIZE).contains(&self.chunk_size) {
            return bad("chunk size out of range");
        }
        let count = self.size.div_ceil(self.chunk_size as u64);
        if count != self.chunk_count as u64 || self.chunk_count > MAX_CHUNKS {
            return bad("chunk count does not match the size");
        }
        if self.chunk_hashes.len() != self.chunk_count as usize {
            return bad("one hash per chunk");
        }
        match self.sealed {
            None if !MIME_TYPES.contains(&self.mime.as_str()) => bad("unsupported MIME type"),
            Some(_) if !self.mime.is_empty() => bad("a sealed file names no MIME type"),
            _ => Ok(()),
        }
    }

    /// The stored length of chunk `index` (plaintext, plus the tag when
    /// sealed).
    pub fn chunk_len(&self, index: u32) -> Option<usize> {
        if index >= self.chunk_count {
            return None;
        }
        let start = index as u64 * self.chunk_size as u64;
        let plain = (self.size - start).min(self.chunk_size as u64) as usize;
        Some(
            plain
                + if self.sealed.is_some() {
                    SEAL_TAG_BYTES as usize
                } else {
                    0
                },
        )
    }

    /// Whether `data` is chunk `index` of this file.
    pub fn verifies(&self, index: u32, data: &[u8]) -> bool {
        self.chunk_len(index) == Some(data.len())
            && self.chunk_hashes[index as usize] == Hash32::of(data)
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum FileError {
    Decode(String),
    Malformed(String),
    /// A genesis that does not hash to the contract's file id, or a chunk
    /// that does not hash to its entry.
    WrongHash(String),
    NotCanonical(String),
    Unsupported(String),
}

impl fmt::Display for FileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FileError::Decode(e) => write!(f, "cannot decode: {e}"),
            FileError::Malformed(e) => write!(f, "malformed: {e}"),
            FileError::WrongHash(e) => write!(f, "wrong hash: {e}"),
            FileError::NotCanonical(e) => write!(f, "state not canonical: {e}"),
            FileError::Unsupported(e) => write!(f, "unsupported parameters: {e}"),
        }
    }
}

impl std::error::Error for FileError {}

/// The CBOR encoding of a value.
pub fn encode<T: Serialize>(v: &T) -> Vec<u8> {
    let mut out = Vec::new();
    ciborium::ser::into_writer(v, &mut out).expect("CBOR encoding into a Vec cannot fail");
    out
}

/// Decodes CBOR. ciborium's `from_reader` reads a byte string through a
/// 4 KiB scratch buffer and refuses longer ones, so decode with one that
/// fits a whole chunk.
pub fn decode<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T, FileError> {
    let mut scratch = vec![0u8; MAX_CHUNK_SIZE as usize + 1024];
    ciborium::de::from_reader_with_buffer(bytes, &mut scratch)
        .map_err(|e| FileError::Decode(e.to_string()))
}

const B58: &[u8; 58] = b"123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";

/// Bitcoin-alphabet base58 (the contract carries no `bs58`).
pub fn base58_encode(bytes: &[u8]) -> String {
    let mut digits: Vec<u8> = Vec::new();
    for &b in bytes {
        let mut carry = b as u32;
        for d in digits.iter_mut() {
            carry += (*d as u32) << 8;
            *d = (carry % 58) as u8;
            carry /= 58;
        }
        while carry > 0 {
            digits.push((carry % 58) as u8);
            carry /= 58;
        }
    }
    let zeros = bytes.iter().take_while(|&&b| b == 0).count();
    std::iter::repeat_n('1', zeros)
        .chain(digits.iter().rev().map(|&d| B58[d as usize] as char))
        .collect()
}

pub fn base58_decode(s: &str) -> Option<Vec<u8>> {
    let mut bytes: Vec<u8> = Vec::new();
    for c in s.bytes() {
        let mut carry = B58.iter().position(|&x| x == c)? as u32;
        for b in bytes.iter_mut() {
            carry += (*b as u32) * 58;
            *b = (carry & 0xff) as u8;
            carry >>= 8;
        }
        while carry > 0 {
            bytes.push((carry & 0xff) as u8);
            carry >>= 8;
        }
    }
    let zeros = s.bytes().take_while(|&c| c == b'1').count();
    let mut out = vec![0u8; zeros];
    out.extend(bytes.iter().rev());
    Some(out)
}
