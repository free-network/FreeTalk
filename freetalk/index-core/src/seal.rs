//! Key epochs' crypto (phase 3, the `seal` feature; never in the contract).
//!
//! - **Wrap**: an epoch key goes to each recipient through River's ECIES
//!   ([`river_core::ecies::encrypt_secret_for_member`], deterministic: its
//!   ephemeral key derives from the key and the recipient, and the
//!   plaintext is always the epoch key itself, which is the condition its
//!   zero nonce needs).
//! - **Seal**: AES-256-GCM under the epoch key with a nonce derived from
//!   the key and the plaintext (`blake3`, keyed and domain-separated). Equal
//!   plaintexts under one key give equal boxes, which reveals only that they
//!   are equal; distinct plaintexts never share a nonce. No randomness, so
//!   the example data is the same on every build.
//! - **Keyring**: what a key can open: the epochs wrapped to it, then
//!   everything those chain back to. A key left out of an epoch cannot open
//!   it nor anything after it, because epochs chain only backwards.

use std::collections::{BTreeMap, BTreeSet};

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use ed25519_dalek::SigningKey;

use crate::materialize::AuthorityView;
use crate::record::{Bytes, EpochScope, IndexBody, Key, RecordId, SealedBox, WrappedKey};
use crate::state::IndexState;

/// An epoch key.
pub type EpochKey = [u8; 32];

const NONCE_DOMAIN: &str = "freetalk-index/v1 seal nonce";
const DERIVE_DOMAIN: &str = "freetalk-index/v1 epoch key";

/// Wraps `key` to `member`.
pub fn wrap(key: &EpochKey, member: &Key) -> WrappedKey {
    let (ciphertext, _nonce, ephemeral) =
        river_core::ecies::encrypt_secret_for_member(key, &member.0);
    WrappedKey {
        ciphertext: Bytes(ciphertext),
        ephemeral: Bytes(ephemeral.as_bytes().to_vec()),
    }
}

/// Opens a wrap with the recipient's key; `None` when it is not theirs.
pub fn unwrap(w: &WrappedKey, sk: &SigningKey) -> Option<EpochKey> {
    let eph: [u8; 32] = w.ephemeral.0.as_slice().try_into().ok()?;
    river_core::ecies::try_decrypt_secret_from_member_blob_raw(&w.ciphertext.0, &[0; 12], &eph, sk)
        .ok()
}

/// Seals `plaintext` under `key`.
pub fn seal(key: &EpochKey, plaintext: &[u8]) -> SealedBox {
    let mut h = blake3::Hasher::new_keyed(key);
    h.update(NONCE_DOMAIN.as_bytes());
    h.update(plaintext);
    let nonce: [u8; 12] = h.finalize().as_bytes()[..12].try_into().expect("12 bytes");
    let cipher = Aes256Gcm::new_from_slice(key).expect("a 32-byte key");
    let ciphertext = cipher
        .encrypt(&Nonce::from(nonce), plaintext)
        .expect("AES-GCM encryption into a Vec cannot fail");
    SealedBox {
        nonce: Bytes(nonce.to_vec()),
        ciphertext: Bytes(ciphertext),
    }
}

/// Opens a box; `None` when `key` is not its key or it was altered.
pub fn open(key: &EpochKey, sealed: &SealedBox) -> Option<Vec<u8>> {
    let nonce: [u8; 12] = sealed.nonce.0.as_slice().try_into().ok()?;
    river_core::ecies::decrypt_with_symmetric_key(key, &sealed.ciphertext.0, &nonce).ok()
}

/// A fresh epoch key from 32 random bytes the caller supplies (the UI's
/// CSPRNG) or, for example data, a fixed seed; hashed so the key is never
/// the caller's bytes themselves.
pub fn derive_epoch_key(seed: &[u8; 32], scope: &EpochScope, epoch: u32) -> EpochKey {
    let mut h = blake3::Hasher::new_derive_key(DERIVE_DOMAIN);
    h.update(seed);
    let mut scope_bytes = Vec::new();
    ciborium::ser::into_writer(scope, &mut scope_bytes).expect("CBOR into a Vec");
    h.update(&scope_bytes);
    h.update(&epoch.to_le_bytes());
    *h.finalize().as_bytes()
}

/// The body of the next epoch of `scope`: `key` wrapped to every member of
/// the scope now, chained to every current epoch `keyring` holds (so the
/// new one leads back to everything this writer can read).
pub fn next_epoch(
    view: &AuthorityView,
    scope: EpochScope,
    key: &EpochKey,
    keyring: &Keyring,
) -> IndexBody {
    let members = view.scope_members(&scope);
    let epochs = view.epochs.get(&scope);
    let followed: BTreeSet<&RecordId> = epochs
        .into_iter()
        .flatten()
        .flat_map(|(_, e)| &e.chain)
        .collect();
    let mut chain = BTreeMap::new();
    let mut highest: Option<u32> = None;
    for (id, e) in epochs.into_iter().flatten() {
        if followed.contains(id) {
            continue;
        }
        if let Some(prev) = keyring.keys.get(id) {
            chain.insert(*id, seal(key, prev));
            highest = highest.max(Some(e.epoch));
        }
    }
    IndexBody::KeyEpoch {
        scope,
        epoch: highest.map_or(0, |h| h + 1),
        wraps: members.iter().map(|m| (*m, wrap(key, m))).collect(),
        chain,
    }
}

/// The epoch keys one signing key can open.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Keyring {
    pub keys: BTreeMap<RecordId, EpochKey>,
}

impl Keyring {
    /// Everything `sk` opens among the epochs `view` says took effect: the
    /// ones wrapped to it, then (repeatedly) the ones those chain to.
    pub fn open(state: &IndexState, view: &AuthorityView, sk: &SigningKey) -> Self {
        let me = Key(sk.verifying_key());
        let effective: BTreeSet<RecordId> = view
            .epochs
            .values()
            .flat_map(|m| m.keys().copied())
            .collect();
        let bodies: BTreeMap<
            RecordId,
            (&BTreeMap<Key, WrappedKey>, &BTreeMap<RecordId, SealedBox>),
        > = state
            .records()
            .iter()
            .filter(|(id, _)| effective.contains(id))
            .filter_map(|(id, r)| match &r.body {
                IndexBody::KeyEpoch { wraps, chain, .. } => Some((*id, (wraps, chain))),
                _ => None,
            })
            .collect();
        let mut keys: BTreeMap<RecordId, EpochKey> = BTreeMap::new();
        for (id, (wraps, _)) in &bodies {
            if let Some(k) = wraps.get(&me).and_then(|w| unwrap(w, sk)) {
                keys.insert(*id, k);
            }
        }
        let mut todo: Vec<RecordId> = keys.keys().copied().collect();
        while let Some(id) = todo.pop() {
            let Some((_, chain)) = bodies.get(&id) else {
                continue;
            };
            let k = keys[&id];
            for (prev, sealed) in chain.iter() {
                if keys.contains_key(prev) {
                    continue;
                }
                if let Some(bytes) = open(&k, sealed) {
                    if let Ok(pk) = <EpochKey>::try_from(bytes.as_slice()) {
                        keys.insert(*prev, pk);
                        todo.push(*prev);
                    }
                }
            }
        }
        Keyring { keys }
    }

    pub fn get(&self, epoch: &RecordId) -> Option<&EpochKey> {
        self.keys.get(epoch)
    }
}
