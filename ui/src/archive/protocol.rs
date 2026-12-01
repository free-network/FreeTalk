//! Which contract code serves a board's archives, and where each lives.
//!
//! An archive is the contract `ContractKey::from_params_and_code(params,
//! code)` with `params = ArchiveParamsV1 { protocol, board_owner, category,
//! segment }` (`freetalk/archive-core`): every client derives every archive
//! of a board from the owner's key and a category id. The committed WASM is
//! `ui/public/contracts/freetalk_archive_contract.wasm` (built by
//! `scripts/freetalk-sync-wasm.sh` in the generated WASM commit); earlier
//! generations are listed in `freetalk/archive_contracts.toml`. The keys are
//! derived in `freetalk-client` (`protocol::archive`), shared with riverctl.

pub use freetalk_client::protocol::archive::{
    archive_key, legacy_archive_keys, params, ARCHIVE_CONTRACT_WASM, CURRENT_PROTOCOL,
};
