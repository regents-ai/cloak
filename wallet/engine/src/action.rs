//! A requested action, checked and turned into the engine's own types.

use std::str::FromStr;

use alloy::primitives::{Address, U256};
use kohaku_railgun::account::{address::RailgunAddress, chain::ChainId};

use crate::protocol::{Action, Code, Failure};

/// RAILGUN keeps note values in 120 bits.
const MAX_AMOUNT: u128 = (1 << 120) - 1;

pub enum Move {
    /// Public to private. `None` is ETH, which arrives privately as WETH.
    Deposit {
        token: Option<Address>,
        amount: u128,
    },
    /// Private to a private address (send) or to a public address (withdraw).
    Spend {
        token: Address,
        amount: u128,
        to: Destination,
    },
}

pub enum Destination {
    Private(RailgunAddress),
    Public(Address),
}

impl Move {
    pub fn parse(action: &Action, chain_id: u64) -> Result<Self, Failure> {
        Ok(match action {
            Action::Deposit { token, amount } => Move::Deposit {
                token: token.as_deref().map(token_address).transpose()?,
                amount: amount_value(amount)?,
            },
            Action::Send { token, amount, to } => Move::Spend {
                token: spent_token(token.as_deref())?,
                amount: amount_value(amount)?,
                to: Destination::Private(private_address(to, chain_id)?),
            },
            Action::Withdraw { token, amount, to } => Move::Spend {
                token: spent_token(token.as_deref())?,
                amount: amount_value(amount)?,
                to: Destination::Public(public_address(to)?),
            },
        })
    }

    pub fn amount(&self) -> u128 {
        match self {
            Move::Deposit { amount, .. } | Move::Spend { amount, .. } => *amount,
        }
    }

    /// The action in its canonical spelling, as the quote returns it.
    pub fn action(&self) -> Action {
        match self {
            Move::Deposit { token, amount } => Action::Deposit {
                token: token.map(|token| token.to_checksum(None)),
                amount: amount.to_string(),
            },
            Move::Spend {
                token,
                amount,
                to: Destination::Private(to),
            } => Action::Send {
                token: Some(token.to_checksum(None)),
                amount: amount.to_string(),
                to: to.to_string(),
            },
            Move::Spend {
                token,
                amount,
                to: Destination::Public(to),
            } => Action::Withdraw {
                token: Some(token.to_checksum(None)),
                amount: amount.to_string(),
                to: to.to_checksum(None),
            },
        }
    }
}

/// The fee the RAILGUN contract keeps from `amount` at its rate in basis points, as its
/// `getFee` computes it: inclusive in the amount and rounded down.
pub fn protocol_fee(amount: u128, basis_points: U256) -> u128 {
    (U256::from(amount) * basis_points / U256::from(10_000)).to()
}

/// A base-ten integer of plain digits: no sign, no spaces, no decimal point.
pub fn digits<T: FromStr>(text: &str) -> Option<T> {
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

fn amount_value(text: &str) -> Result<u128, Failure> {
    let invalid = |message| Failure::new(Code::InvalidAmount, message, "amount");
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(invalid("That amount is not a number."));
    }
    match text.parse::<u128>() {
        Ok(0) => Err(invalid("The amount must be more than zero.")),
        Ok(amount) if amount <= MAX_AMOUNT => Ok(amount),
        _ => Err(invalid("That amount is too large.")),
    }
}

fn spent_token(token: Option<&str>) -> Result<Address, Failure> {
    let token = token
        .ok_or_else(|| Failure::invalid_request("Choose a token to send or withdraw.", "token"))?;
    token_address(token)
}

fn token_address(text: &str) -> Result<Address, Failure> {
    hex_address(text).ok_or_else(|| Failure::invalid_request("That token is not valid.", "token"))
}

fn public_address(text: &str) -> Result<Address, Failure> {
    hex_address(text).ok_or_else(|| {
        Failure::new(
            Code::InvalidAddress,
            "That address is not a public address.",
            "public address",
        )
    })
}

/// `0x` and 40 hex digits; mixed case must be the correct checksum.
pub(crate) fn hex_address(text: &str) -> Option<Address> {
    let hex = text.strip_prefix("0x")?;
    if hex.len() != 40 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let address = Address::from_str(text).ok()?;
    let mixed = hex.bytes().any(|byte| byte.is_ascii_lowercase())
        && hex.bytes().any(|byte| byte.is_ascii_uppercase());
    (!mixed || address.to_checksum(None) == text).then_some(address)
}

pub(crate) fn private_address(text: &str, chain_id: u64) -> Result<RailgunAddress, Failure> {
    let address = RailgunAddress::from_str(text).map_err(|_| {
        Failure::new(
            Code::InvalidAddress,
            "That address is not a private address.",
            "private address",
        )
    })?;
    match address.chain() {
        ChainId::All => Ok(address),
        ChainId::Evm { id } if id == chain_id => Ok(address),
        ChainId::Evm { .. } => Err(Failure::new(
            Code::InvalidAddress,
            "That private address belongs to a different network.",
            "private address chain",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strict_eip55_rejects_bad_mixed_case_checksums() {
        // Valid EIP-55 checksummed mainnet USDC address
        assert!(hex_address("0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48").is_some());
        // All lowercase and all uppercase are accepted
        assert!(hex_address("0xa0b86991c6218b36c1d19d4a2e9eb0ce3606eb48").is_some());
        assert!(hex_address("0xA0B86991C6218B36C1D19D4A2E9EB0CE3606EB48").is_some());
        // Single flipped case character in mixed-case address MUST be rejected
        assert!(hex_address("0xa0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48").is_none());
        assert!(hex_address("0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eb48").is_none());
    }
}
