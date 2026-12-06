//! The shapes of the stdin/stdout contract between the app and the engine.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use zeroize::Zeroize;

use crate::network::NetworkRequest;

/// The `op` of a request line. The line is read a second time as the request of that op, so
/// the secret in `open` goes straight into its own zeroized string rather than through the
/// buffer an internally tagged enum would copy it into.
#[derive(Deserialize)]
pub struct Header {
    pub op: Op,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Op {
    Phrase,
    Open,
    Sync,
    Prewarm,
    Quote,
    Send,
    Faucet,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenRequest {
    pub secret: Secret,
    pub network: NetworkRequest,
    pub state_directory: PathBuf,
    /// When `true`, proving refuses uncached circuit shapes instead of fetching on demand.
    #[serde(default)]
    pub require_prewarmed_artifacts: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrewarmRequest {
    #[serde(default)]
    pub circuits: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuoteRequest {
    pub action: Action,
    #[serde(default)]
    pub broadcast: BroadcastOptions,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SendRequest {
    pub quote: Quote,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Secret {
    Phrase(String),
    ViewingKey(String),
}

impl Drop for Secret {
    fn drop(&mut self) {
        match self {
            Secret::Phrase(text) | Secret::ViewingKey(text) => text.zeroize(),
        }
    }
}

/// Broadcast privacy mode matching the shared macOS + Windows Phase 2 contract.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BroadcastMode {
    #[default]
    SelfEoa,
    PublicBroadcaster,
    RelayAdapt7702,
}

/// Caller-supplied options for gasless broadcasting when requesting a quote.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BroadcastOptions {
    #[serde(default)]
    pub mode: BroadcastMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub broadcaster: Option<BroadcasterSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relay_adapt_7702: Option<RelayAdapt7702Spec>,
    /// Optional opaque HMAC key of a pending `RecoveryRow` when retrying through an
    /// alternate broadcaster (enforces shared-nullifier mutual exclusion).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_recovery_key: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BroadcasterSpec {
    pub url: String,
    pub railgun_address: String,
    pub fee_token: String,
    pub fee_amount: String,
    pub max_fee_cap: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelayAdapt7702Spec {
    pub contract: String,
    pub builder_rpc: String,
    pub max_coinbase_tip: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OracleSanity {
    pub source: String,
    pub fair_gas_fee: String,
    pub max_allowed_fee: String,
    pub verified: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Action {
    Deposit {
        token: Option<String>,
        amount: String,
    },
    Send {
        token: Option<String>,
        amount: String,
        to: String,
    },
    Withdraw {
        token: Option<String>,
        amount: String,
        to: String,
    },
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Quote {
    pub action: Action,
    pub protocol_fee: String,
    pub arrives: String,
    pub network_fee: String,
    pub transactions: Vec<Gas>,
    #[serde(default)]
    pub broadcast_mode: BroadcastMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub broadcaster: Option<BroadcasterSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relay_adapt_7702: Option<RelayAdapt7702Spec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oracle_sanity: Option<OracleSanity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_recovery_key: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Gas {
    pub gas_limit: String,
    pub max_fee_per_gas: String,
    pub max_priority_fee_per_gas: String,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Snapshot {
    pub block: u64,
    pub private: Vec<PrivateBalance>,
    pub public: Vec<PublicBalance>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct PrivateBalance {
    pub token: String,
    pub symbol: String,
    pub decimals: u8,
    pub available: String,
    pub pending: String,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct PublicBalance {
    pub token: Option<String>,
    pub symbol: String,
    pub decimals: u8,
    pub amount: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactStatus {
    pub ready: bool,
    pub cached_circuits: Vec<String>,
    pub missing_circuits: Vec<String>,
    pub pinned_commit: String,
}

#[derive(Serialize)]
pub struct NewPhrase {
    pub phrase: String,
}

impl Drop for NewPhrase {
    fn drop(&mut self) {
        self.phrase.zeroize();
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Opened {
    #[serde(rename = "walletID")]
    pub wallet_id: String,
    pub private_address: String,
    pub public_address: Option<String>,
    pub can_send: bool,
    pub snapshot: Option<Snapshot>,
    pub artifacts: ArtifactStatus,
    pub poi_posture: String,
    pub rpc_quorum_count: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending_recovery_keys: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Sent {
    pub transactions: Vec<String>,
    pub snapshot: Snapshot,
    pub broadcast_mode: BroadcastMode,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recovery_key: Option<String>,
}

/// The value of an `ok` line.
#[derive(Serialize)]
#[serde(untagged)]
pub enum Reply {
    Phrase(NewPhrase),
    Opened(Opened),
    Snapshot(Snapshot),
    Artifacts(ArtifactStatus),
    Quote(Box<Quote>),
    Sent(Sent),
}

#[derive(Clone, Serialize)]
#[serde(untagged)]
pub enum Progress {
    Sync {
        block: u64,
        target: u64,
    },
    Artifact {
        circuit: String,
        done: u64,
        total: u64,
    },
    Step {
        step: Step,
    },
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Step {
    Proving,
    Sending,
    Confirming,
}

/// One JSON line written to standard output.
#[derive(Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Line<'a> {
    Progress(&'a Progress),
    Ok(&'a Reply),
    Error { code: Code, message: &'a str },
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Code {
    InvalidRequest,
    InvalidSecret,
    InvalidAddress,
    InvalidAmount,
    ViewOnly,
    InsufficientFunds,
    WrongChain,
    NotTestChain,
    StateUnreadable,
    Network,
    Rejected,
    Reverted,
    Internal,
}

/// An error ready to cross the wire: `message` is shown to the person, `place` goes only to
/// stderr for diagnosing where it came from.
#[derive(Debug)]
pub struct Failure {
    pub code: Code,
    pub message: String,
    pub place: &'static str,
}

impl Failure {
    pub fn new(code: Code, message: impl Into<String>, place: &'static str) -> Self {
        Self {
            code,
            message: message.into(),
            place,
        }
    }

    pub fn invalid_request(message: impl Into<String>, place: &'static str) -> Self {
        Self::new(Code::InvalidRequest, message, place)
    }

    pub fn network(place: &'static str) -> Self {
        Self::new(
            Code::Network,
            "The network could not be reached. Try again.",
            place,
        )
    }

    pub fn state_unreadable(place: &'static str) -> Self {
        Self::new(
            Code::StateUnreadable,
            "The wallet's saved state could not be read.",
            place,
        )
    }

    pub fn internal(place: &'static str) -> Self {
        Self::new(
            Code::Internal,
            "The wallet ran into an unexpected error.",
            place,
        )
    }
}
