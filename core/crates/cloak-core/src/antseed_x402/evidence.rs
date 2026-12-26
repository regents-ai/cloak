//! Read-only Base evidence. A gateway response, a balance change, and a used
//! nonce are each insufficient to prove that this transfer was delivered.
use super::*;
use crate::colony_crypto::keccak256_hex;
use crate::colony_e2e::DEFAULT_BASE_MAINNET_RPCS;
use crate::colony_transport::json_rpc_call;
use crate::integration_kit::{addr_to_word, decode_hex_fixed, encode_hex_0x, evm_selector};
use crate::x402_exact::{BASE_MAINNET_CHAIN_ID, BASE_MAINNET_USDC_CONTRACT as TOKEN};

#[path = "sweep.rs"]
mod sweep;
pub(super) use sweep::verify_fee;

const UNAVAILABLE: &str = "Base could not verify this payment. Check again later.";

#[derive(PartialEq, Eq)]
pub(super) enum Evidence {
    Open,
    Paid(String, Option<String>),
    Cancelled,
    ExpiredUnused,
    UsedUnknown,
}

fn quantity(v: &Value) -> Result<u64, String> {
    v.as_str()
        .and_then(|s| s.strip_prefix("0x"))
        .and_then(|s| u64::from_str_radix(s, 16).ok())
        .ok_or_else(|| UNAVAILABLE.into())
}

fn equals(v: &Value, s: &str) -> bool {
    v.as_str().is_some_and(|x| x.eq_ignore_ascii_case(s))
}

fn word(address: &str) -> Result<String, String> {
    addr_to_word(address, false).map(|w| encode_hex_0x(&w))
}

async fn read(rpc: &[String], method: &str, params: Value) -> Result<Value, String> {
    json_rpc_call(rpc, method, params, Duration::from_secs(5))
        .await
        .map_err(|_| UNAVAILABLE.into())
}

async fn chain(rpc: &[String]) -> Result<(), String> {
    if quantity(&read(rpc, "eth_chainId", json!([])).await?)? != BASE_MAINNET_CHAIN_ID {
        return Err(UNAVAILABLE.into());
    }
    Ok(())
}

/// Read one address only. The balance and start block must come from the
/// same Base endpoint. The contract and units are fixed by this adapter.
pub async fn payer_balance(address: &str) -> Result<(u64, u64), String> {
    let data = encode_hex_0x(&crate::integration_kit::encode_erc20_balance_of(address)?);
    for url in DEFAULT_BASE_MAINNET_RPCS {
        let rpc = [url.to_string()];
        if chain(&rpc).await.is_ok()
            && let Ok(at) = read(&rpc, "eth_blockNumber", json!([])).await
            && let Ok(block) = quantity(&at)
            && let Ok(units) = read(&rpc, "eth_call", json!([{"to":TOKEN,"data":data},at])).await
            && let Some(hex) = units.as_str()
            && decode_hex_fixed::<32>(hex, "USDC balance").is_ok()
            && let Ok(balance) = quantity(&units)
        {
            return Ok((block, balance));
        }
    }
    Err("Could not verify USDC on Base. Refresh the balance.".into())
}

fn from_receipt(
    receipt: &Value,
    row: &TopupReceipt,
    event: &Value,
    cancelled: bool,
) -> Result<Evidence, String> {
    let tx = event["transactionHash"].as_str().ok_or(UNAVAILABLE)?;
    decode_hex_fixed::<32>(tx, "transaction")?;
    let block = event["blockHash"].as_str().ok_or(UNAVAILABLE)?;
    decode_hex_fixed::<32>(block, "block")?;
    if !equals(&receipt["transactionHash"], tx)
        || !equals(&receipt["blockHash"], block)
        || quantity(&receipt["blockNumber"])? != quantity(&event["blockNumber"])?
        || quantity(&receipt["status"])? != 1
    {
        return Err(UNAVAILABLE.into());
    }
    let index = quantity(&event["logIndex"])?;
    let logs = receipt["logs"].as_array().ok_or(UNAVAILABLE)?;
    let log_at = |n| {
        logs.iter().find(|l| {
            quantity(&l["logIndex"]) == Ok(n)
                && equals(&l["transactionHash"], tx)
                && equals(&l["address"], TOKEN)
                && l["removed"] != true
                && equals(&l["blockHash"], block)
        })
    };
    let used = log_at(index).ok_or(UNAVAILABLE)?;
    if used["topics"] != event["topics"] || used["data"] != "0x" {
        return Err(UNAVAILABLE.into());
    }
    if cancelled {
        return Ok(Evidence::Cancelled);
    }
    // The token emits Transfer immediately after AuthorizationUsed. A transfer
    // anywhere else in the same transaction cannot establish this debit.
    let Some(transfer) = index.checked_add(1).and_then(log_at) else {
        return Ok(Evidence::UsedUnknown);
    };
    let topics = transfer["topics"].as_array().ok_or(UNAVAILABLE)?;
    if topics.len() != 3
        || !equals(
            &topics[0],
            &keccak256_hex(b"Transfer(address,address,uint256)"),
        )
        || !equals(&topics[1], &word(&row.payer)?)
        || !equals(&topics[2], &word(&row.pay_to)?)
        || !equals(
            &transfer["data"],
            &format!("0x{:064x}", row.amount_micro_usd),
        )
    {
        return Ok(Evidence::UsedUnknown);
    }
    Ok(Evidence::Paid(tx.to_owned(), None))
}

async fn inspect(rpc: &[String], row: &TopupReceipt, tag: &str) -> Result<Evidence, String> {
    chain(rpc).await?;
    let block = read(rpc, "eth_getBlockByNumber", json!([tag, false])).await?;
    let end = quantity(&block["number"])?;
    let time = quantity(&block["timestamp"])?;
    let payer = word(&row.payer)?;
    let mut query = evm_selector("authorizationState(address,bytes32)").to_vec();
    query.extend(addr_to_word(&row.payer, false)?);
    query.extend(decode_hex_fixed::<32>(&row.nonce_hex, "authorization")?);
    let resp = read(
        rpc,
        "eth_call",
        json!([{"to":TOKEN,"data":encode_hex_0x(&query)},block["number"]]),
    )
    .await?;
    let state = resp.as_str().ok_or(UNAVAILABLE)?;
    let data = decode_hex_fixed::<32>(state, "authorization state")?;
    if data[..31].iter().any(|v| *v != 0) || data[31] > 1 || row.from_block.is_some_and(|b| b > end)
    {
        return Err(UNAVAILABLE.into());
    }
    if data[31] == 0 {
        return if time >= row.valid_before {
            Ok(Evidence::ExpiredUnused)
        } else {
            Ok(Evidence::Open)
        };
    }
    let start = row.from_block.unwrap_or_else(|| end.saturating_sub(1_999));
    let last = end.min(start.saturating_add(1_999));
    let used = keccak256_hex(b"AuthorizationUsed(address,bytes32)");
    let cancelled = keccak256_hex(b"AuthorizationCanceled(address,bytes32)");
    let events = read(
        rpc,
        "eth_getLogs",
        json!([{
            "address": TOKEN, "fromBlock":format!("0x{start:x}"),"toBlock":format!("0x{last:x}"),
            "topics":[[used,cancelled],payer,row.nonce_hex]
        }]),
    )
    .await?;
    let [event] = events.as_array().ok_or(UNAVAILABLE)?.as_slice() else {
        return Ok(Evidence::UsedUnknown);
    };
    let topics = event["topics"].as_array().ok_or(UNAVAILABLE)?;
    if event["removed"] != false
        || !equals(&event["address"], TOKEN)
        || !(start..=last).contains(&quantity(&event["blockNumber"])?)
        || topics.len() != 3
        || !equals(&topics[1], &payer)
        || !equals(&topics[2], &row.nonce_hex)
        || !(equals(&topics[0], &used) || equals(&topics[0], &cancelled))
    {
        return Err(UNAVAILABLE.into());
    }
    let receipt = read(
        rpc,
        "eth_getTransactionReceipt",
        json!([event["transactionHash"]]),
    )
    .await?;
    let mut proof = from_receipt(&receipt, row, event, equals(&topics[0], &cancelled))?;
    if tag == "finalized"
        && let Evidence::Paid(tx, deposit) = &mut proof
        && row.buyer.is_some()
        && row.payer_id.is_some()
    {
        // The transfer remains paid even if the separate credit is not yet provable.
        *deposit = sweep::credit(rpc, row, tx, quantity(&event["blockNumber"])?, end)
            .await
            .ok();
    }
    Ok(proof)
}

pub(super) async fn status(row: &TopupReceipt, for_resume: bool) -> Result<Evidence, String> {
    // Resume needs a current unused authorization. Only finalized evidence can
    // settle the debit or release a reservation.
    let tag = if for_resume { "latest" } else { "finalized" };
    for url in DEFAULT_BASE_MAINNET_RPCS {
        if let Ok(proof) = inspect(&[url.to_string()], row, tag).await {
            return Ok(proof);
        }
    }
    Err(UNAVAILABLE.into())
}
