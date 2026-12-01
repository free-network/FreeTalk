//! Which contract code serves a board index, and where an index lives.
//!
//! A board index is the contract `ContractKey::from_params_and_code(params,
//! code)` with `params = IndexParamsV1 { protocol, board_owner, category:
//! None, segment: 0 }` (`docs/freetalk-plaza-port.md`, "Phase 0 decisions").
//! Every client derives it from the board owner's key; nobody announces it.
//!
//! `protocol` in the parameters selects the code through `PROTOCOLS`, the
//! dispatch table. Protocol 1 is the committed WASM
//! (`ui/public/contracts/freetalk_index_contract.wasm`, built by
//! `scripts/freetalk-sync-wasm.sh` in the generated WASM commit). A new WASM
//! moves every index; earlier generations are listed in
//! `freetalk/index_contracts.toml` so a client can
//! find an index at its old key and copy it forward.
//!
//! The keys and the legacy list parser live in `freetalk-client`
//! (`protocol`), shared with riverctl.

pub use freetalk_client::protocol::index::{
    board_index_key, board_params, code_for, legacy_board_index_keys, CURRENT_PROTOCOL,
};

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::VerifyingKey;
    use freenet_stdlib::prelude::{ContractCode, ContractKey, Parameters};
    use freetalk_client::protocol::index::INDEX_CONTRACT_WASM;
    use freetalk_index_core::IndexParamsV1;

    fn owner(b: u8) -> VerifyingKey {
        ed25519_dalek::SigningKey::from_bytes(&[b; 32]).verifying_key()
    }

    #[test]
    fn the_key_is_derived_from_owner_parameters_and_code() {
        let a = board_index_key(&owner(1));
        assert_eq!(a, board_index_key(&owner(1)), "deterministic");
        assert_ne!(a, board_index_key(&owner(2)), "one index per board");
        // The same as deriving it by hand from the parameters and the WASM.
        let by_hand = ContractKey::from_params_and_code(
            Parameters::from(IndexParamsV1::board_index(owner(1)).encode()),
            &ContractCode::from(INDEX_CONTRACT_WASM),
        );
        assert_eq!(a, by_hand);
        // And from the code hash alone, the way legacy keys are derived.
        let hash_b58 = bs58::encode(*blake3::hash(INDEX_CONTRACT_WASM).as_bytes())
            .with_alphabet(bs58::Alphabet::BITCOIN)
            .into_string();
        let from_hash = ContractKey::from_params(
            hash_b58,
            Parameters::from(board_params(&owner(1), CURRENT_PROTOCOL).encode()),
        )
        .unwrap();
        assert_eq!(a, from_hash);
        // A room contract key for the same owner is a different contract.
        assert_ne!(
            a.id(),
            crate::util::owner_vk_to_contract_key(&owner(1)).id()
        );
    }
}
