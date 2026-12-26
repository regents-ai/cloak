//! A matching, finalized Tempo transfer is evidence of payment while credits
//! are pending. RPC failure, a hash alone or a different transfer proves nothing.
use super::*;
use crate::colony_crypto::keccak256_hex;
use crate::integration_kit::{addr_to_word, parse_hex_u64};

fn matches(value: &Value, expected: &str) -> bool {
    value
        .as_str()
        .is_some_and(|s| s.eq_ignore_ascii_case(expected))
}

fn transfer_fee(row: &OpenRouterPurchaseRecord, receipt: &Value, tx: &str) -> Option<u64> {
    if !matches(&receipt["transactionHash"], tx)
        || !matches(&receipt["status"], "0x1")
        || !matches(&receipt["from"], &row.payer)
        || !is_tx_hash_66(receipt["blockHash"].as_str()?)
    {
        return None;
    }
    let topics = [
        keccak256_hex(b"TransferWithMemo(address,address,uint256,bytes32)"),
        encode_hex_0x(&addr_to_word(&row.payer, true).ok()?),
        encode_hex_0x(&addr_to_word(&row.recipient, true).ok()?),
        row.transfer_memo.clone()?,
    ];
    let amount = format!("0x{:064x}", row.total_micro_usd);
    let valid = receipt["logs"]
        .as_array()?
        .iter()
        .filter(|log| {
            matches(&log["address"], row.token.contract())
                && matches(&log["transactionHash"], tx)
                && log["blockHash"] == receipt["blockHash"]
                && log["removed"] != true
                && matches(&log["data"], &amount)
                && log["topics"].as_array().is_some_and(|ts| {
                    ts.len() == topics.len() && ts.iter().zip(&topics).all(|(a, b)| matches(a, b))
                })
        })
        .count();
    if valid != 1 {
        return None;
    }
    if row.fee_payer {
        return Some(0);
    }
    let gas = parse_hex_u128(receipt["gasUsed"].as_str()?).ok()?;
    let price = parse_hex_u128(receipt["effectiveGasPrice"].as_str()?).ok()?;
    if gas > TEMPO_DEFAULT_SPONSORED_GAS_LIMIT.into() || price > TEMPO_MAX_FEE_PER_GAS {
        return None;
    }
    Some(network_fee(gas, price))
}

impl OpenRouterPurchaseRecord {
    /// A status lookup has no signing authority. Only update this exact purchase.
    pub async fn observe_tempo_transfer(&self, client: reqwest::Client) -> Option<u64> {
        let tx = self.tx_hash.as_deref().filter(|h| is_tx_hash_66(h))?;
        if self.evidence_conflict
            || self.transfer_memo.is_none()
            || self.chain_id != OPENROUTER_TEMPO_CHAIN_ID
        {
            return None;
        }
        let rpc = EvmRpcClient::single(OPENROUTER_TEMPO_RPC_URL, client, None);
        let chain = EvmRpcClient::json_rpc_request(1, "eth_chainId", json!([]));
        let batch = [
            chain.clone(),
            EvmRpcClient::json_rpc_request(2, "eth_getTransactionReceipt", json!([tx])),
            EvmRpcClient::json_rpc_request(3, "eth_getBlockByNumber", json!(["finalized", false])),
        ];
        let (_, replies) = rpc
            .post_batch(&batch, Some(self.chain_id), "Tempo")
            .await
            .ok()?;
        let receipt = replies.get(&2)?.get("result")?;
        let fee = transfer_fee(self, receipt, tx)?;
        let number = receipt["blockNumber"].as_str()?;
        let head = &replies.get(&3)?["result"];
        if parse_hex_u64(head["number"].as_str()?).ok()? < parse_hex_u64(number).ok()? {
            return None;
        }
        let batch = [
            chain,
            EvmRpcClient::json_rpc_request(2, "eth_getBlockByNumber", json!([number, false])),
        ];
        let (_, blocks) = rpc
            .post_batch(&batch, Some(self.chain_id), "Tempo")
            .await
            .ok()?;
        let block = blocks.get(&2)?.get("result")?;
        (block["hash"] == receipt["blockHash"]
            && block["number"] == receipt["blockNumber"]
            && block["transactions"]
                .as_array()?
                .iter()
                .any(|h| matches(h, tx)))
        .then_some(fee)
    }
}

pub(super) fn network_fee(gas: u128, price: u128) -> u64 {
    // Bounded by the signed transaction's gas limit and fee cap.
    (gas * price).div_ceil(1_000_000_000_000) as u64
}
