#![allow(dead_code)]

use std::collections::BTreeSet;

use ed25519_dalek::{SigningKey, VerifyingKey};
use freenet_scaffold::util::FastHash;
use freetalk_index_core::{
    AuthorityView, IndexBody, IndexDelta, IndexRecord, IndexState, Key, RecordId,
};
use river_core::room_state::content::CategoryContentV1;
use river_core::room_state::message::MessageId;

pub fn sk(n: u8) -> SigningKey {
    SigningKey::from_bytes(&[n; 32])
}

pub fn key(s: &SigningKey) -> Key {
    Key(s.verifying_key())
}

pub fn cat(n: i64) -> MessageId {
    MessageId(FastHash(n))
}

pub fn content(name: &str) -> CategoryContentV1 {
    CategoryContentV1::new(name.into(), None, "#6366f1".into())
}

/// One peer's copy of a board index.
#[derive(Clone)]
pub struct Peer {
    pub owner: VerifyingKey,
    pub state: IndexState,
}

impl Peer {
    pub fn new(owner: &SigningKey) -> Self {
        Peer {
            owner: owner.verifying_key(),
            state: IndexState::default(),
        }
    }

    /// Signs `body` on `parents`, without applying it.
    pub fn sign_on(
        &self,
        signer: &SigningKey,
        parents: BTreeSet<RecordId>,
        body: IndexBody,
    ) -> IndexRecord {
        IndexRecord::sign(&self.owner, parents, body, signer).unwrap()
    }

    /// Writes `body` on this peer's heads and applies it.
    /// Folds first when the heads outnumber one record's parents.
    pub fn write(&mut self, signer: &SigningKey, body: IndexBody) -> IndexRecord {
        let rs = self.state.sign_next(&self.owner, body, signer).unwrap();
        self.apply(&rs);
        rs.last().unwrap().clone()
    }

    pub fn apply(&mut self, records: &[IndexRecord]) {
        self.state
            .apply_delta(
                &self.owner,
                &IndexDelta {
                    records: records.to_vec(),
                },
            )
            .unwrap();
    }

    pub fn holds(&self, r: &IndexRecord) -> bool {
        self.state.records().contains_key(&r.id())
    }

    pub fn view(&self) -> AuthorityView {
        self.state.materialize(&self.owner)
    }

    /// Delta rounds from `from` until nothing is missing.
    pub fn sync_from(&mut self, from: &IndexState) {
        for _ in 0..1000 {
            match from.delta(&self.state.summarize()) {
                Some(d) => {
                    let before = self.state.clone();
                    self.state.apply_delta(&self.owner, &d).unwrap();
                    if before == self.state {
                        return;
                    }
                }
                None => return,
            }
        }
        panic!("sync did not converge");
    }
}

/// xorshift64*, for deterministic shuffles from a proptest seed.
pub struct Rng(pub u64);

impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }
    pub fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    pub fn shuffle<T>(&mut self, v: &mut [T]) {
        for i in (1..v.len()).rev() {
            v.swap(i, self.below(i + 1));
        }
    }
}
