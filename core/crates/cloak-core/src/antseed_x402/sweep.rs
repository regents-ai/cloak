//! Confirm a single-source credit on Base. If another deposit or withdrawal
//! overlaps, leave delivery open. A change in the buyer's balance is not proof.
use super::*;

// Antseed 4263256e, packages/node/src/payments/generated-contract-addresses.ts
const RELAY: &str = "0x34a44542e76f9b4cff3a31902eDF14AbF2C3B3DD";
const DEPOSITS: &str = "0x0F7a3a8f4Da01637d1202bb5443fcF7F88F99fD2";
// Same attribution window as apps/cli/src/gateway/services/deposits.ts.
const SOURCE_WINDOW: u64 = 999;

/// Pin the advertised fee to the same relay that must issue the receipt.
pub(in crate::antseed_x402) async fn verify_fee() -> Result<(), String> {
    let data = encode_hex_0x(&evm_selector("FEE()"));
    for url in DEFAULT_BASE_MAINNET_RPCS {
        let rpc = [url.to_string()];
        if chain(&rpc).await.is_ok()
            && let Ok(fee) =
                read(&rpc, "eth_call", json!([{"to":RELAY,"data":data},"latest"])).await
            && let Ok(amount) = quantity(&fee)
        {
            if amount == ANTSEED_X402_SWEEP_FEE_MICRO_USD {
                return Ok(());
            }
            return Err(
                "Antseed’s relay fee changed. Refresh the payment details before paying.".into(),
            );
        }
    }
    Err("Couldn’t verify the Antseed relay fee on Base.".into())
}

fn proved(receipt: &Value, row: &TopupReceipt, tx: &str, block_hash: &str) -> Result<(), String> {
    let buyer = word(&row.pay_to)?;
    let net = row
        .amount_micro_usd
        .checked_sub(ANTSEED_X402_SWEEP_FEE_MICRO_USD)
        .ok_or(UNAVAILABLE)?;
    let deposit = keccak256_hex(b"Deposited(address,uint256)");
    let sweep = keccak256_hex(b"SweepExecuted(address,address,uint256,uint256,bytes32)");
    let fee = ANTSEED_X402_SWEEP_FEE_MICRO_USD;
    let mut deposits = 0;
    let mut sweeps = 0;
    for log in receipt["logs"].as_array().ok_or(UNAVAILABLE)? {
        if log["removed"] == true
            || !equals(&log["blockHash"], block_hash)
            || !equals(&log["transactionHash"], tx)
        {
            return Err(UNAVAILABLE.into());
        }
        let topics = log["topics"].as_array().ok_or(UNAVAILABLE)?;
        if topics.len() == 2
            && equals(&log["address"], DEPOSITS)
            && equals(&topics[0], &deposit)
            && equals(&topics[1], &buyer)
            && equals(&log["data"], &format!("0x{net:064x}"))
        {
            deposits += 1;
        }
        if topics.len() == 3
            && equals(&log["address"], RELAY)
            && equals(&topics[0], &sweep)
            && equals(&topics[1], &buyer)
            && let Some(data) = log["data"].as_str()
            && decode_hex_fixed::<96>(data, "sweep").is_ok()
            && data
                .to_ascii_lowercase()
                .starts_with(&format!("0x{net:064x}{fee:064x}"))
        {
            sweeps += 1;
        }
    }
    if deposits != 1 || sweeps != 1 {
        return Err(UNAVAILABLE.into());
    }
    Ok(())
}

pub(super) async fn credit(
    rpc: &[String],
    row: &TopupReceipt,
    paid: &str,
    start: u64,
    finalized: u64,
) -> Result<String, String> {
    let buyer = row.buyer.as_deref().ok_or(UNAVAILABLE)?;
    let limit = finalized.min(start.saturating_add(SOURCE_WINDOW));
    let transfer = keccak256_hex(b"Transfer(address,address,uint256)");
    let wallet = word(buyer)?;
    let outgoing = read(
        rpc,
        "eth_getLogs",
        json!([{
            "address": TOKEN, "fromBlock":format!("0x{start:x}"), "toBlock":format!("0x{limit:x}"),
            "topics":[transfer,wallet]
        }]),
    )
    .await?;
    let first = outgoing
        .as_array()
        .ok_or(UNAVAILABLE)?
        .first()
        .ok_or(UNAVAILABLE)?;
    let end = quantity(&first["blockNumber"])?;
    let tx = first["transactionHash"].as_str().ok_or(UNAVAILABLE)?;
    let block_hash = first["blockHash"].as_str().ok_or(UNAVAILABLE)?;
    decode_hex_fixed::<32>(tx, "sweep")?;
    decode_hex_fixed::<32>(block_hash, "block")?;
    if !(start..=limit).contains(&end)
        || first["removed"] != false
        || !equals(&first["address"], TOKEN)
        || !equals(&first["topics"][0], &transfer)
        || !equals(&first["topics"][1], &wallet)
        || !equals(&first["topics"][2], &word(RELAY)?)
        || !equals(&first["data"], &format!("0x{:064x}", row.amount_micro_usd))
    {
        return Err(UNAVAILABLE.into());
    }
    let incoming = read(
        rpc,
        "eth_getLogs",
        json!([{
            "address":TOKEN,"fromBlock":format!("0x{start:x}"),"toBlock":format!("0x{end:x}"),
            "topics":[transfer,null,wallet]
        }]),
    )
    .await?;
    let [source] = incoming.as_array().ok_or(UNAVAILABLE)?.as_slice() else {
        return Err(UNAVAILABLE.into());
    };
    if !equals(&source["transactionHash"], paid)
        || source["removed"] != false
        || !equals(&source["address"], TOKEN)
        || !equals(&source["topics"][0], &transfer)
        || !equals(&source["topics"][1], &word(&row.payer)?)
        || !equals(&source["topics"][2], &wallet)
        || source["data"] != first["data"]
        || quantity(&source["blockNumber"])? != start
        || (start == end && quantity(&source["logIndex"])? >= quantity(&first["logIndex"])?)
    {
        return Err(UNAVAILABLE.into());
    }
    // Refuse mixed funding, including an earlier balance predating our block.
    let calldata = encode_hex_0x(&crate::integration_kit::encode_erc20_balance_of(buyer)?);
    let parent = format!("0x{:x}", start.checked_sub(1).ok_or(UNAVAILABLE)?);
    let prior = read(
        rpc,
        "eth_call",
        json!([{"to":TOKEN,"data":calldata},parent]),
    )
    .await?;
    if prior.as_str() != Some(&format!("0x{:064x}", 0)) {
        return Err(UNAVAILABLE.into());
    }
    let receipt = read(rpc, "eth_getTransactionReceipt", json!([tx])).await?;
    if !equals(&receipt["transactionHash"], tx)
        || !equals(&receipt["blockHash"], block_hash)
        || quantity(&receipt["status"])? != 1
        || quantity(&receipt["blockNumber"])? != end
        || !receipt["logs"]
            .as_array()
            .ok_or(UNAVAILABLE)?
            .iter()
            .any(|l| {
                l["topics"] == first["topics"]
                    && l["data"] == first["data"]
                    && equals(&l["address"], TOKEN)
            })
    {
        return Err(UNAVAILABLE.into());
    }
    proved(&receipt, row, tx, block_hash)?;
    Ok(tx.into())
}
