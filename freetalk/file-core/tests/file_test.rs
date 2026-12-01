//! File contract rules: self-authorization by hash, merge laws, deltas,
//! sealing, references and the example files.

use std::collections::BTreeMap;

use freetalk_file_core::client::{assemble, build_public, build_sealed, OpenError};
use freetalk_file_core::media::{examples, is_heic, sniff, split_refs, strip_gif, FileRef};
use freetalk_file_core::{
    Bytes, FileDelta, FileError, FileParamsV1, FileState, FileSummary, Genesis, Hash32, CHUNK_SIZE,
    MAX_FILE_BYTES, MIME_TYPES,
};
use proptest::prelude::*;

fn params(s: &FileState) -> FileParamsV1 {
    FileParamsV1::new(s.genesis.as_ref().unwrap().id())
}

fn noise(n: usize, seed: u8) -> Vec<u8> {
    let mut v = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut x = seed as u32 | 1;
    while v.len() < n {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        v.push(x as u8);
    }
    v
}

fn no_secret(_: u32) -> Option<[u8; 32]> {
    None
}

#[test]
fn a_public_file_round_trips_and_validates() {
    for (bytes, mime) in [
        (examples::PNG, "image/png"),
        (examples::JPEG, "image/jpeg"),
        (examples::WEBP, "image/webp"),
        (examples::GIF, "image/gif"),
        (examples::NOISE_PNG, "image/png"),
    ] {
        let s = build_public(bytes).unwrap();
        let g = s.genesis.as_ref().unwrap();
        assert_eq!(g.mime, mime);
        assert_eq!(g.size, bytes.len() as u64);
        let p = params(&s);
        assert_eq!(FileState::validate(&p, &s.encode()).unwrap(), s);
        assert_eq!(assemble(&s, &no_secret).unwrap(), (bytes.to_vec(), mime));
    }
    assert_eq!(build_public(examples::NOISE_PNG).unwrap().chunks.len(), 2);
}

#[test]
fn identical_uploads_collapse_to_one_key() {
    let a = build_public(examples::PNG).unwrap();
    let b = build_public(examples::PNG).unwrap();
    assert_eq!(params(&a), params(&b));
    assert_eq!(a.encode(), b.encode());
    let s = [9u8; 32];
    let a = build_sealed(examples::PNG, 3, &s).unwrap();
    let b = build_sealed(examples::PNG, 3, &s).unwrap();
    assert_eq!(
        params(&a),
        params(&b),
        "deterministic sealing collapses too"
    );
    // Another room (secret) or version is another file.
    assert_ne!(
        params(&a),
        params(&build_sealed(examples::PNG, 3, &[8; 32]).unwrap())
    );
    assert_ne!(
        params(&a),
        params(&build_sealed(examples::PNG, 4, &s).unwrap())
    );
}

#[test]
fn a_sealed_file_hides_its_content_identity() {
    let secret = [7u8; 32];
    let s = build_sealed(examples::JPEG, 2, &secret).unwrap();
    let g = s.genesis.as_ref().unwrap();
    assert!(g.mime.is_empty());
    assert_eq!(g.sealed, Some(2));
    assert_ne!(g.content_hash, Hash32::of(examples::JPEG));
    let public = build_public(examples::JPEG).unwrap();
    assert_ne!(params(&s), params(&public));
    // The plaintext appears nowhere in the stored bytes.
    let enc = s.encode();
    assert!(!enc
        .windows(64)
        .any(|w| examples::JPEG.windows(64).next() == Some(w)));
    FileState::validate(&params(&s), &enc).unwrap();
    assert_eq!(
        assemble(&s, &|v| (v == 2).then_some(secret)).unwrap(),
        (examples::JPEG.to_vec(), "image/jpeg")
    );
    assert_eq!(
        assemble(&s, &no_secret),
        Err(OpenError::NoSecret { version: 2 })
    );
    assert_eq!(
        assemble(&s, &|_| Some([1; 32])),
        Err(OpenError::Corrupt),
        "the wrong secret does not open it"
    );
}

#[test]
fn caps_and_formats() {
    let max = examples::max_size_png();
    assert_eq!(max.len() as u64, MAX_FILE_BYTES);
    assert_eq!(sniff(&max), Some("image/png"));
    let s = build_public(&max).unwrap();
    assert_eq!(s.chunks.len() as u64, MAX_FILE_BYTES / CHUNK_SIZE as u64);
    FileState::validate(&params(&s), &s.encode()).unwrap();
    let mut over = max.clone();
    over.push(0);
    assert_eq!(
        build_public(&over),
        Err(OpenError::TooLarge {
            size: MAX_FILE_BYTES + 1
        })
    );
    assert_eq!(build_public(b""), Err(OpenError::Empty));
    assert_eq!(
        build_public(b"<svg onload=alert(1)>"),
        Err(OpenError::Unsupported)
    );
    assert!(is_heic(b"\0\0\0\x18ftypheic\0\0\0\0"));
    assert!(!is_heic(examples::PNG));
    // A genesis checks its own shape.
    let g = s.genesis.clone().unwrap();
    for bad in [
        Genesis {
            mime: "image/svg+xml".into(),
            ..g.clone()
        },
        Genesis {
            chunk_count: g.chunk_count + 1,
            ..g.clone()
        },
        Genesis {
            chunk_size: 100,
            ..g.clone()
        },
        Genesis {
            size: MAX_FILE_BYTES + 1,
            ..g.clone()
        },
        Genesis {
            sealed: Some(1),
            ..g.clone()
        },
    ] {
        assert!(bad.check().is_err(), "{bad:?}");
    }
    assert_eq!(MIME_TYPES.len(), 4);
}

#[test]
fn wrong_bytes_are_refused_and_orphan_chunks_wait() {
    let s = build_public(examples::NOISE_PNG).unwrap();
    let p = params(&s);
    // A chunk that does not hash to its entry.
    let mut bad = s.clone();
    bad.chunks.get_mut(&0).unwrap().0[5] ^= 1;
    assert!(matches!(
        FileState::validate(&p, &bad.encode()),
        Err(FileError::WrongHash(_))
    ));
    let mut held = FileState::default();
    assert!(held.merge(&p, &bad).is_err());
    assert_eq!(held, FileState::default(), "all or nothing");
    // Another file's genesis.
    let other = build_public(examples::PNG).unwrap();
    assert!(held.merge(&p, &other).is_err());
    assert!(FileState::validate(&p, &other.encode()).is_err());
    // Chunks without their genesis are skipped, not refused.
    let orphan = FileDelta {
        genesis: None,
        chunks: s.chunks.clone(),
    };
    held.apply_delta(&p, &orphan).unwrap();
    assert_eq!(held, FileState::default());
    // A state with chunks but no genesis is not valid.
    let no_genesis = FileState {
        genesis: None,
        chunks: s.chunks.clone(),
    };
    assert!(FileState::validate(&p, &no_genesis.encode()).is_err());
    // Not canonical.
    let mut enc = s.encode();
    enc.push(0);
    assert!(FileState::validate(&p, &enc).is_err());
    // Another protocol.
    let p2 = FileParamsV1 { protocol: 2, ..p };
    assert!(FileState::validate(&p2, &s.encode()).is_err());
}

#[test]
fn a_partial_file_says_what_it_lacks() {
    let s = build_public(examples::NOISE_PNG).unwrap();
    let mut partial = s.clone();
    partial.chunks.remove(&1);
    FileState::validate(&params(&s), &partial.encode()).unwrap();
    assert_eq!(partial.progress(), Some((1, 2)));
    assert_eq!(
        assemble(&partial, &no_secret),
        Err(OpenError::Missing { have: 1, need: 2 })
    );
    assert_eq!(
        assemble(&FileState::default(), &no_secret),
        Err(OpenError::NoGenesis)
    );
}

#[test]
fn deltas_converge_in_bounded_rounds() {
    let max = examples::max_size_png();
    let full = build_public(&max).unwrap();
    let p = params(&full);
    let mut held = FileState::default();
    let mut rounds = 0;
    while let Some(d) = full.delta(&held.summarize()) {
        assert!(d.chunks.values().map(|c| c.0.len()).sum::<usize>() <= 1024 * 1024);
        held.apply_delta(&p, &d).unwrap();
        FileState::validate(&p, &held.encode()).unwrap();
        rounds += 1;
        assert!(rounds < 10);
    }
    assert_eq!(held, full);
    assert_eq!(rounds, 4);
    assert_eq!(FileState::default().delta(&FileSummary::default()), None);
}

#[test]
fn golden_vectors() {
    // A fixed public file: its genesis bytes, id and state encoding are wire
    // format. A change here moves every file to a new key.
    let s = build_public(examples::PNG).unwrap();
    let g = s.genesis.as_ref().unwrap();
    let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
    assert_eq!(hex(&g.encode()), GOLDEN_GENESIS);
    assert_eq!(g.id().to_base58(), GOLDEN_ID);
    assert_eq!(
        hex(&FileState::default().summarize().encode_summary()),
        "a26767656e65736973f4666368756e6b7380"
    );
    let p = FileParamsV1::new(g.id());
    assert_eq!(hex(&p.encode())[..30], *"a26870726f746f636f6c016466696c");
    // A sealed file's genesis, with fixed secret and version.
    let sealed = build_sealed(examples::PNG, 1, &[42; 32]).unwrap();
    assert_eq!(
        sealed.genesis.as_ref().unwrap().id().to_base58(),
        GOLDEN_SEALED_ID
    );
}

trait EncodeSummary {
    fn encode_summary(&self) -> Vec<u8>;
}
impl EncodeSummary for FileSummary {
    fn encode_summary(&self) -> Vec<u8> {
        freetalk_file_core::encode(self)
    }
}

const GOLDEN_GENESIS: &str = "a7646d696d6569696d6167652f706e676473697a651901766a6368756e6b5f73697a651a000100006b6368756e6b5f636f756e74016c636f6e74656e745f6861736858204bdbd1965c9e0820384a60b96ac94bcf7ec0a3bfe860c3c5f1a6da49b750bccf6c6368756e6b5f6861736865738158204bdbd1965c9e0820384a60b96ac94bcf7ec0a3bfe860c3c5f1a6da49b750bccf667365616c6564f6";
const GOLDEN_ID: &str = "7HTPsU77p3poAneY8oJVRxuRKbQ1PGnpNpL6aoh2stfD";
const GOLDEN_SEALED_ID: &str = "Hzg5wLKctt223SNwhk8odsqMvwpx8A9yXsgzGHjFfJAs";

#[test]
fn base58_round_trips() {
    for b in [[0u8; 32], [255u8; 32], *blake3::hash(b"x").as_bytes()] {
        let h = Hash32(b);
        assert_eq!(Hash32::from_base58(&h.to_base58()), Some(h));
    }
    assert_eq!(Hash32::from_base58("0OIl"), None);
    assert_eq!(Hash32::from_base58("abc"), None, "not 32 bytes");
}

#[test]
fn references_come_out_of_the_text() {
    let a = build_public(examples::PNG).unwrap().genesis.unwrap().id();
    let t = build_public(examples::GIF).unwrap().genesis.unwrap().id();
    let r = FileRef {
        alt: "A [sunset]\nover the sea".into(),
        file: a,
        thumb: Some(t),
    };
    let md = r.to_markdown();
    let text = format!(
        "Look:\n\n{md}\n\nNice, right? ![x](https://example.com/a.png) and ![y](freetalk-file:bad)"
    );
    let (rest, refs) = split_refs(&text);
    assert_eq!(refs.len(), 1);
    assert_eq!(refs[0].file, a);
    assert_eq!(refs[0].thumb, Some(t));
    assert_eq!(refs[0].alt, "A  sunset  over the sea");
    assert!(rest.contains("![x](https://example.com/a.png)"), "{rest}");
    assert!(rest.contains("![y](freetalk-file:bad)"), "{rest}");
    assert!(!rest.contains("freetalk-file:".to_string().as_str()) || rest.contains("bad"));
    assert_eq!(rest.matches("\n\n\n").count(), 0);
    let plain = "no refs ![here";
    assert_eq!(split_refs(plain), (plain.to_string(), vec![]));
}

#[test]
fn gif_metadata_is_stripped_and_frames_kept() {
    // The example with a comment and an XMP-like application extension added.
    let g = examples::GIF;
    let mut with = g[..13].to_vec();
    let gct = 3usize << ((g[10] & 7) + 1);
    with.extend_from_slice(&g[13..13 + gct]);
    with.extend_from_slice(&[0x21, 0xfe, 5]);
    with.extend_from_slice(b"hello");
    with.push(0);
    with.extend_from_slice(&[0x21, 0xff, 11]);
    with.extend_from_slice(b"XMP DataXMP");
    with.extend_from_slice(&[3, b'a', b'b', b'c', 0]);
    with.extend_from_slice(&g[13 + gct..]);
    let stripped = strip_gif(&with).unwrap();
    assert_eq!(stripped, strip_gif(g).unwrap());
    assert!(!stripped.windows(5).any(|w| w == b"hello"));
    assert!(
        stripped.windows(11).any(|w| w == b"NETSCAPE2.0"),
        "loop kept"
    );
    assert_eq!(stripped.iter().filter(|&&b| b == 0x2c).count() >= 2, true);
    assert_eq!(strip_gif(examples::PNG), None);
    assert_eq!(strip_gif(&g[..20]), None);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]
    /// Any partition of a file's chunks into replicas, merged in any order
    /// and grouping, gives the same bytes; merging is idempotent.
    #[test]
    fn merge_laws(assign in prop::collection::vec(0u8..3, 9), order in Just(()).prop_perturb(|_, mut rng| {
        let mut v: Vec<usize> = (0..3).collect();
        for i in (1..v.len()).rev() { v.swap(i, (rng.next_u32() as usize) % (i + 1)); }
        v
    }), genesis_where in 0u8..3) {
        let bytes = noise(8 * CHUNK_SIZE as usize + 17, 5);
        let full = build_public(&bytes).unwrap();
        let p = params(&full);
        let mut replicas = vec![FileState::default(); 3];
        for (i, c) in &full.chunks {
            let r = &mut replicas[assign[*i as usize] as usize];
            r.chunks.insert(*i, c.clone());
        }
        for (k, r) in replicas.iter_mut().enumerate() {
            // Every replica that holds chunks holds the genesis; one more may.
            if !r.chunks.is_empty() || k as u8 == genesis_where {
                r.genesis = full.genesis.clone();
            }
        }
        let mut a = FileState::default();
        for &k in &order { a.merge(&p, &replicas[k]).unwrap(); }
        let mut b = FileState::default();
        for k in (0..3).rev() { b.merge(&p, &replicas[k]).unwrap(); }
        prop_assert_eq!(a.encode(), full.encode());
        prop_assert_eq!(b.encode(), full.encode());
        // Associativity: (r0 + r1) + r2 == r0 + (r1 + r2).
        let mut l = replicas[0].clone(); l.merge(&p, &replicas[1]).unwrap(); l.merge(&p, &replicas[2]).unwrap();
        let mut r12 = replicas[1].clone(); r12.merge(&p, &replicas[2]).unwrap();
        let mut r = replicas[0].clone(); r.merge(&p, &r12).unwrap();
        prop_assert_eq!(&l, &r);
        let mut again = l.clone(); again.merge(&p, &l).unwrap();
        prop_assert_eq!(&again, &l);
        // Summary/delta sync from any replica reaches the full state.
        let mut s = replicas[order[0]].clone();
        let mut n = 0;
        while let Some(d) = a.delta(&s.summarize()) {
            s.apply_delta(&p, &d).unwrap();
            let d2 = d.clone();
            s.apply_delta(&p, &d2).unwrap();
            n += 1; prop_assert!(n < 20);
        }
        prop_assert_eq!(s, full);
        let _ = BTreeMap::<u32, Bytes>::new();
    }
}
