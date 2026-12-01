//! Phase 6: archivist grants and revocations in the board index. The
//! records' golden vectors, who they count for, and order independence.

mod util;

use std::collections::BTreeSet;

use freetalk_index_core::{ArchiveHead, IndexBody, IndexRecord, IndexState, Key, Reason, RecordId};
use proptest::prelude::*;
use util::*;

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn golden_grant() -> IndexRecord {
    let owner = sk(1);
    IndexRecord::sign(
        &owner.verifying_key(),
        [RecordId([7; 32])].into(),
        IndexBody::ArchivistGrant {
            key: Key(sk(2).verifying_key()),
        },
        &owner,
    )
    .unwrap()
}

fn golden_revoke() -> IndexRecord {
    let owner = sk(1);
    IndexRecord::sign(
        &owner.verifying_key(),
        [RecordId([7; 32])].into(),
        IndexBody::ArchivistRevoke {
            grant: RecordId([8; 32]),
            frontier: [ArchiveHead {
                category: Some(cat(5)),
                segment: 1,
                batch: RecordId([9; 32]),
            }]
            .into(),
        },
        &owner,
    )
    .unwrap()
}

/// Appended as the last body variants: the earlier vectors in
/// `golden_test.rs` are unchanged, these pin the new ones.
#[test]
fn archivist_records_golden_vectors() {
    let g = golden_grant();
    assert_eq!(hex(&g.encode()), "a467706172656e74738158200707070707070707070707070707070707070707070707070707070707070707667369676e657258208a88e3dd7409f195fd52db2d3cba5d72ca6709bf1d94121bf3748801b40f6f5c64626f6479a16e4172636869766973744772616e74a1636b657958208139770ea87d175f56a35466c34c7ecccb8d8a91b4ee37a25df60f5b8fc9b394697369676e617475726558405958514dea7451d551b53ddb2e37c45e2451d7e6ee0b479dfa0bd3c273ee1a2808fc1c6acc17cb2ffa2b741e6fbf6a53904bd9ecb2bc7974a0fbbf294b90270f");
    assert_eq!(
        hex(&g.id().0),
        "e26cecf9f0077df77eb92222222dc7d90c7f1ca915ba92969837582b91a189db"
    );
    let r = golden_revoke();
    assert_eq!(hex(&r.encode()), "a467706172656e74738158200707070707070707070707070707070707070707070707070707070707070707667369676e657258208a88e3dd7409f195fd52db2d3cba5d72ca6709bf1d94121bf3748801b40f6f5c64626f6479a16f4172636869766973745265766f6b65a2656772616e74582008080808080808080808080808080808080808080808080808080808080808086866726f6e7469657281a36863617465676f727905677365676d656e740165626174636858200909090909090909090909090909090909090909090909090909090909090909697369676e6174757265584063c92f3c46677d70d5fe1f84156858185616db42fe20cc4526130cf3d131cfdf11a071d5091166d38762ee15bc515308ae3da6902cc61a8cc0b747ce21d6c80d");
    let back: IndexRecord = ciborium::de::from_reader(&r.encode()[..]).unwrap();
    assert_eq!(back, r);
    assert_eq!(back.id(), r.id());
}

#[test]
fn only_the_owners_archivist_records_count() {
    let (owner, admin, other) = (sk(1), sk(2), sk(3));
    let mut p = Peer::new(&owner);
    p.write(&owner, IndexBody::AdminAdd { key: key(&admin) });
    let grant = p.write(&owner, IndexBody::ArchivistGrant { key: key(&admin) });
    // An admin naming another archivist is held and ignored.
    let by_admin = p.write(&admin, IndexBody::ArchivistGrant { key: key(&other) });
    let v = p.state.materialize(&owner.verifying_key());
    assert_eq!(v.archivists.len(), 1);
    assert_eq!(v.archivist_grant(&key(&admin)), Some(grant.id()));
    assert_eq!(v.archivist_grant(&key(&other)), None);
    assert_eq!(v.ignored.get(&by_admin.id()), Some(&Reason::NotAuthorized));
    // The owner revokes: the grant stays listed, revoked.
    let revoke = p.write(
        &owner,
        IndexBody::ArchivistRevoke {
            grant: grant.id(),
            frontier: BTreeSet::new(),
        },
    );
    let v = p.state.materialize(&owner.verifying_key());
    assert_eq!(v.archivists[&grant.id()].revoked, [revoke.id()].into());
    assert_eq!(v.archivist_grant(&key(&admin)), None);
    // A new grant restores the key.
    let again = p.write(&owner, IndexBody::ArchivistGrant { key: key(&admin) });
    let v = p.state.materialize(&owner.verifying_key());
    assert_eq!(v.archivist_grant(&key(&admin)), Some(again.id()));
}

#[test]
fn a_frontier_over_the_limit_is_malformed() {
    let owner = sk(1);
    let frontier: BTreeSet<ArchiveHead> = (0..1025u32)
        .map(|n| ArchiveHead {
            category: None,
            segment: n,
            batch: RecordId([1; 32]),
        })
        .collect();
    assert!(IndexRecord::sign(
        &owner.verifying_key(),
        BTreeSet::new(),
        IndexBody::ArchivistRevoke {
            grant: RecordId([2; 32]),
            frontier,
        },
        &owner,
    )
    .is_err());
}

proptest! {
    /// Any delivery order of the same records gives the same view.
    #[test]
    fn archivist_view_is_order_independent(seed in any::<u64>()) {
        let (owner, a, b) = (sk(1), sk(2), sk(3));
        let mut p = Peer::new(&owner);
        p.write(&owner, IndexBody::AdminAdd { key: key(&a) });
        let ga = p.write(&owner, IndexBody::ArchivistGrant { key: key(&a) });
        p.write(&owner, IndexBody::ArchivistGrant { key: key(&b) });
        p.write(&a, IndexBody::ArchivistGrant { key: key(&b) });
        p.write(&owner, IndexBody::ArchivistRevoke { grant: ga.id(), frontier: BTreeSet::new() });
        let mut recs: Vec<IndexRecord> = p.state.records().values().cloned().collect();
        let mut rng = Rng(seed | 1);
        for i in (1..recs.len()).rev() {
            let j = (rng.next() as usize) % (i + 1);
            recs.swap(i, j);
        }
        let mut s = IndexState::default();
        for r in recs.iter().cycle().take(recs.len() * recs.len()) {
            let _ = s.apply_delta(&owner.verifying_key(), &freetalk_index_core::IndexDelta { records: vec![r.clone()] });
        }
        prop_assert_eq!(s.materialize(&owner.verifying_key()), p.state.materialize(&owner.verifying_key()));
    }
}
