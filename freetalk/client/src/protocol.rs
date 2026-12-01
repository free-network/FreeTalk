//! Which contract code serves a board's index and archives, and where each
//! lives. Every key derives from the board owner's key: nobody announces one.
//!
//! - [`index`]: the board index (`IndexParamsV1 { protocol, board_owner,
//!   category: None, segment: 0 }`, `docs/freetalk-plaza-port.md`, "Phase 0
//!   decisions"), code `ui/public/contracts/freetalk_index_contract.wasm`,
//!   earlier generations in `freetalk/index_contracts.toml`.
//! - [`archive`]: a board's archives (`ArchiveParamsV1 { protocol,
//!   board_owner, category, segment }`, phase 6), code
//!   `ui/public/contracts/freetalk_archive_contract.wasm`, earlier
//!   generations in `freetalk/archive_contracts.toml`.
//! - [`file`]: a file (an image, phase 7: `FileParamsV1 { protocol, file }`,
//!   the file's id being the hash of its genesis), code
//!   `ui/public/contracts/freetalk_file_contract.wasm`, earlier generations
//!   in `freetalk/file_contracts.toml`.
//!
//! The WASMs are built by `scripts/freetalk-sync-wasm.sh` in the generated
//! WASM commit (`freetalk-rebase` skill). A new WASM moves every index or
//! archive to a new key; a client finds the old ones by the listed code
//! hashes and copies them forward.

use ed25519_dalek::VerifyingKey;
use freenet_stdlib::prelude::{ContractKey, Parameters};

/// One earlier contract generation (`freetalk/index_contracts.toml`,
/// `freetalk/archive_contracts.toml`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LegacyGeneration {
    pub version: String,
    pub protocol: u16,
    pub code_hash: [u8; 32],
}

/// Parses the `[[entry]]` tables of a legacy list. The files are generated
/// by a script and have one `key = value` per line, so a line parser is
/// enough (the UI has no `toml` dependency). `Err` names the first
/// malformed entry; the registry tests keep the committed files valid.
pub fn parse_legacy(text: &str) -> Result<Vec<LegacyGeneration>, String> {
    #[derive(Default)]
    struct Partial {
        version: Option<String>,
        protocol: Option<u16>,
        code_hash: Option<[u8; 32]>,
    }
    fn finish(p: Partial, out: &mut Vec<LegacyGeneration>) -> Result<(), String> {
        match (p.version, p.protocol, p.code_hash) {
            (Some(version), Some(protocol), Some(code_hash)) => {
                out.push(LegacyGeneration {
                    version,
                    protocol,
                    code_hash,
                });
                Ok(())
            }
            (v, _, _) => Err(format!("incomplete entry {v:?}")),
        }
    }
    let mut out = Vec::new();
    let mut cur: Option<Partial> = None;
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line == "[[entry]]" {
            if let Some(p) = cur.take() {
                finish(p, &mut out)?;
            }
            cur = Some(Partial::default());
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            return Err(format!("not `key = value`: {line}"));
        };
        let Some(p) = cur.as_mut() else {
            return Err(format!("outside an [[entry]]: {line}"));
        };
        let (k, v) = (k.trim(), v.trim());
        let unquote = |v: &str| v.trim_matches('"').to_string();
        match k {
            "version" => p.version = Some(unquote(v)),
            "protocol" => {
                p.protocol = Some(v.parse().map_err(|_| format!("bad protocol {v}"))?);
            }
            "code_hash" => {
                let hex = unquote(v);
                let mut hash = [0u8; 32];
                if hex.len() != 64 {
                    return Err(format!("code_hash is not 64 hex digits: {hex}"));
                }
                for (i, b) in hash.iter_mut().enumerate() {
                    *b = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16)
                        .map_err(|_| format!("bad hex in code_hash {hex}"))?;
                }
                p.code_hash = Some(hash);
            }
            "description" | "date" => {}
            other => return Err(format!("unknown field {other}")),
        }
    }
    if let Some(p) = cur.take() {
        finish(p, &mut out)?;
    }
    Ok(out)
}

/// The key of a contract of `generation`'s code with `params`.
fn legacy_key(generation: &LegacyGeneration, params: Vec<u8>) -> Option<ContractKey> {
    let hash_b58 = bs58::encode(generation.code_hash)
        .with_alphabet(bs58::Alphabet::BITCOIN)
        .into_string();
    ContractKey::from_params(hash_b58, Parameters::from(params)).ok()
}

/// The board index.
pub mod index {
    use super::*;
    use freenet_stdlib::prelude::ContractCode;
    use freetalk_index_core::IndexParamsV1;

    /// The board index contract this build writes to.
    pub const INDEX_CONTRACT_WASM: &[u8] =
        include_bytes!("../../../ui/public/contracts/freetalk_index_contract.wasm");

    /// The protocol this build writes (`IndexParamsV1::protocol`).
    pub const CURRENT_PROTOCOL: u16 = freetalk_index_core::PROTOCOL;

    /// Protocol -> contract code. Only the current protocol has its code in
    /// this build; older generations are reachable by code hash alone
    /// ([`legacy_generations`]), which is enough to derive their keys and
    /// read them.
    pub const PROTOCOLS: &[(u16, &[u8])] = &[(1, INDEX_CONTRACT_WASM)];

    /// The code for `protocol`, if this build carries it.
    pub fn code_for(protocol: u16) -> Option<&'static [u8]> {
        PROTOCOLS
            .iter()
            .find(|(p, _)| *p == protocol)
            .map(|(_, code)| *code)
    }

    /// The board-level index parameters of `owner`'s board under `protocol`.
    pub fn board_params(owner: &VerifyingKey, protocol: u16) -> IndexParamsV1 {
        IndexParamsV1 {
            protocol,
            ..IndexParamsV1::board_index(*owner)
        }
    }

    /// The key of `owner`'s board index under the current protocol and code.
    pub fn board_index_key(owner: &VerifyingKey) -> ContractKey {
        let code = code_for(CURRENT_PROTOCOL).expect("the current protocol is in PROTOCOLS");
        ContractKey::from_params_and_code(
            Parameters::from(board_params(owner, CURRENT_PROTOCOL).encode()),
            ContractCode::from(code),
        )
    }

    pub(crate) const LEGACY_TOML: &str = include_str!("../../index_contracts.toml");

    /// Every earlier generation, oldest first. A malformed file yields none
    /// (and fails `the_committed_legacy_lists_parse`).
    pub fn legacy_generations() -> Vec<LegacyGeneration> {
        parse_legacy(LEGACY_TOML).unwrap_or_default()
    }

    /// `owner`'s board index keys under every earlier generation, newest
    /// first.
    pub fn legacy_board_index_keys(owner: &VerifyingKey) -> Vec<ContractKey> {
        legacy_generations()
            .iter()
            .rev()
            .filter_map(|g| legacy_key(g, board_params(owner, g.protocol).encode()))
            .collect()
    }
}

/// A board's archives (category indexes, segment 0, and segments, 1 and up).
pub mod archive {
    use super::*;
    use freenet_stdlib::prelude::ContractCode;
    use freetalk_archive_core::archivist::Slot;
    use freetalk_archive_core::ArchiveParamsV1;

    /// The archive contract this build writes to.
    pub const ARCHIVE_CONTRACT_WASM: &[u8] =
        include_bytes!("../../../ui/public/contracts/freetalk_archive_contract.wasm");

    pub const CURRENT_PROTOCOL: u16 = freetalk_archive_core::PROTOCOL;

    pub fn params(owner: &VerifyingKey, slot: &Slot, protocol: u16) -> ArchiveParamsV1 {
        ArchiveParamsV1 {
            protocol,
            ..ArchiveParamsV1::new(*owner, slot.0.clone(), slot.1)
        }
    }

    /// The parameters of `owner`'s archive `slot` under the current code.
    pub fn current_params(owner: &VerifyingKey, slot: &Slot) -> ArchiveParamsV1 {
        params(owner, slot, CURRENT_PROTOCOL)
    }

    /// The key of `owner`'s archive `slot` under the current code.
    pub fn archive_key(owner: &VerifyingKey, slot: &Slot) -> ContractKey {
        ContractKey::from_params_and_code(
            Parameters::from(current_params(owner, slot).encode()),
            ContractCode::from(ARCHIVE_CONTRACT_WASM),
        )
    }

    pub(crate) const LEGACY_TOML: &str = include_str!("../../archive_contracts.toml");

    /// Every earlier generation, oldest first.
    pub fn legacy_generations() -> Vec<LegacyGeneration> {
        parse_legacy(LEGACY_TOML).unwrap_or_default()
    }

    /// `owner`'s archive `slot` under every earlier generation, newest first.
    pub fn legacy_archive_keys(owner: &VerifyingKey, slot: &Slot) -> Vec<ContractKey> {
        legacy_generations()
            .iter()
            .rev()
            .filter_map(|g| legacy_key(g, params(owner, slot, g.protocol).encode()))
            .collect()
    }
}

/// Files (phase 7): one contract per file, keyed by the file's id.
pub mod file {
    use super::*;
    use freenet_stdlib::prelude::ContractCode;
    use freetalk_file_core::{FileId, FileParamsV1};

    /// The file contract this build writes to.
    pub const FILE_CONTRACT_WASM: &[u8] =
        include_bytes!("../../../ui/public/contracts/freetalk_file_contract.wasm");

    pub const CURRENT_PROTOCOL: u16 = freetalk_file_core::PROTOCOL;

    pub fn params(file: &FileId, protocol: u16) -> FileParamsV1 {
        FileParamsV1 {
            protocol,
            ..FileParamsV1::new(*file)
        }
    }

    /// The key of file `file` under the current code.
    pub fn file_key(file: &FileId) -> ContractKey {
        ContractKey::from_params_and_code(
            Parameters::from(params(file, CURRENT_PROTOCOL).encode()),
            ContractCode::from(FILE_CONTRACT_WASM),
        )
    }

    pub(crate) const LEGACY_TOML: &str = include_str!("../../file_contracts.toml");

    /// Every earlier generation, oldest first (none yet: phase 7 is the
    /// first).
    pub fn legacy_generations() -> Vec<LegacyGeneration> {
        parse_legacy(LEGACY_TOML).unwrap_or_default()
    }

    /// File `file` under every earlier generation, newest first.
    pub fn legacy_file_keys(file: &FileId) -> Vec<ContractKey> {
        legacy_generations()
            .iter()
            .rev()
            .filter_map(|g| legacy_key(g, params(file, g.protocol).encode()))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::archive::*;
    use super::index::*;
    use super::*;
    use freenet_scaffold::util::FastHash;
    use freenet_stdlib::prelude::ContractCode;
    use river_core::room_state::message::MessageId;

    fn owner(b: u8) -> VerifyingKey {
        ed25519_dalek::SigningKey::from_bytes(&[b; 32]).verifying_key()
    }

    #[test]
    fn the_board_index_parameters_are_the_ones_the_contract_serves() {
        let p = board_params(&owner(3), index::CURRENT_PROTOCOL);
        assert_eq!(p.category, None);
        assert_eq!(p.segment, 0);
        p.check_supported()
            .expect("protocol 1 serves the board index");
    }

    #[test]
    fn an_index_key_derives_from_the_code_hash_alone_too() {
        let a = board_index_key(&owner(1));
        assert_eq!(a, board_index_key(&owner(1)), "deterministic");
        assert_ne!(a, board_index_key(&owner(2)), "one index per board");
        let g = LegacyGeneration {
            version: "now".into(),
            protocol: index::CURRENT_PROTOCOL,
            code_hash: *blake3::hash(INDEX_CONTRACT_WASM).as_bytes(),
        };
        assert_eq!(
            Some(a),
            legacy_key(
                &g,
                board_params(&owner(1), index::CURRENT_PROTOCOL).encode()
            )
        );
        let by_hand = ContractKey::from_params_and_code(
            Parameters::from(freetalk_index_core::IndexParamsV1::board_index(owner(1)).encode()),
            ContractCode::from(INDEX_CONTRACT_WASM),
        );
        assert_eq!(a, by_hand);
    }

    #[test]
    fn the_dispatch_table_carries_the_current_protocol_only_once() {
        assert_eq!(code_for(index::CURRENT_PROTOCOL), Some(INDEX_CONTRACT_WASM));
        assert_eq!(code_for(index::CURRENT_PROTOCOL + 1), None);
        let mut protocols: Vec<u16> = PROTOCOLS.iter().map(|(p, _)| *p).collect();
        protocols.dedup();
        assert_eq!(protocols.len(), PROTOCOLS.len());
    }

    #[test]
    fn the_committed_legacy_lists_parse_and_never_name_the_current_code() {
        let gens = parse_legacy(index::LEGACY_TOML).expect("freetalk/index_contracts.toml parses");
        let current = *blake3::hash(INDEX_CONTRACT_WASM).as_bytes();
        assert!(gens.iter().all(|g| g.code_hash != current));
        assert_eq!(legacy_board_index_keys(&owner(1)).len(), gens.len());

        let gens =
            parse_legacy(archive::LEGACY_TOML).expect("freetalk/archive_contracts.toml parses");
        let current = *blake3::hash(ARCHIVE_CONTRACT_WASM).as_bytes();
        assert!(gens.iter().all(|g| g.code_hash != current));
        assert_eq!(legacy_archive_keys(&owner(1), &(None, 1)).len(), gens.len());

        let gens =
            parse_legacy(super::file::LEGACY_TOML).expect("freetalk/file_contracts.toml parses");
        let current = *blake3::hash(super::file::FILE_CONTRACT_WASM).as_bytes();
        assert!(gens.iter().all(|g| g.code_hash != current));
        let f = freetalk_file_core::Hash32([1; 32]);
        assert_eq!(super::file::legacy_file_keys(&f).len(), gens.len());
    }

    #[test]
    fn every_file_has_its_own_key_from_its_id() {
        use super::file::*;
        let a = freetalk_file_core::Hash32([1; 32]);
        let b = freetalk_file_core::Hash32([2; 32]);
        assert_eq!(file_key(&a), file_key(&a));
        assert_ne!(file_key(&a), file_key(&b));
        params(&a, CURRENT_PROTOCOL).check_supported().unwrap();
        let g = LegacyGeneration {
            version: "now".into(),
            protocol: CURRENT_PROTOCOL,
            code_hash: *blake3::hash(FILE_CONTRACT_WASM).as_bytes(),
        };
        assert_eq!(
            Some(file_key(&a)),
            legacy_key(&g, params(&a, CURRENT_PROTOCOL).encode())
        );
    }

    #[test]
    fn legacy_entries_parse_and_derive_keys_newest_first() {
        let text = format!(
            "# header\n\n[[entry]]\nversion = \"I1\"\nprotocol = 1\ndescription = \"x = y\"\n\
             date = \"2026-12-01\"\ncode_hash = \"{}\"\n\n[[entry]]\nversion = \"I2\"\n\
             protocol = 1\ndescription = \"d\"\ndate = \"2026-12-02\"\ncode_hash = \"{}\"\n",
            "11".repeat(32),
            "22".repeat(32)
        );
        let gens = parse_legacy(&text).unwrap();
        assert_eq!(gens.len(), 2);
        assert_eq!(gens[0].version, "I1");
        assert_eq!(gens[1].code_hash, [0x22; 32]);
        assert!(parse_legacy("[[entry]]\nversion = \"I1\"\n").is_err());
        assert!(parse_legacy("[[entry]]\ncode_hash = \"zz\"\n").is_err());
        assert!(parse_legacy("version = \"I1\"\n").is_err());
    }

    #[test]
    fn every_archive_has_its_own_key() {
        let c = Some(MessageId(FastHash(5)));
        let a = archive_key(&owner(1), &(c.clone(), 0));
        assert_eq!(a, archive_key(&owner(1), &(c.clone(), 0)));
        assert_ne!(a, archive_key(&owner(1), &(c.clone(), 1)));
        assert_ne!(a, archive_key(&owner(1), &(None, 0)));
        assert_ne!(a, archive_key(&owner(2), &(c, 0)));
        // The board root's category index is not the board index.
        assert_ne!(
            archive_key(&owner(1), &(None, 0)).id(),
            board_index_key(&owner(1)).id()
        );
    }
}
