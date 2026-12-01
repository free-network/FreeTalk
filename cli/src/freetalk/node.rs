//! A connection of its own to the node, for FreeTalk's contracts (the board
//! index and the archives): GET, PUT and UPDATE, one request at a time,
//! each waiting for its own answer and stepping over anything else the node
//! sends. River's rooms keep going through `ApiClient`.

use std::time::Duration;

use anyhow::{anyhow, Result};
use freenet_stdlib::client_api::{
    ClientRequest, ContractRequest, ContractResponse, HostResponse, WebApi,
};
use freenet_stdlib::prelude::{
    ContractCode, ContractContainer, ContractInstanceId, ContractKey, ContractWasmAPIVersion,
    Parameters, UpdateData, WrappedContract, WrappedState,
};
use tokio_tungstenite::connect_async;
use tracing::debug;

const GET_TIMEOUT: Duration = Duration::from_secs(45);
const WRITE_TIMEOUT: Duration = Duration::from_secs(60);

/// What a GET found.
#[derive(Debug, PartialEq, Eq)]
pub enum Got {
    State(Vec<u8>),
    /// The node could not find it (`NotFound`, or `freenet local`'s
    /// `missing contract` error). On the network this is often a routing
    /// dead end, not proof of absence.
    Missing,
}

pub struct Node {
    api: WebApi,
}

impl Node {
    pub async fn connect(node_url: &str) -> Result<Self> {
        let (ws, _) = connect_async(node_url)
            .await
            .map_err(|e| anyhow!("Failed to connect to the node at {node_url}: {e}"))?;
        Ok(Node {
            api: WebApi::start(ws),
        })
    }

    async fn send(&mut self, request: ClientRequest<'static>) -> Result<()> {
        self.api
            .send(request)
            .await
            .map_err(|e| anyhow!("Failed to send to the node: {e}"))
    }

    /// Waits for the answer `classify` recognizes, until `timeout`. A node
    /// error is handed to `on_error`, which may answer with it.
    async fn wait<T>(
        &mut self,
        timeout: Duration,
        what: &str,
        mut classify: impl FnMut(&HostResponse) -> Option<T>,
        on_error: impl Fn(&str) -> Option<Result<T>>,
    ) -> Result<T> {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Err(anyhow!("Timeout waiting for the {what}"));
            }
            match tokio::time::timeout(remaining, self.api.recv()).await {
                Ok(Ok(response)) => match classify(&response) {
                    Some(t) => return Ok(t),
                    None => debug!("freetalk: stepping over a response while waiting for {what}"),
                },
                Ok(Err(e)) => {
                    let text = e.to_string();
                    return match on_error(&text) {
                        Some(answer) => answer,
                        None => Err(anyhow!("The node refused the {what}: {text}")),
                    };
                }
                Err(_) => return Err(anyhow!("Timeout waiting for the {what}")),
            }
        }
    }

    /// GETs contract `id`'s state without subscribing.
    pub async fn get(&mut self, id: ContractInstanceId) -> Result<Got> {
        self.send(ClientRequest::ContractOp(ContractRequest::Get {
            key: id,
            return_contract_code: false,
            subscribe: false,
            blocking_subscribe: false,
        }))
        .await?;
        let missing = format!("missing contract: {id}");
        self.wait(
            GET_TIMEOUT,
            "GET response",
            |r| match r {
                HostResponse::ContractResponse(ContractResponse::GetResponse {
                    key,
                    state,
                    ..
                }) if *key.id() == id => Some(Got::State(state.as_ref().to_vec())),
                HostResponse::ContractResponse(ContractResponse::NotFound { instance_id })
                    if *instance_id == id =>
                {
                    Some(Got::Missing)
                }
                _ => None,
            },
            |text| text.contains(&missing).then_some(Ok(Got::Missing)),
        )
        .await
    }

    /// PUTs `state` as a new contract of `code` with `params` (merging into
    /// it where the network already holds one).
    pub async fn put(&mut self, code: &[u8], params: Vec<u8>, state: Vec<u8>) -> Result<()> {
        let contract = ContractContainer::from(ContractWasmAPIVersion::V1(WrappedContract::new(
            std::sync::Arc::new(ContractCode::from(code.to_vec())),
            Parameters::from(params),
        )));
        let id = *contract.key().id();
        self.send(ClientRequest::ContractOp(ContractRequest::Put {
            contract,
            state: WrappedState::new(state),
            related_contracts: Default::default(),
            subscribe: false,
            blocking_subscribe: false,
        }))
        .await?;
        self.wait(
            WRITE_TIMEOUT,
            "PUT response",
            |r| match r {
                HostResponse::ContractResponse(ContractResponse::PutResponse { key })
                    if *key.id() == id =>
                {
                    Some(())
                }
                _ => None,
            },
            |_| None,
        )
        .await
    }

    /// Sends `delta` to `key` as an UPDATE.
    pub async fn update(&mut self, key: ContractKey, delta: Vec<u8>) -> Result<()> {
        self.send(ClientRequest::ContractOp(ContractRequest::Update {
            key,
            data: UpdateData::Delta(delta.into()),
        }))
        .await?;
        self.wait(
            WRITE_TIMEOUT,
            "UPDATE response",
            |r| match r {
                HostResponse::ContractResponse(ContractResponse::UpdateResponse {
                    key: k, ..
                }) if k.id() == key.id() => Some(()),
                _ => None,
            },
            |_| None,
        )
        .await
    }
}
