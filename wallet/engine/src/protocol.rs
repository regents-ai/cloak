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
}

#[derive(Deserialize)]
pub struct QuoteRequest {
    pub action: Action,
}

#[derive(Deserialize)]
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

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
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
}

#[derive(Serialize)]
pub struct Sent {
    pub transactions: Vec<String>,
    pub snapshot: Snapshot,
}

/// The value of an `ok` line.
#[derive(Serialize)]
#[serde(untagged)]
pub enum Reply {
    Phrase(NewPhrase),
    Opened(Opened),
    Snapshot(Snapshot),
    Quote(Quote),
    Sent(Sent),
}

#[derive(Clone, Copy, Serialize)]
#[serde(untagged)]
pub enum Progress {
    Block { block: u64, target: u64 },
    Step { step: Step },
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Step {
    Proving,
    Sending,
    Confirming,
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Code {
    InvalidRequest,
    InvalidSecret,
    StateUnreadable,
    Network,
    WrongChain,
    ViewOnly,
    InvalidAddress,
    InvalidAmount,
    InsufficientFunds,
    Rejected,
    Reverted,
    NotTestChain,
    Internal,
}

/// A refused or failed request. `message` is shown on screen as is. `place` names where it
/// happened for the diagnostic line on standard error, which never carries secrets, notes,
/// amounts or addresses.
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
        Self::new(Code::Network, "The network could not be reached.", place)
    }

    pub fn internal(place: &'static str) -> Self {
        Self::new(Code::Internal, "Something went wrong in the wallet.", place)
    }

    pub fn state_unreadable(place: &'static str) -> Self {
        Self::new(
            Code::StateUnreadable,
            "The saved wallet data could not be read.",
            place,
        )
    }
}

/// One line of standard output.
#[derive(Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Line<'a> {
    Progress(&'a Progress),
    Ok(&'a Reply),
    Error { code: Code, message: &'a str },
}
