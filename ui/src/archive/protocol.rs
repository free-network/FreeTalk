//! Which contract code serves a board's archives, and where each lives.
//!
//! An archive is the contract `ContractKey::from_params_and_code(params,
//! code)` with `params = ArchiveParamsV1 { protocol, board_owner, category,
//! segment }` (`freetalk/archive-core`): every client derives every archive
//! of a board from the owner's key and a category id. The committed WASM is
//! `ui/public/contracts/freetalk_archive_contract.wasm` (built by
//! `scripts/freetalk-sync-wasm.sh` in the generated WASM commit); earlier
//! generations are listed in `freetalk/archive_contracts.toml`.

use ed25519_dalek::VerifyingKey;
use freenet_stdlib::prelude::{ContractCode, ContractKey, Parameters};
use freetalk_archive_core::archivist::Slot;
use freetalk_archive_core::ArchiveParamsV1;

/// The archive contract this build writes to.
pub const ARCHIVE_CONTRACT_WASM: &[u8] =
    include_bytes!("../../public/contracts/freetalk_archive_contract.wasm");

pub const CURRENT_PROTOCOL: u16 = freetalk_archive_core::PROTOCOL;

pub fn params(owner: &VerifyingKey, slot: &Slot, protocol: u16) -> ArchiveParamsV1 {
    ArchiveParamsV1 {
        protocol,
        ..ArchiveParamsV1::new(*owner, slot.0.clone(), slot.1)
    }
}

/// The key of `owner`'s archive `slot` under the current code.
pub fn archive_key(owner: &VerifyingKey, slot: &Slot) -> ContractKey {
    ContractKey::from_params_and_code(
        Parameters::from(params(owner, slot, CURRENT_PROTOCOL).encode()),
        &ContractCode::from(ARCHIVE_CONTRACT_WASM),
    )
}

const LEGACY_TOML: &str = include_str!("../../../freetalk/archive_contracts.toml");

/// `owner`'s archive `slot` under every earlier generation, newest first.
pub fn legacy_archive_keys(owner: &VerifyingKey, slot: &Slot) -> Vec<ContractKey> {
    crate::board_index::protocol::parse_legacy(LEGACY_TOML)
        .unwrap_or_default()
        .iter()
        .rev()
        .filter_map(|g| {
            let hash_b58 = bs58::encode(g.code_hash)
                .with_alphabet(bs58::Alphabet::BITCOIN)
                .into_string();
            ContractKey::from_params(
                hash_b58,
                Parameters::from(params(owner, slot, g.protocol).encode()),
            )
            .ok()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use freenet_scaffold::util::FastHash;
    use river_core::room_state::message::MessageId;

    fn owner(b: u8) -> VerifyingKey {
        ed25519_dalek::SigningKey::from_bytes(&[b; 32]).verifying_key()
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
            crate::board_index::protocol::board_index_key(&owner(1)).id()
        );
    }

    #[test]
    fn the_committed_legacy_list_parses_and_never_names_the_current_code() {
        let gens = crate::board_index::protocol::parse_legacy(LEGACY_TOML)
            .expect("freetalk/archive_contracts.toml parses");
        let current = *blake3::hash(ARCHIVE_CONTRACT_WASM).as_bytes();
        assert!(gens.iter().all(|g| g.code_hash != current));
        assert_eq!(legacy_archive_keys(&owner(1), &(None, 1)).len(), gens.len());
    }
}
