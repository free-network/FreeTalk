//! FreeTalk archive contract: cold copies of a board's pruned threads
//! (`docs/freetalk-archive.md`). The rules live in `freetalk-archive-core`;
//! this is only the freenet-stdlib wiring, as in `freetalk/index-contract`.

use ciborium::{de::from_reader, ser::into_writer};
use freenet_stdlib::prelude::*;
use freetalk_archive_core::{
    ArchiveDelta, ArchiveError, ArchiveParamsV1, ArchiveState, ArchiveSummary,
};

pub struct Contract;

fn params(p: &Parameters<'static>) -> Result<ArchiveParamsV1, ContractError> {
    let p: ArchiveParamsV1 =
        from_reader(p.as_ref()).map_err(|e| ContractError::Deser(e.to_string()))?;
    p.check_supported().map_err(invalid)?;
    Ok(p)
}

fn invalid(e: ArchiveError) -> ContractError {
    ContractError::InvalidUpdateWithInfo {
        reason: e.to_string(),
    }
}

fn decode_held(state: &State<'static>) -> Result<ArchiveState, ContractError> {
    if state.as_ref().is_empty() {
        return Ok(ArchiveState::default());
    }
    from_reader::<ArchiveState, &[u8]>(state.as_ref())
        .map_err(|e| ContractError::Deser(e.to_string()))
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
            ArchiveState::validate(&p, state.as_ref()).map_err(invalid)?;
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
                    let other = from_reader::<ArchiveState, &[u8]>(s.as_ref())
                        .map_err(|e| ContractError::Deser(e.to_string()))?;
                    held.merge(&p, &other).map_err(invalid)?;
                }
                UpdateData::Delta(d) => {
                    if d.as_ref().is_empty() {
                        continue;
                    }
                    let delta = from_reader::<ArchiveDelta, &[u8]>(d.as_ref())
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
        let held = decode_held(&state)?;
        let summary = if summary.as_ref().is_empty() {
            ArchiveSummary::default()
        } else {
            from_reader::<ArchiveSummary, &[u8]>(summary.as_ref())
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
    use freetalk_archive_core::archivist::{Archivist, Limits};
    use freetalk_archive_core::fixtures::{post, sk, Board, PublicReader};
    use river_core::room_state::message::MessageId;
    use std::collections::{BTreeMap, BTreeSet};

    /// A segment the owner's archivist wrote, synced to an empty peer
    /// through the contract interface, then merged as a whole state.
    #[test]
    fn sync_through_the_contract_interface() {
        let mut board = Board::new(sk(1));
        let owner = board.owner.clone();
        let alice = sk(2);
        board.invite(&owner, alice.clone());
        let category = MessageId(freenet_scaffold::util::FastHash(5));
        let mut room = river_core::ChatRoomStateV1::default();
        room.configuration.configuration.max_recent_messages = 100;
        room.members.members = board.members.iter().map(|(_, m)| m.clone()).collect();
        let root = board.sign(&alice, 100, post("Hello", "world", &category));
        let reply = board.sign(&alice, 101, post("", "again", &root.id()));
        room.recent_messages.messages = vec![root, reply];
        let a = Archivist {
            board_owner: owner.verifying_key(),
            room_owner: owner.verifying_key(),
            fixed_category: None,
            signer: &owner,
            grant: None,
            authority: Vec::new(),
            categories: [category.clone()].into(),
            limits: Limits::default(),
        };
        let plan = a.plan(
            &room,
            &BTreeMap::new(),
            &PublicReader,
            &BTreeSet::new(),
            true,
        );
        let slot = (Some(category.clone()), 1);
        let p = ArchiveParamsV1::new(owner.verifying_key(), Some(category), 1);
        let params = Parameters::from(p.encode());
        let mut full_state = ArchiveState::default();
        full_state.apply_delta(&p, &plan.writes[&slot]).unwrap();
        assert_eq!(full_state.messages.len(), 2);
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
        // Another protocol is refused.
        let bad = ArchiveParamsV1 {
            protocol: 2,
            ..ArchiveParamsV1::new(owner.verifying_key(), None, 0)
        };
        assert!(Contract::validate_state(
            Parameters::from(bad.encode()),
            State::from(vec![]),
            Default::default()
        )
        .is_err());
    }
}
