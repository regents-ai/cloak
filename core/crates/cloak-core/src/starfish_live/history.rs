//! Public-only input to the offline Starfish scanner. No wallet identifier is
//! transmitted. Require matching finalized header, state, and Published logs
//! from independently hosted Ethereum RPCs, with no single-provider fallback.
use super::*;
use sha2::{Digest, Sha256};

const START: u64 = 26_645_808;
const PUBLISHED: &str = "0x48e8ae899223da1e5ce9475cb52ee864ebe68cc2f92e86ed0c97fe7af17be6e4";
const MAX_BYTES: usize = 128 * 1024 * 1024;
const INCONSISTENT: &str =
    "Ethereum providers disagree or returned incomplete Starfish history. Try again later.";

fn bad() -> StarfishLiveError {
    err("starfish_checkpoint", INCONSISTENT)
}

fn parse(body: &[u8]) -> Result<Value, String> {
    let mut v: Value = serde_json::from_slice(body).map_err(|_| INCONSISTENT)?;
    if v["id"] != 1 || v["jsonrpc"] != "2.0" || !v["error"].is_null() || v["result"].is_null() {
        return Err(INCONSISTENT.into());
    }
    Ok(v["result"].take())
}

async fn read(
    tor: &TorSocksResolver,
    rpc: &str,
    method: &str,
    params: Value,
) -> Result<Value, StarfishLiveError> {
    let payload = json!({"jsonrpc":"2.0","method":method,"params":params,"id":1});
    Ok(post_read(tor, &[rpc], &payload, parse).await?.1)
}

fn quantity(v: &Value) -> Result<u64, StarfishLiveError> {
    v.as_str()
        .and_then(|s| s.strip_prefix("0x"))
        .and_then(|s| u64::from_str_radix(s, 16).ok())
        .ok_or_else(bad)
}

async fn finalized(
    tor: &TorSocksResolver,
    rpc: &str,
) -> Result<(u64, String, u64), StarfishLiveError> {
    let v = read(
        tor,
        rpc,
        "eth_getBlockByNumber",
        json!(["finalized", false]),
    )
    .await?;
    let hash = v["hash"].as_str().ok_or_else(bad)?;
    parse_bytes32_strict(hash, false).map_err(|_| bad())?;
    let number = quantity(&v["number"])?;
    let time = quantity(&v["timestamp"])?;
    if !(START..=START + 5_000_000).contains(&number)
        || Utc::now().timestamp().abs_diff(time as i64) > 3600
    {
        return Err(bad());
    }
    Ok((number, hash.to_owned(), time))
}

fn calls(block: u64) -> Value {
    let mut batch = vec![json!({"jsonrpc":"2.0","method":"eth_chainId","params":[],"id":1})];
    let selectors = [
        "height()",
        "state()",
        "frozen()",
        "successor()",
        "TAC()",
        "SWITCHED_TAC()",
    ]
    .map(|s| encode_call_words(s, &[]));
    for data in selectors
        .into_iter()
        .chain((1..=4).map(|i| encode_call_words("capOf(bytes32)", &[u64_to_word(i)])))
    {
        let mut v =
            EvmRpcClient::eth_call_request(batch.len() as u64 + 1, STARFISH_MAINNET_LANDER, &data);
        v["params"][1] = json!(format!("0x{block:x}"));
        batch.push(v);
    }
    Value::Array(batch)
}

fn checkpoint(values: &[String], head: &(u64, String, u64)) -> Result<(Value, u64), String> {
    if values.len() != 11 || values[0] != "0x1" {
        return Err(INCONSISTENT.into());
    }
    let height = decode_u64(&values[1])?;
    let state = decode_b32(&values[2])?;
    let frozen = decode_u64(&values[3])?;
    let tac = decode_addr(&values[5])?;
    let switched = decode_addr(&values[6])?;
    if height > 100_000 || frozen > 1 || state == [0; 32] || tac == [0; 20] || switched == [0; 20] {
        return Err(INCONSISTENT.into());
    }
    let caps = values[7..]
        .iter()
        .map(|s| decode_u64(s).map(|v| v.to_string()))
        .collect::<Result<Vec<_>, _>>()?;
    Ok((
        json!({
            "chainId":1,"lander":STARFISH_MAINNET_LANDER,"height":height,"state":encode_hex_0x(&state),
            "frozen":frozen==1,"retired":decode_addr(&values[4])? != [0;20],
            "tac":encode_hex_0x(&tac),"switchedTac":encode_hex_0x(&switched),"caps":caps,
            "ethereumBlock":head.0,"blockHash":head.1,"timestamp":head.2
        }),
        height,
    ))
}

async fn logs(
    tor: &TorSocksResolver,
    rpc: &str,
    start: u64,
    end: u64,
) -> Result<Vec<Value>, StarfishLiveError> {
    let filter = json!({"address":STARFISH_MAINNET_LANDER,"topics":[PUBLISHED],
        "fromBlock":format!("0x{start:x}"),"toBlock":format!("0x{end:x}")});
    let result = read(tor, rpc, "eth_getLogs", json!([filter])).await?;
    let Value::Array(logs) = result else {
        return Err(bad());
    };
    logs.into_iter()
        .map(|entry| {
            let data = entry["data"].as_str().ok_or_else(bad)?;
            if entry["removed"] != false
                || entry["address"] != STARFISH_MAINNET_LANDER
                || entry["topics"][0] != PUBLISHED
                || entry["topics"].as_array().map(Vec::len) != Some(2)
                || !(start..=end).contains(&quantity(&entry["blockNumber"])?)
                || data.len() < 2 + 576 * 2
                || !data.starts_with("0x")
                || !data.len().is_multiple_of(2)
                || !data[2..].bytes().all(|b| b.is_ascii_hexdigit())
            {
                return Err(bad());
            }
            Ok(json!({"address":STARFISH_MAINNET_LANDER,"topics":entry["topics"],"data":data}))
        })
        .collect()
}

/// Export bytes plus a digest to compare in the offline terminal. Fail closed
/// on missing heights, oversized data, lock/cancel, or a provider disagreement.
pub async fn fetch(
    profile: SecurityProfile,
    offline: bool,
    proxy: Option<&str>,
    request_id: &str,
) -> Result<(Vec<u8>, String), StarfishLiveError> {
    enforce_tor_policy(profile, offline, proxy)?;
    let (mut cancel, _guard) = register_in_flight(Some(request_id), "Starfish history")?;
    let tor = TorSocksResolver::new(proxy.map(ToOwned::to_owned));
    tokio::select! {
        biased;
        _ = &mut cancel => Err(err("starfish_canceled", "History export canceled.")),
        res = tokio::time::timeout(Duration::from_secs(600), collect(&tor)) =>
            res.map_err(|_| err("starfish_timeout", "History export timed out. No file saved."))?,
    }
}

async fn collect(tor: &TorSocksResolver) -> Result<(Vec<u8>, String), StarfishLiveError> {
    let (left, right) = (ETH_RPCS[0], ETH_RPCS[1]);
    let (a, b) = tokio::try_join!(finalized(tor, left), finalized(tor, right))?;
    if a != b {
        return Err(bad());
    }
    let batch = calls(a.0);
    let (lhs, rhs) = (&[left], &[right]);
    let (x, y) = tokio::try_join!(
        post_tor_rpc_batch(tor, lhs, &batch, 11),
        post_tor_rpc_batch(tor, rhs, &batch, 11)
    )?;
    if x.1 != y.1 {
        return Err(bad());
    }
    let (mut snapshot, height) = checkpoint(&x.1, &a).map_err(|_| bad())?;
    let mut all = Vec::new();
    let mut size = 0usize;
    let mut from = START;
    let mut width = 2048;
    while from <= a.0 && all.len() < height as usize {
        let end = (from + width - 1).min(a.0);
        let pair = tokio::try_join!(logs(tor, left, from, end), logs(tor, right, from, end));
        let (x, y) = match pair {
            Err(e)
                if width > 1
                    && matches!(e.code, "starfish_oversized" | "starfish_bad_rpc_response") =>
            {
                width /= 2;
                continue;
            }
            res => res?,
        };
        if x != y {
            return Err(bad());
        }
        for entry in x {
            let next = all.len() + 1;
            if next > height as usize || entry["topics"][1] != format!("0x{next:064x}") {
                return Err(bad());
            }
            size += entry["data"].as_str().ok_or_else(bad)?.len() + 256;
            if size > MAX_BYTES {
                return Err(err(
                    "starfish_oversized",
                    "Starfish history exceeds 128 MiB.",
                ));
            }
            all.push(entry);
        }
        from = end + 1;
        width = (width * 2).min(2048);
    }
    if all.len() != height as usize {
        return Err(bad());
    }
    snapshot["logs"] = Value::Array(all);
    let bytes = serde_json::to_vec(&snapshot).map_err(|_| bad())?;
    if bytes.len() > MAX_BYTES {
        return Err(bad());
    }
    let digest = hex::encode(Sha256::digest(&bytes));
    Ok((bytes, digest))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_finalized_read_calls_and_complete_mainnet_metadata() {
        let payload = calls(START);
        let batch = payload.as_array().unwrap();
        assert_eq!(batch.len(), 11);
        for req in &batch[1..] {
            assert_eq!(req["method"], "eth_call");
            assert_eq!(req["params"][0]["to"], STARFISH_MAINNET_LANDER);
            assert_eq!(req["params"][1], format!("0x{START:x}"));
        }
        let head = (START, String::new(), 0);
        let mut values = vec![format!("0x{:064x}", 1); 11];
        values[0] = "0x1".into();
        let (snapshot, h) = checkpoint(&values, &head).unwrap();
        assert_eq!(h, 1);
        assert_eq!(snapshot["caps"], json!(["1", "1", "1", "1"]));
        values[0] = "0x2".into();
        assert!(checkpoint(&values, &head).is_err());
        assert!(parse(br#"{"jsonrpc":"2.0","id":1,"error":{"code":123}}"#).is_err());
    }
}
