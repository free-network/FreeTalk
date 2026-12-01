//! A file contract's state, and how states merge.
//!
//! The state is the genesis (once it has arrived) and the chunks it
//! verifies. Arrival only adds: a genesis that hashes to the contract's file
//! id, and chunks that hash to their entries in it. A chunk that arrives
//! without its genesis cannot be checked, so it is skipped (it comes again
//! with the genesis: a delta always carries the genesis to a peer that
//! lacks it). A genesis or chunk with the wrong hash is an `Err`: it is
//! wrong by itself, like a bad signature.
//!
//! Merge is a set union under one fixed genesis, so it is commutative,
//! associative and idempotent, and peers that saw chunks in different orders
//! hold the same bytes.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::{Bytes, FileError, FileParamsV1, Genesis, MAX_DELTA_BYTES};

/// Encoded with the chunks in index order, so a state has one encoding;
/// `validate` requires it.
#[derive(Clone, Default, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct FileState {
    pub genesis: Option<Genesis>,
    pub chunks: BTreeMap<u32, Bytes>,
}

/// What a peer holds, for `delta`. Deterministic (`BTreeSet`), as
/// freenet-core byte-compares summaries.
#[derive(Clone, Default, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct FileSummary {
    pub genesis: bool,
    pub chunks: BTreeSet<u32>,
}

/// A state's records another peer lacks.
#[derive(Clone, Default, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct FileDelta {
    pub genesis: Option<Genesis>,
    pub chunks: BTreeMap<u32, Bytes>,
}

impl FileState {
    pub fn encode(&self) -> Vec<u8> {
        crate::encode(self)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, FileError> {
        crate::decode(bytes)
    }

    /// Whether every chunk has arrived.
    pub fn is_complete(&self) -> bool {
        self.genesis
            .as_ref()
            .is_some_and(|g| self.chunks.len() == g.chunk_count as usize)
    }

    /// (chunks held, chunks named), `None` before the genesis.
    pub fn progress(&self) -> Option<(u32, u32)> {
        let g = self.genesis.as_ref()?;
        Some((self.chunks.len() as u32, g.chunk_count))
    }

    /// The contract's `validate_state`: canonical, the genesis hashes to the
    /// file id, every chunk verifies, no chunk without a genesis.
    pub fn validate(params: &FileParamsV1, bytes: &[u8]) -> Result<Self, FileError> {
        params.check_supported()?;
        let s = Self::decode(bytes)?;
        if s.encode() != bytes {
            return Err(FileError::NotCanonical("not the canonical encoding".into()));
        }
        match &s.genesis {
            None if !s.chunks.is_empty() => {
                return Err(FileError::Malformed("chunks without a genesis".into()))
            }
            None => {}
            Some(g) => {
                check_genesis(params, g)?;
                for (i, c) in &s.chunks {
                    if !g.verifies(*i, &c.0) {
                        return Err(FileError::WrongHash(format!("chunk {i}")));
                    }
                }
            }
        }
        Ok(s)
    }

    /// Adds what `genesis` and `chunks` bring. `Err` for a genesis or chunk
    /// that is wrong by itself; chunks without a genesis to check them
    /// against are skipped.
    fn add(
        &mut self,
        params: &FileParamsV1,
        genesis: Option<&Genesis>,
        chunks: &BTreeMap<u32, Bytes>,
    ) -> Result<(), FileError> {
        params.check_supported()?;
        if let Some(g) = genesis {
            check_genesis(params, g)?;
            if self.genesis.is_none() {
                self.genesis = Some(g.clone());
            }
        }
        let Some(g) = &self.genesis else {
            return Ok(());
        };
        for (i, c) in chunks {
            if !g.verifies(*i, &c.0) {
                return Err(FileError::WrongHash(format!("chunk {i}")));
            }
        }
        for (i, c) in chunks {
            self.chunks.entry(*i).or_insert_with(|| c.clone());
        }
        Ok(())
    }

    pub fn merge(&mut self, params: &FileParamsV1, other: &FileState) -> Result<(), FileError> {
        // All-or-nothing: a bad record leaves the state as it was.
        let mut next = self.clone();
        next.add(params, other.genesis.as_ref(), &other.chunks)?;
        *self = next;
        Ok(())
    }

    pub fn apply_delta(
        &mut self,
        params: &FileParamsV1,
        delta: &FileDelta,
    ) -> Result<(), FileError> {
        let mut next = self.clone();
        next.add(params, delta.genesis.as_ref(), &delta.chunks)?;
        *self = next;
        Ok(())
    }

    pub fn summarize(&self) -> FileSummary {
        FileSummary {
            genesis: self.genesis.is_some(),
            chunks: self.chunks.keys().copied().collect(),
        }
    }

    /// What `summary`'s holder lacks: the genesis if it lacks it, then the
    /// missing chunks in index order up to [`MAX_DELTA_BYTES`] (at least
    /// one). `None` when it lacks nothing.
    pub fn delta(&self, summary: &FileSummary) -> Option<FileDelta> {
        let genesis = self.genesis.as_ref()?;
        let mut d = FileDelta {
            genesis: (!summary.genesis).then(|| genesis.clone()),
            chunks: BTreeMap::new(),
        };
        let mut bytes = 0usize;
        for (i, c) in &self.chunks {
            if summary.chunks.contains(i) {
                continue;
            }
            if !d.chunks.is_empty() && bytes + c.0.len() > MAX_DELTA_BYTES {
                break;
            }
            bytes += c.0.len();
            d.chunks.insert(*i, c.clone());
        }
        (d.genesis.is_some() || !d.chunks.is_empty()).then_some(d)
    }
}

fn check_genesis(params: &FileParamsV1, g: &Genesis) -> Result<(), FileError> {
    g.check()?;
    if g.id() != params.file {
        return Err(FileError::WrongHash("genesis is not this file's".into()));
    }
    Ok(())
}
