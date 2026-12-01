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

fn decode(bytes: &[u8]) -> IndexRecord {
    ciborium::de::from_reader(bytes).unwrap()
}

fn golden_category(layout: Option<freetalk_index_core::CategoryLayout>) -> IndexRecord {
    let owner = sk(1);
    let mut c = river_core::room_state::content::CategoryContentV1::new(
        "General".into(),
        Some("Anything".into()),
        "#6366f1".into(),
    );
    c.parent_category_id = Some(cat(5));
    IndexRecord::sign(
        &owner.verifying_key(),
        [RecordId([7; 32])].into(),
        IndexBody::Category {
            category: cat(9),
            content: Some(c),
            layout,
            sealed: None,
        },
        &owner,
    )
    .unwrap()
}

/// Phase 1c appended `layout` to the category record. Without one, a record
/// must encode (and so sign and hash) exactly as phase 0 wrote it: the
/// expected bytes and id were produced by the phase 0 code, before the field
/// existed. An empty layout is a different record (it encodes the field):
/// the UI's writer reads `None` as "keep the current layout" and an empty one
/// as "clear it".
#[test]
fn a_category_without_layout_encodes_as_phase_0_did() {
    let r = golden_category(None);
    assert_eq!(hex(&r.encode()), "a467706172656e74738158200707070707070707070707070707070707070707070707070707070707070707667369676e657258208a88e3dd7409f195fd52db2d3cba5d72ca6709bf1d94121bf3748801b40f6f5c64626f6479a16843617465676f7279a26863617465676f72790967636f6e74656e74a5646e616d656747656e6572616c6b6465736372697074696f6e68416e797468696e676469636f6ef665636f6c6f72672336333636663172706172656e745f63617465676f72795f696405697369676e6174757265584092f7289bb20eaf2539c65a8eb8d2e6cf54fe651ec55e3960cefe188945b0a975dfab50d62139d928a4ee21c35bc71a0a73f254e3d55b3838f7bd18f528b5900c");
    assert_eq!(
        hex(&r.id().0),
        "159bdd2d1b9bfbd8855fd2442888c9549081b093913a5d87fed54e934034048a"
    );
}

/// A layout round-trips, leaves out its empty fields, and a phase 0 record
/// decodes with no layout (ignore, don't reject).
#[test]
fn a_category_layout_round_trips_and_leaves_out_empty_fields() {
    use freetalk_index_core::CategoryLayout;
    let layout = CategoryLayout {
        group: Some(cat(3)),
        order: Some(-2),
        is_group: false,
        moderated: false,
    };
    let r = golden_category(Some(layout.clone()));
    let back = decode(&r.encode());
    assert_eq!(back, r);
    let IndexBody::Category { layout: got, .. } = &back.body else {
        panic!("a category record")
    };
    assert_eq!(got.as_ref(), Some(&layout));
    // Only `order` set: neither `group` nor `is_group` is written.
    let only_order = golden_category(Some(CategoryLayout {
        order: Some(1),
        ..Default::default()
    }));
    let bytes = only_order.encode();
    let has = |needle: &str| bytes.windows(needle.len()).any(|w| w == needle.as_bytes());
    assert!(has("order") && has("layout"));
    assert!(!has("group"), "neither group nor is_group");
    let old = golden_category(None);
    let IndexBody::Category { layout, .. } = decode(&old.encode()).body else {
        panic!("a category record")
    };
    assert_eq!(layout, None);
}

fn golden_moderation() -> IndexRecord {
    use freetalk_index_core::{ModAction, ModReason, ReasonCode};
    let owner = sk(1);
    IndexRecord::sign(
        &owner.verifying_key(),
        [RecordId([7; 32])].into(),
        IndexBody::Moderate {
            action: ModAction::Close {
                post: cat(9),
                frontier: [cat(10), cat(11)].into(),
                pages: Default::default(),
            },
            reason: ModReason::new(ReasonCode::Resolved, ""),
        },
        &owner,
    )
    .unwrap()
}

/// Phase 2's moderation record: appended as the last body variant, its
/// reason text left out when empty. Pins its encoding and id; the records
/// before it keep theirs (the vectors above were produced before it existed).
#[test]
fn moderation_record_golden_vector() {
    let r = golden_moderation();
    let bytes = r.encode();
    assert_eq!(hex(&bytes), "a467706172656e74738158200707070707070707070707070707070707070707070707070707070707070707667369676e657258208a88e3dd7409f195fd52db2d3cba5d72ca6709bf1d94121bf3748801b40f6f5c64626f6479a1684d6f646572617465a266616374696f6ea165436c6f7365a264706f7374096866726f6e74696572820a0b66726561736f6ea164636f6465685265736f6c766564697369676e61747572655840fc7f90e5538b9d0f1315a4c9617b51d2cfc5161adbde44196693bd3d3abd3949f1c042dff1b68f66b0e49d7b91a3e78644563de3e7c1c2c88825be4cc3899e05");
    assert_eq!(
        hex(&r.id().0),
        "b2c60becc07a1fbcf4d328767c2c0f4c22a3679c20ae569f9864dbc0dd243a14"
    );
    assert!(
        !bytes.windows(4).any(|w| w == b"text"),
        "empty reason text left out"
    );
    assert_eq!(decode(&bytes), r);
}
