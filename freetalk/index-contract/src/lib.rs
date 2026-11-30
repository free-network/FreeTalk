//! FreeTalk board index contract: the control plane of a board
//! (`docs/freetalk-plaza-port.md`). The rules live in `freetalk-index-core`;
//! this is only the freenet-stdlib wiring, as in `contracts/room-contract`.

use ciborium::{de::from_reader, ser::into_writer};
use freenet_stdlib::prelude::*;
use freetalk_index_core::{IndexDelta, IndexError, IndexParamsV1, IndexState, IndexSummary};

pub struct Contract;

fn params(p: &Parameters<'static>) -> Result<IndexParamsV1, ContractError> {
    let p: IndexParamsV1 =
        from_reader(p.as_ref()).map_err(|e| ContractError::Deser(e.to_string()))?;
    p.check_supported().map_err(invalid)?;
    Ok(p)
}

fn invalid(e: IndexError) -> ContractError {
    ContractError::InvalidUpdateWithInfo {
        reason: e.to_string(),
    }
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
            IndexState::validate(&p.board_owner, state.as_ref()).map_err(invalid)?;
        }
        Ok(ValidateResult::Valid)
    }

    fn update_state(
        parameters: Parameters<'static>,
        state: State<'static>,
        data: Vec<UpdateData<'static>>,
    ) -> Result<UpdateModification<'static>, ContractError> {
        let p = params(&parameters)?;
        let owner = p.board_owner;
        let mut held = if state.as_ref().is_empty() {
            IndexState::default()
        } else {
            from_reader::<IndexState, &[u8]>(state.as_ref())
                .map_err(|e| ContractError::Deser(e.to_string()))?
        };
        for update in data {
            match update {
                UpdateData::State(s) => {
                    if s.as_ref().is_empty() {
                        continue;
                    }
                    let other = from_reader::<IndexState, &[u8]>(s.as_ref())
                        .map_err(|e| ContractError::Deser(e.to_string()))?;
                    held.merge(&owner, &other).map_err(invalid)?;
                }
                UpdateData::Delta(d) => {
                    if d.as_ref().is_empty() {
                        continue;
                    }
                    let delta = from_reader::<IndexDelta, &[u8]>(d.as_ref())
                        .map_err(|e| ContractError::Deser(e.to_string()))?;
                    held.apply_delta(&owner, &delta).map_err(invalid)?;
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
        let held = from_reader::<IndexState, &[u8]>(state.as_ref())
            .map_err(|e| ContractError::Deser(e.to_string()))?;
        let mut out = vec![];
        into_writer(&held.summarize(), &mut out)
            .map_err(|e| ContractError::Deser(e.to_string()))?;
        Ok(StateSummary::from(out))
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
        let held = from_reader::<IndexState, &[u8]>(state.as_ref())
            .map_err(|e| ContractError::Deser(e.to_string()))?;
        let summary = if summary.as_ref().is_empty() {
            IndexSummary::default()
        } else {
            from_reader::<IndexSummary, &[u8]>(summary.as_ref())
                .map_err(|e| ContractError::Deser(e.to_string()))?
        };
        match held.delta(&summary) {
            Some(d) => {
                let mut out = vec![];
                into_writer(&d, &mut out).map_err(|e| ContractError::Deser(e.to_string()))?;
                Ok(StateDelta::from(out))
            }
            None => Ok(StateDelta::from(vec![])),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use freetalk_index_core::fixtures::example_index;
    use freetalk_index_core::IndexParamsV1;

    fn params_of(p: &IndexParamsV1) -> Parameters<'static> {
        Parameters::from(p.encode())
    }

    #[test]
    fn only_the_board_level_index_of_protocol_1_is_served() {
        let ex = example_index();
        let ok = IndexParamsV1::board_index(ex.owner.verifying_key());
        let state = State::from(ex.state.encode());
        assert!(
            Contract::validate_state(params_of(&ok), state.clone(), Default::default()).is_ok()
        );
        for bad in [
            IndexParamsV1 {
                protocol: 2,
                ..ok.clone()
            },
            IndexParamsV1 {
                segment: 1,
                ..ok.clone()
            },
            IndexParamsV1 {
                category: Some(ex.general.clone()),
                ..ok.clone()
            },
        ] {
            assert!(
                Contract::validate_state(params_of(&bad), state.clone(), Default::default())
                    .is_err()
            );
            assert!(Contract::validate_state(
                params_of(&bad),
                State::from(vec![]),
                Default::default()
            )
            .is_err());
        }
        // Another owner's parameters: every signature fails.
        let other = IndexParamsV1::board_index(ex.admin.verifying_key());
        assert!(Contract::validate_state(params_of(&other), state, Default::default()).is_err());
    }

    #[test]
    fn sync_through_the_contract_interface() {
        let ex = example_index();
        let p = params_of(&IndexParamsV1::board_index(ex.owner.verifying_key()));
        let full = State::from(ex.state.encode());
        let mut held = State::from(vec![]);
        for _ in 0..10 {
            let summary = Contract::summarize_state(p.clone(), held.clone()).unwrap();
            let delta = Contract::get_state_delta(p.clone(), full.clone(), summary).unwrap();
            if delta.as_ref().is_empty() {
                break;
            }
            let UpdateModification { new_state, .. } =
                Contract::update_state(p.clone(), held.clone(), vec![UpdateData::Delta(delta)])
                    .unwrap();
            held = new_state.unwrap();
            assert!(Contract::validate_state(p.clone(), held.clone(), Default::default()).is_ok());
        }
        assert_eq!(held.as_ref(), full.as_ref());
        // Whole-state merge, both ways.
        let merged = Contract::update_state(
            p.clone(),
            State::from(vec![]),
            vec![UpdateData::State(full.clone())],
        )
        .unwrap()
        .new_state
        .unwrap();
        assert_eq!(merged.as_ref(), full.as_ref());
    }
}
