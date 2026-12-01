//! FreeTalk file contract: one image (phase 7). The rules live in
//! `freetalk-file-core`; this is only the freenet-stdlib wiring, as in
//! `freetalk/archive-contract`.

use freenet_stdlib::prelude::*;
use freetalk_file_core::{FileDelta, FileError, FileParamsV1, FileState, FileSummary};

pub struct Contract;

fn params(p: &Parameters<'static>) -> Result<FileParamsV1, ContractError> {
    let p: FileParamsV1 =
        freetalk_file_core::decode(p.as_ref()).map_err(|e| ContractError::Deser(e.to_string()))?;
    p.check_supported().map_err(invalid)?;
    Ok(p)
}

fn invalid(e: FileError) -> ContractError {
    ContractError::InvalidUpdateWithInfo {
        reason: e.to_string(),
    }
}

fn decode_held(state: &State<'static>) -> Result<FileState, ContractError> {
    if state.as_ref().is_empty() {
        return Ok(FileState::default());
    }
    FileState::decode(state.as_ref()).map_err(|e| ContractError::Deser(e.to_string()))
}

#[contract]
impl ContractInterface for Contract {
    fn validate_state(
        parameters: Parameters<'static>,
        state: State<'static>,
        _related: RelatedContracts<'static>,
    ) -> Result<ValidateResult, ContractError> {
        let p = params(&parameters)?;
        if !state.as_ref().is_empty() {
            FileState::validate(&p, state.as_ref()).map_err(invalid)?;
        }
        Ok(ValidateResult::Valid)
    }

    fn update_state(
        parameters: Parameters<'static>,
        state: State<'static>,
        data: Vec<UpdateData<'static>>,
    ) -> Result<UpdateModification<'static>, ContractError> {
        let p = params(&parameters)?;
        let mut held = decode_held(&state)?;
        for update in data {
            match update {
                UpdateData::State(s) => {
                    if s.as_ref().is_empty() {
                        continue;
                    }
                    let other = FileState::decode(s.as_ref())
                        .map_err(|e| ContractError::Deser(e.to_string()))?;
                    held.merge(&p, &other).map_err(invalid)?;
                }
                UpdateData::Delta(d) => {
                    if d.as_ref().is_empty() {
                        continue;
                    }
                    let delta: FileDelta = freetalk_file_core::decode(d.as_ref())
                        .map_err(|e| ContractError::Deser(e.to_string()))?;
                    held.apply_delta(&p, &delta).map_err(invalid)?;
                }
                _ => return Err(ContractError::InvalidUpdate),
            }
        }
        Ok(UpdateModification::valid(held.encode().into()))
    }

    fn summarize_state(
        parameters: Parameters<'static>,
        state: State<'static>,
    ) -> Result<StateSummary<'static>, ContractError> {
        params(&parameters)?;
        if state.as_ref().is_empty() {
            return Ok(StateSummary::from(vec![]));
        }
        let held = decode_held(&state)?;
        Ok(StateSummary::from(freetalk_file_core::encode(
            &held.summarize(),
        )))
    }

    fn get_state_delta(
        parameters: Parameters<'static>,
        state: State<'static>,
        summary: StateSummary<'static>,
    ) -> Result<StateDelta<'static>, ContractError> {
        params(&parameters)?;
        if state.as_ref().is_empty() {
            return Ok(StateDelta::from(vec![]));
        }
        let held = decode_held(&state)?;
        let summary: FileSummary = if summary.as_ref().is_empty() {
            FileSummary::default()
        } else {
            freetalk_file_core::decode(summary.as_ref())
                .map_err(|e| ContractError::Deser(e.to_string()))?
        };
        Ok(StateDelta::from(
            held.delta(&summary)
                .map(|d| freetalk_file_core::encode(&d))
                .unwrap_or_default(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use freetalk_file_core::client::build_public;
    use freetalk_file_core::media::examples;

    /// A file synced to an empty peer through the contract interface in
    /// summary/delta rounds, then merged as a whole state; a wrong chunk
    /// and another protocol are refused.
    #[test]
    fn sync_through_the_contract_interface() {
        let bytes = examples::max_size_png();
        let full_state = build_public(&bytes).unwrap();
        let id = full_state.genesis.as_ref().unwrap().id();
        let params = Parameters::from(FileParamsV1::new(id).encode());
        let full = State::from(full_state.encode());
        assert!(Contract::validate_state(params.clone(), full.clone(), Default::default()).is_ok());
        let mut held = State::from(vec![]);
        for _ in 0..10 {
            let summary = Contract::summarize_state(params.clone(), held.clone()).unwrap();
            let delta = Contract::get_state_delta(params.clone(), full.clone(), summary).unwrap();
            if delta.as_ref().is_empty() {
                break;
            }
            held = Contract::update_state(params.clone(), held, vec![UpdateData::Delta(delta)])
                .unwrap()
                .new_state
                .unwrap();
            assert!(
                Contract::validate_state(params.clone(), held.clone(), Default::default()).is_ok()
            );
        }
        assert_eq!(held.as_ref(), full.as_ref());
        let merged = Contract::update_state(
            params.clone(),
            State::from(vec![]),
            vec![UpdateData::State(full.clone())],
        )
        .unwrap()
        .new_state
        .unwrap();
        assert_eq!(merged.as_ref(), full.as_ref());
        let mut bad = full_state.clone();
        bad.chunks.get_mut(&3).unwrap().0[0] ^= 1;
        assert!(Contract::update_state(
            params.clone(),
            State::from(vec![]),
            vec![UpdateData::State(State::from(bad.encode()))],
        )
        .is_err());
        let other = FileParamsV1 {
            protocol: 2,
            ..FileParamsV1::new(id)
        };
        assert!(Contract::validate_state(
            Parameters::from(other.encode()),
            State::from(vec![]),
            Default::default()
        )
        .is_err());
    }
}
