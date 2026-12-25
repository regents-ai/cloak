//! Offline emergency-exit preparation. The caller independently checks the
//! checkpoint and authorizes release. No bind calldata, signer, or network.
use crate::replay::WalletState;
use crate::{LANDER, address};
use anyhow::{Context, Result, anyhow, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use tacit_wallet_v2::exodus::{EXITS_PER_CALL, Frozen, REVEAL_DELAY, commit_call};

const BIND_SETTLE: u64 = 86_400;
const INVALID: &str = "Invalid Starfish recovery evidence.";
const INCOMPLETE: &str = "The frozen tree and the wallet disagree about unspent notes.";
const UINT256_MAX: &str =
    "115792089237316195423570985008687907853269984665640564039457584007913129639935";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Commitment {
    hash: String,
    committed_at: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Binding {
    owner: String,
    to: String,
    committed_at: u64,
    bound_at: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Evidence {
    destination: String,
    timestamp: u64,
    commit: Option<Commitment>,
    binding: Option<Binding>,
    owed: Option<[String; 4]>,
}

fn call(data: &[u8]) -> Value {
    json!({
        "chainId": 1, "to": LANDER, "value": "0",
        "data": format!("0x{}", hex::encode(data))
    })
}

fn withdrawals(owed: &[String; 4], to: &[u8; 20]) -> Result<Vec<Value>> {
    let mut calls = Vec::new();
    for (i, amount) in owed.iter().enumerate() {
        if amount == "0" {
            continue;
        }
        ensure!(
            !amount.is_empty()
                && !amount.starts_with('0')
                && amount.bytes().all(|b| b.is_ascii_digit())
                && (amount.len() < UINT256_MAX.len()
                    || amount.len() == UINT256_MAX.len() && amount.as_str() <= UINT256_MAX),
            "Invalid Starfish credit."
        );
        // TacitBlocksV2.withdraw(bytes32 asset, address to) pays the named
        // address the entire credit at execution. No quoted amount in calldata.
        let mut data = [0; 68];
        data[..4].copy_from_slice(&[0x1b, 0x25, 0x8d, 0x50]);
        data[35] = (i + 1) as u8;
        data[48..].copy_from_slice(to);
        calls.push(call(&data));
    }
    Ok(calls)
}

fn exits(session: &WalletState, bound: [u8; 20], to: [u8; 20]) -> Result<Vec<Value>> {
    let wallet = &session.wallet;
    let frozen = Frozen::from_state(&session.state.to_bytes()).context(INVALID)?;
    let mut count = 0;
    for note in wallet.exodus_notes() {
        let spent = session.nfs.by_value.contains_key(&note.nullifier);
        ensure!(spent == note.spent.is_some(), INCOMPLETE);
        if !spent {
            count += 1;
        }
    }
    // The SDK excludes bad or missing witnesses. Check exact coverage before
    // returning any note openings, even for a partially valid batch.
    let notes = wallet
        .exodus_exits(&frozen, |nf| session.nfs.absent(nf))
        .map_err(anyhow::Error::msg)?;
    ensure!(notes.len() == count, INCOMPLETE);
    let calls = wallet
        .exodus_exit_calls(&notes, bound, to)
        .map_err(anyhow::Error::msg)?;
    ensure!(calls.len() == count.div_ceil(EXITS_PER_CALL), INCOMPLETE);
    Ok(calls.iter().map(|data| call(data)).collect())
}

/// The destination is supplied independently by the owner, never an agent.
/// The result may contain sensitive openings and must not be logged.
pub fn prepare_recovery(session: &WalletState, destination: &str) -> Result<Value> {
    let snapshot = &session.snapshot;
    session.checkpoint()?;
    ensure!(
        snapshot.frozen,
        "Recovery requires a frozen Starfish chain."
    );
    let raw = snapshot.recovery.as_ref().context(INVALID)?;
    ensure!(
        raw.get("commit").is_some()
            && raw.get("binding").is_some()
            && raw.get("owed").is_none_or(Value::is_array),
        INVALID
    );
    let evidence = Evidence::deserialize(raw).map_err(|_| anyhow!(INVALID))?;
    let to = address(destination)?;
    ensure!(
        destination == evidence.destination && destination == format!("0x{}", hex::encode(to)),
        "Confirm the original lowercase recovery address."
    );
    let now = snapshot.timestamp;
    ensure!(evidence.timestamp == now, INVALID);
    let wallet = &session.wallet;
    let hash = wallet.exodus_commitment(to).map_err(anyhow::Error::msg)?;
    let plan = |stage: &str, calls: Vec<Value>| json!({ "stage": stage, "destination": destination, "calls": calls });
    let Some(commit) = evidence.commit else {
        ensure!(
            evidence.binding.is_none() && evidence.owed.is_none(),
            INVALID
        );
        if wallet.exodus_notes().all(|note| note.spent.is_some()) {
            return Ok(plan("noUnspentNotes", vec![]));
        }
        return Ok(plan("commit", vec![call(&commit_call(&hash))]));
    };
    ensure!(
        commit.hash == format!("0x{}", hex::encode(hash))
            && (1..=now).contains(&commit.committed_at),
        "Commitment differs from the wallet, address or checkpoint."
    );
    let bind_at = commit.committed_at + REVEAL_DELAY;
    let Some(binding) = evidence.binding else {
        ensure!(evidence.owed.is_none(), INVALID);
        // Binding publicly reveals two keys. Never construct it from a snapshot.
        let stage = if now < bind_at {
            "waitForBind"
        } else {
            "bindExternally"
        };
        let mut result = plan(stage, vec![]);
        result["bindAt"] = json!(bind_at);
        return Ok(result);
    };
    ensure!(
        binding.owner == format!("0x{}", hex::encode(wallet.exodus_owner()))
            && binding.to == destination
            && binding.committed_at == commit.committed_at
            && (bind_at..=now).contains(&binding.bound_at),
        "Binding differs from the owner, payout, commitment or checkpoint."
    );
    let exit_at = binding.bound_at + BIND_SETTLE;
    if now < exit_at {
        let mut result = plan("waitForExit", vec![]);
        result["exitAt"] = json!(exit_at);
        return Ok(result);
    }
    if let Some(owed) = evidence.owed {
        let calls = withdrawals(&owed, &to)?;
        let stage = if calls.is_empty() {
            "noCredits"
        } else {
            "withdraw"
        };
        return Ok(plan(stage, calls));
    }
    let calls = exits(session, address(&binding.to)?, to)?;
    let stage = if calls.is_empty() {
        "noUnspentNotes"
    } else {
        "exit"
    };
    Ok(plan(stage, calls))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::replay::fixture;
    use sha2::{Digest, Sha256};

    // Captured from the pinned JS/WASM wallet using the same disposable root,
    // destination and one 100_000_000-unit ETH deposit as the native fixture.
    const DESTINATION: &str = "0x0707070707070707070707070707070707070707";
    const HASH: &str = "0x4ffd67afbae1a15abf48c8adb0b1b2ee848be5b5878f2e3dc69c3c848108b53c";
    const OWNER: &str = "0x1355bbad75050429367da8a600893afc631fdec021f3135b1e4e435a1f940613";
    const COMMITTED: u64 = 1_800_000_000;
    const BOUND: u64 = COMMITTED + 3_600;
    const PAYABLE: u64 = BOUND + 86_400;

    fn evidence(timestamp: u64) -> Value {
        json!({
            "timestamp": timestamp,
            "destination": DESTINATION,
            "commit": { "hash": HASH, "committedAt": COMMITTED },
            "binding": {
                "owner": OWNER, "to": DESTINATION, "committedAt": COMMITTED, "boundAt": BOUND
            }
        })
    }

    fn plan(session: &mut WalletState, evidence: Value) -> Result<Value> {
        session.snapshot.timestamp = evidence["timestamp"].as_u64().unwrap();
        session.snapshot.recovery = Some(evidence);
        prepare_recovery(session, DESTINATION)
    }

    #[test]
    fn recovery_matches_wasm_and_never_returns_a_binding_call() {
        let mut session = fixture(&[(1, 100_000_000)]);
        let mut first = evidence(COMMITTED);
        first["commit"] = Value::Null;
        first["binding"] = Value::Null;
        assert!(plan(&mut session, first.clone()).is_err());
        session.snapshot.frozen = true;
        let result = plan(&mut session, first).unwrap();
        assert_eq!(result["stage"], "commit");
        assert_eq!(
            result["calls"][0]["data"],
            format!("0xf14fcbc8{}", &HASH[2..])
        );
        for (now, stage) in [(BOUND - 1, "waitForBind"), (BOUND, "bindExternally")] {
            let mut unbound = evidence(now);
            unbound["binding"] = Value::Null;
            assert_eq!(
                plan(&mut session, unbound).unwrap(),
                json!({
                    "stage": stage, "destination": DESTINATION, "calls": [], "bindAt": BOUND
                })
            );
        }
        assert_eq!(
            plan(&mut session, evidence(PAYABLE - 1)).unwrap(),
            json!({
                "stage": "waitForExit", "destination": DESTINATION, "calls": [], "exitAt": PAYABLE
            })
        );
        let ready = plan(&mut session, evidence(PAYABLE)).unwrap();
        assert_eq!(ready["stage"], "exit");
        let call = &ready["calls"][0];
        assert_eq!(call["to"], LANDER);
        assert_eq!(call["chainId"], 1);
        assert_eq!(call["value"], "0");
        let bytes = hex::decode(&call["data"].as_str().unwrap()[2..]).unwrap();
        assert_eq!(
            hex::encode(Sha256::digest(bytes)),
            "9f56ec86498c241832260b767f3af70699882681b3b6d09cd6ee66a72300ee05"
        );
    }

    #[test]
    fn exits_all_assets_in_five_note_batches_and_rechecks_frozen_tree() {
        let mut session = fixture(&[(1, 10), (2, 20), (3, 30), (4, 40), (2, 50), (1, 60)]);
        session.snapshot.frozen = true;
        let result = plan(&mut session, evidence(PAYABLE)).unwrap();
        let calls = result["calls"].as_array().unwrap();
        assert_eq!(calls.len(), 2);
        for (tx, count) in calls.iter().zip([5, 1]) {
            let data = tx["data"].as_str().unwrap();
            assert!(data.starts_with(&format!("0x28d69d47{}", &OWNER[2..])));
            assert_eq!(data.len(), 10 + 64 * (3 + 76 * count));
        }
        session.nfs.insert(&[9; 32]);
        assert!(plan(&mut session, evidence(PAYABLE)).is_err());
    }

    #[test]
    fn conflicting_readings_and_arbitrary_key_material_are_refused() {
        let mut session = fixture(&[(1, 100_000_000)]);
        session.snapshot.frozen = true;
        for (path, invalid) in [
            ("/commit/hash", json!(OWNER)),
            ("/commit/committedAt", json!(0)),
            ("/binding/boundAt", json!(BOUND - 1)),
            ("/binding/boundAt", json!(PAYABLE + 1)),
            ("/binding/owner", json!(HASH)),
            ("/binding/to", json!(LANDER)),
            ("/destination", json!(LANDER)),
            ("/commit", Value::Null),
        ] {
            let mut changed = evidence(PAYABLE);
            *changed.pointer_mut(path).unwrap() = invalid;
            assert!(plan(&mut session, changed).is_err());
        }
        let mut extra = evidence(PAYABLE);
        extra["binding"]["bindKey"] = json!("never echo this");
        assert_eq!(plan(&mut session, extra).unwrap_err().to_string(), INVALID);
        session.snapshot.recovery = Some(evidence(PAYABLE + 1));
        assert!(prepare_recovery(&session, DESTINATION).is_err());
        session.snapshot.recovery = Some(evidence(PAYABLE));
        assert!(prepare_recovery(&session, LANDER).is_err());
    }

    #[test]
    fn withdrawal_review_uses_only_nonzero_credits_at_the_bound_address() {
        let mut session = fixture(&[(1, 100_000_000)]);
        session.snapshot.frozen = true;
        let mut credits = evidence(PAYABLE);
        credits["owed"] = json!(["0", UINT256_MAX, "0", "0"]);
        let result = plan(&mut session, credits.clone()).unwrap();
        assert_eq!(result["stage"], "withdraw");
        assert_eq!(result["calls"].as_array().unwrap().len(), 1);
        assert_eq!(
            result["calls"][0]["data"],
            format!("0x1b258d50{:064x}{:0>64}", 2, &DESTINATION[2..])
        );
        for invalid in ["00", "-1", "1.0", "", &"9".repeat(78)] {
            credits["owed"][1] = json!(invalid);
            assert!(plan(&mut session, credits.clone()).is_err());
        }
    }
}
