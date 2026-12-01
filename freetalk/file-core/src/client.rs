//! Building, opening and assembling files: client side only (the `client`
//! feature), never in the contract.
//!
//! - [`build_public`]: a public board's file. The content hash is BLAKE3 of
//!   the bytes, so anyone who has the image can tell it is this file (that
//!   is what makes identical uploads collapse, and denylists work across
//!   boards).
//! - [`build_sealed`]: a private board's (or restricted category's) file,
//!   sealed to the room's River secret of `version`:
//!   - `file_key = derive_key("freetalk file key v1", secret)`;
//!   - `content_hash = keyed_hash(file_key, bytes)`: without the secret the
//!     id says nothing about the plaintext, not even that two boards hold
//!     the same image;
//!   - `chunk_key = derive_key("freetalk file chunk v1", file_key ||
//!     content_hash)`, and chunk `i` is AES-256-GCM under it with the nonce
//!     `i` (little-endian, 12 bytes). The key is unique per content, so a
//!     nonce never repeats under a key, and encryption is deterministic:
//!     identical uploads to one room under one secret version collapse.
//!
//! [`assemble`] checks the whole content hash after joining the chunks.

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};

use crate::{Bytes, FileState, Genesis, Hash32, CHUNK_SIZE, MAX_FILE_BYTES, SEAL_TAG_BYTES};

/// Why a file cannot be built or read.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum OpenError {
    Empty,
    TooLarge {
        size: u64,
    },
    /// Not one of the supported formats (by its bytes).
    Unsupported,
    /// The genesis has not arrived.
    NoGenesis,
    /// Some chunks have not arrived.
    Missing {
        have: u32,
        need: u32,
    },
    /// Sealed under a room secret version this client does not hold.
    NoSecret {
        version: u32,
    },
    /// The bytes do not open or do not hash to the content hash.
    Corrupt,
}

impl std::fmt::Display for OpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            OpenError::Empty => write!(f, "the file is empty"),
            OpenError::TooLarge { size } => write!(
                f,
                "the file is {} KiB; the limit is {} KiB",
                size.div_ceil(1024),
                MAX_FILE_BYTES / 1024
            ),
            OpenError::Unsupported => write!(f, "not a PNG, JPEG, WebP or GIF image"),
            OpenError::NoGenesis => write!(f, "not available yet"),
            OpenError::Missing { have, need } => {
                write!(f, "partially available ({have} of {need} parts)")
            }
            OpenError::NoSecret { .. } => {
                write!(f, "sealed with a key this device does not hold yet")
            }
            OpenError::Corrupt => write!(f, "the file does not match its hash"),
        }
    }
}

pub fn room_file_key(secret: &[u8; 32]) -> [u8; 32] {
    blake3::derive_key("freetalk file key v1", secret)
}

fn chunk_key(file_key: &[u8; 32], content_hash: &Hash32) -> [u8; 32] {
    let mut m = Vec::with_capacity(64);
    m.extend_from_slice(file_key);
    m.extend_from_slice(&content_hash.0);
    blake3::derive_key("freetalk file chunk v1", &m)
}

fn nonce(index: u32) -> [u8; 12] {
    let mut n = [0u8; 12];
    n[..4].copy_from_slice(&index.to_le_bytes());
    n
}

fn check_size(bytes: &[u8]) -> Result<(), OpenError> {
    if bytes.is_empty() {
        return Err(OpenError::Empty);
    }
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(OpenError::TooLarge {
            size: bytes.len() as u64,
        });
    }
    Ok(())
}

fn finish(genesis_of: impl FnOnce(Vec<Hash32>) -> Genesis, stored: Vec<Vec<u8>>) -> FileState {
    let genesis = genesis_of(stored.iter().map(|c| Hash32::of(c)).collect());
    FileState {
        genesis: Some(genesis),
        chunks: stored
            .into_iter()
            .enumerate()
            .map(|(i, c)| (i as u32, Bytes(c)))
            .collect(),
    }
}

/// A public file of `bytes`, whose format must be one of the supported ones
/// (its MIME type is sniffed, never taken from the caller).
pub fn build_public(bytes: &[u8]) -> Result<FileState, OpenError> {
    check_size(bytes)?;
    let mime = crate::media::sniff(bytes).ok_or(OpenError::Unsupported)?;
    let stored: Vec<Vec<u8>> = bytes
        .chunks(CHUNK_SIZE as usize)
        .map(<[u8]>::to_vec)
        .collect();
    Ok(finish(
        |chunk_hashes| Genesis {
            mime: mime.to_string(),
            size: bytes.len() as u64,
            chunk_size: CHUNK_SIZE,
            chunk_count: chunk_hashes.len() as u32,
            content_hash: Hash32::of(bytes),
            chunk_hashes,
            sealed: None,
        },
        stored,
    ))
}

/// A file of `bytes` sealed to a room secret `(version, secret)`.
pub fn build_sealed(bytes: &[u8], version: u32, secret: &[u8; 32]) -> Result<FileState, OpenError> {
    check_size(bytes)?;
    crate::media::sniff(bytes).ok_or(OpenError::Unsupported)?;
    let file_key = room_file_key(secret);
    let content_hash = Hash32(*blake3::keyed_hash(&file_key, bytes).as_bytes());
    let cipher =
        Aes256Gcm::new_from_slice(&chunk_key(&file_key, &content_hash)).expect("a 32-byte key");
    let stored: Vec<Vec<u8>> = bytes
        .chunks(CHUNK_SIZE as usize)
        .enumerate()
        .map(|(i, c)| {
            cipher
                .encrypt(Nonce::from_slice(&nonce(i as u32)), c)
                .expect("AES-GCM encryption into a Vec cannot fail")
        })
        .collect();
    debug_assert!(stored
        .iter()
        .zip(bytes.chunks(CHUNK_SIZE as usize))
        .all(|(s, p)| s.len() == p.len() + SEAL_TAG_BYTES as usize));
    Ok(finish(
        |chunk_hashes| Genesis {
            mime: String::new(),
            size: bytes.len() as u64,
            chunk_size: CHUNK_SIZE,
            chunk_count: chunk_hashes.len() as u32,
            content_hash,
            chunk_hashes,
            sealed: Some(version),
        },
        stored,
    ))
}

/// The file's bytes and MIME type (sniffed; for a public file it must agree
/// with the genesis), when every chunk is held and opens. `secret` gives a
/// room secret by version for a sealed file.
pub fn assemble(
    state: &FileState,
    secret: &dyn Fn(u32) -> Option<[u8; 32]>,
) -> Result<(Vec<u8>, &'static str), OpenError> {
    let g = state.genesis.as_ref().ok_or(OpenError::NoGenesis)?;
    if !state.is_complete() {
        return Err(OpenError::Missing {
            have: state.chunks.len() as u32,
            need: g.chunk_count,
        });
    }
    let mut out = Vec::with_capacity(g.size as usize);
    match g.sealed {
        None => {
            for c in state.chunks.values() {
                out.extend_from_slice(&c.0);
            }
            if Hash32::of(&out) != g.content_hash {
                return Err(OpenError::Corrupt);
            }
        }
        Some(version) => {
            let s = secret(version).ok_or(OpenError::NoSecret { version })?;
            let file_key = room_file_key(&s);
            let cipher = Aes256Gcm::new_from_slice(&chunk_key(&file_key, &g.content_hash))
                .expect("a 32-byte key");
            for (i, c) in &state.chunks {
                let p = cipher
                    .decrypt(Nonce::from_slice(&nonce(*i)), c.0.as_slice())
                    .map_err(|_| OpenError::Corrupt)?;
                out.extend_from_slice(&p);
            }
            if Hash32(*blake3::keyed_hash(&file_key, &out).as_bytes()) != g.content_hash {
                return Err(OpenError::Corrupt);
            }
        }
    }
    let mime = crate::media::sniff(&out).ok_or(OpenError::Unsupported)?;
    if g.sealed.is_none() && g.mime != mime {
        return Err(OpenError::Unsupported);
    }
    Ok((out, mime))
}
