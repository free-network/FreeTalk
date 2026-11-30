//! Wire format pins (`contract-summary-determinism.md`): one fixed input,
//! one expected id, one expected encoding. A change here changes every
//! record id and the contract key: it needs a new `protocol`.

mod util;

use std::collections::BTreeSet;

use freetalk_index_core::{IndexBody, IndexRecord, IndexState, IndexSummary, Key, RecordId};
use util::*;

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn golden_record() -> IndexRecord {
    let owner = sk(1);
    IndexRecord::sign(
        &owner.verifying_key(),
        [RecordId([7; 32])].into(),
        IndexBody::AdminAdd {
            key: Key(sk(2).verifying_key()),
        },
        &owner,
    )
    .unwrap()
}

#[test]
fn record_id_and_encoding_golden_vector() {
    let r = golden_record();
    assert_eq!(hex(&r.encode()), "a467706172656e74738158200707070707070707070707070707070707070707070707070707070707070707667369676e657258208a88e3dd7409f195fd52db2d3cba5d72ca6709bf1d94121bf3748801b40f6f5c64626f6479a16841646d696e416464a1636b657958208139770ea87d175f56a35466c34c7ecccb8d8a91b4ee37a25df60f5b8fc9b394697369676e61747572655840e22d4af46d00691a3ab76dbedfcf2dbb0b2f813dfc7e001f9c9f546cbdc0a22dde8bc60a2a73da54ae14899721c7cbc0a5dc24684200d0410beb2c95aeae4808");
    assert_eq!(
        hex(&r.id().0),
        "7b84b47235c3554fb9db52967eda7923f8d62ba3b38fa575724ad80ad7fda1ab"
    );
}

#[test]
fn summary_encoding_golden_vector() {
    let owner = sk(1);
    let first = IndexRecord::sign(
        &owner.verifying_key(),
        BTreeSet::new(),
        IndexBody::AdminAdd {
            key: Key(sk(2).verifying_key()),
        },
        &owner,
    )
    .unwrap();
    let s = IndexState::from_records(&owner.verifying_key(), [first, golden_record()]).unwrap();
    let summary = s.summarize();
    assert_eq!(
        summary.pending.len(),
        1,
        "the golden record's parent is absent"
    );
    let mut out = Vec::new();
    ciborium::ser::into_writer(&summary, &mut out).unwrap();
    assert_eq!(hex(&out), "a26568656164738158207ff56dce772decd6ede758e60c730adc8437a3a0187a0102eb27bc83cabbd5ce6770656e64696e678158207b84b47235c3554fb9db52967eda7923f8d62ba3b38fa575724ad80ad7fda1ab");
    // A record id is a 34-byte CBOR byte string, not a 32-element array.
    let mut id = Vec::new();
    ciborium::ser::into_writer(&RecordId([0xff; 32]), &mut id).unwrap();
    assert_eq!(id.len(), 34);
    let empty: IndexSummary = Default::default();
    let mut out = Vec::new();
    ciborium::ser::into_writer(&empty, &mut out).unwrap();
    assert_eq!(hex(&out), "a2656865616473806770656e64696e6780");
}
