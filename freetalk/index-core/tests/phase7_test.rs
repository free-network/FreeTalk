//! Phase 7: the owner's public-uploads switch and the file denylist. The
//! records' golden vectors, who they count for, supersession, and order
//! independence.

mod util;

use std::collections::BTreeSet;

use freetalk_index_core::{
    IndexBody, IndexDelta, IndexRecord, IndexState, ModReason, Power, Principal, Reason,
    ReasonCode, RecordId,
};
use proptest::prelude::*;
use util::*;

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn golden(body: IndexBody) -> IndexRecord {
    let owner = sk(1);
    IndexRecord::sign(
        &owner.verifying_key(),
        [RecordId([7; 32])].into(),
        body,
        &owner,
    )
    .unwrap()
}

/// Appended as the last body variants: the earlier vectors are unchanged
/// (`golden_test.rs`, `phase6_test.rs`), these pin the new ones.
#[test]
fn file_records_golden_vectors() {
    let p = golden(IndexBody::FilePolicy {
        public_uploads: true,
    });
    assert_eq!(hex(&p.encode()), GOLDEN_POLICY);
    let d = golden(IndexBody::FileDeny {
        file: RecordId([3; 32]),
        denied: true,
        reason: ModReason::new(ReasonCode::Illegal, "takedown request"),
    });
    assert_eq!(hex(&d.encode()), GOLDEN_DENY);
    let back: IndexRecord = ciborium::de::from_reader(&d.encode()[..]).unwrap();
    assert_eq!(back, d);
    assert_eq!(back.id(), d.id());
}

const GOLDEN_POLICY: &str = "a467706172656e74738158200707070707070707070707070707070707070707070707070707070707070707667369676e657258208a88e3dd7409f195fd52db2d3cba5d72ca6709bf1d94121bf3748801b40f6f5c64626f6479a16a46696c65506f6c696379a16e7075626c69635f75706c6f616473f5697369676e6174757265584098abf58911acc95023867f5c8314360f4aee65fd5fe1c0a4420548c03997372bd0888a002b5ebb28e5ec40300c931d58d1e63e7f2d982f4650af4c6ae9164c00";
const GOLDEN_DENY: &str = "a467706172656e74738158200707070707070707070707070707070707070707070707070707070707070707667369676e657258208a88e3dd7409f195fd52db2d3cba5d72ca6709bf1d94121bf3748801b40f6f5c64626f6479a16846696c6544656e79a36466696c65582003030303030303030303030303030303030303030303030303030303030303036664656e696564f566726561736f6ea264636f646567496c6c6567616c64746578747074616b65646f776e2072657175657374697369676e61747572655840c7a71a04247c2741e804a9052b06dc7185b2edf0caf93e6053c637fb18b48cc411adda1424ff8fdebc6a0a9a0b6101d50cd660a887578b6d67a13f3d2f0b8a0e";

fn deny(file: u8, denied: bool) -> IndexBody {
    IndexBody::FileDeny {
        file: RecordId([file; 32]),
        denied,
        reason: ModReason::new(ReasonCode::Abuse, ""),
    }
}

fn grant(
    principal: &ed25519_dalek::SigningKey,
    power: Power,
    categories: BTreeSet<river_core::room_state::message::MessageId>,
) -> IndexBody {
    IndexBody::Grant {
        principal: Principal::Key(key(principal)),
        powers: [power].into(),
        categories,
    }
}

#[test]
fn only_the_owner_switches_public_uploads() {
    let (owner, admin) = (sk(1), sk(2));
    let mut p = Peer::new(&owner);
    assert!(!p.view().public_uploads, "off without a record");
    p.write(&owner, IndexBody::AdminAdd { key: key(&admin) });
    let by_admin = p.write(
        &admin,
        IndexBody::FilePolicy {
            public_uploads: true,
        },
    );
    let v = p.view();
    assert!(!v.public_uploads);
    assert_eq!(v.ignored.get(&by_admin.id()), Some(&Reason::NotAuthorized));
    p.write(
        &owner,
        IndexBody::FilePolicy {
            public_uploads: true,
        },
    );
    assert!(p.view().public_uploads);
    p.write(
        &owner,
        IndexBody::FilePolicy {
            public_uploads: false,
        },
    );
    assert!(!p.view().public_uploads, "a later record supersedes");
}

#[test]
fn denials_need_board_wide_retire_images() {
    let (owner, board_mod, cat_mod, member) = (sk(1), sk(2), sk(3), sk(4));
    let mut p = Peer::new(&owner);
    let g = p.write(
        &owner,
        grant(&board_mod, Power::RetireImages, BTreeSet::new()),
    );
    p.write(
        &owner,
        grant(&cat_mod, Power::RetireImages, [cat(5)].into()),
    );
    p.write(&owner, grant(&member, Power::AttachImages, BTreeSet::new()));
    let ok = p.write(&board_mod, deny(1, true));
    let scoped = p.write(&cat_mod, deny(2, true));
    let attacher = p.write(&member, deny(3, true));
    let v = p.view();
    assert_eq!(
        v.denied_files.keys().copied().collect::<Vec<_>>(),
        vec![RecordId([1; 32])]
    );
    assert_eq!(v.denied_files[&RecordId([1; 32])].record, ok.id());
    assert_eq!(
        v.ignored.get(&scoped.id()),
        Some(&Reason::MissingPower(Power::RetireImages)),
        "a category's moderator cannot deny a file: files are board-wide"
    );
    assert_eq!(
        v.ignored.get(&attacher.id()),
        Some(&Reason::MissingPower(Power::RetireImages))
    );
    // Allowed again by the owner: the later record supersedes.
    p.write(&owner, deny(1, false));
    assert!(p.view().denied_files.is_empty());
    // A revoked moderator's later denial is ignored; earlier ones stand.
    p.write(&board_mod, deny(4, true));
    p.write(
        &owner,
        IndexBody::GrantRevoke {
            grant: g.id(),
            frontier: freetalk_index_core::Frontier {
                entries: p
                    .state
                    .records()
                    .iter()
                    .filter(|(_, r)| r.signer == key(&board_mod))
                    .map(|(id, _)| *id)
                    .collect(),
                pages: BTreeSet::new(),
            },
        },
    );
    let late = p.write(&board_mod, deny(5, true));
    let v = p.view();
    assert!(v.denied_files.contains_key(&RecordId([4; 32])));
    assert_eq!(v.ignored.get(&late.id()), Some(&Reason::Revoked));
    // A reason longer than the limit is malformed.
    assert!(IndexRecord::sign(
        &owner.verifying_key(),
        BTreeSet::new(),
        IndexBody::FileDeny {
            file: RecordId([1; 32]),
            denied: true,
            reason: ModReason::new(ReasonCode::Other, "x".repeat(513)),
        },
        &owner,
    )
    .is_err());
}

#[test]
fn concurrent_denials_resolve_by_the_highest_id() {
    let (owner, a, b) = (sk(1), sk(2), sk(3));
    let mut p = Peer::new(&owner);
    p.write(&owner, grant(&a, Power::RetireImages, BTreeSet::new()));
    p.write(&owner, grant(&b, Power::RetireImages, BTreeSet::new()));
    let heads = p.state.heads();
    let ra = p.sign_on(&a, heads.clone(), deny(9, true));
    let rb = p.sign_on(&b, heads, deny(9, false));
    p.apply(&[ra.clone(), rb.clone()]);
    let denied = p.view().denied_files.contains_key(&RecordId([9; 32]));
    assert_eq!(denied, ra.id() > rb.id());
}

proptest! {
    /// Any delivery order of the same records gives the same view.
    #[test]
    fn file_view_is_order_independent(seed in any::<u64>()) {
        let (owner, a, b) = (sk(1), sk(2), sk(3));
        let mut p = Peer::new(&owner);
        p.write(&owner, IndexBody::AdminAdd { key: key(&a) });
        let gb = p.write(&owner, grant(&b, Power::RetireImages, BTreeSet::new()));
        p.write(&b, deny(1, true));
        p.write(&a, deny(2, true));
        p.write(&a, IndexBody::FilePolicy { public_uploads: true });
        p.write(&owner, IndexBody::FilePolicy { public_uploads: true });
        let heads = p.state.heads();
        let c1 = p.sign_on(&a, heads.clone(), deny(1, false));
        let c2 = p.sign_on(&b, heads, deny(3, true));
        p.apply(&[c1, c2]);
        p.write(&owner, IndexBody::GrantRevoke { grant: gb.id(), frontier: Default::default() });
        p.write(&b, deny(4, true));
        let mut recs: Vec<IndexRecord> = p.state.records().values().cloned().collect();
        let mut rng = Rng(seed | 1);
        rng.shuffle(&mut recs);
        let mut s = IndexState::default();
        for r in recs.iter().cycle().take(recs.len() * recs.len()) {
            let _ = s.apply_delta(&owner.verifying_key(), &IndexDelta { records: vec![r.clone()] });
        }
        prop_assert_eq!(s.materialize(&owner.verifying_key()), p.view());
        prop_assert_eq!(s.encode(), p.state.encode());
    }
}

#[test]
fn the_example_files_records() {
    let mut ex = freetalk_index_core::fixtures::example_index();
    let attacher = key(&sk(0x77));
    let f =
        freetalk_index_core::fixtures::add_example_files(&mut ex, &attacher, RecordId([0xD1; 32]));
    let v = ex.state.materialize(&ex.owner.verifying_key());
    assert!(v.has_power(&attacher, Power::AttachImages, Some(&cat(123))));
    assert!(v.denied_files.contains_key(&RecordId([0xD1; 32])));
    assert!(!v.public_uploads);
    assert_eq!(
        v.ignored.get(&f.ignored_policy),
        Some(&Reason::NotAuthorized)
    );
    assert!(!v.ignored.contains_key(&f.denial));
}
