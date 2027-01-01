//! Coinbase for Agents reads used by Cloak {Predict}. The only text sent to
//! search is the submitted query or the fixed public H100 example.
//! Prices are last trades. No previews, orders, balances or trading permissions.
use super::{
    CoinbaseAuthState, CoinbasePosture, LOCAL_CLI_TIMEOUT, NETWORK_CLI_TIMEOUT, extract_json,
    load_coinbase_journal_read_only, locate_coinbase_binary, parse_env_status_output,
    run_coinbase_read, validate_env_name,
};
use serde_json::Value;
use std::path::Path;

#[derive(Clone, PartialEq, Eq)]
pub struct Connection {
    pub env: String,
    pub login: &'static str,
    // Used only to reject results from a different account, never projected.
    identity: Option<String>,
}

pub fn connection(dir: &Path, posture: CoinbasePosture) -> Result<Connection, String> {
    if let Some(reason) = posture.block_reason() {
        return Err(reason.into());
    }
    let env = validate_env_name(&load_coinbase_journal_read_only(dir)?.active_env)?;
    let bin = locate_coinbase_binary().ok_or("Install the Coinbase CLI to read markets.")?;
    let (code, out, err) = run_coinbase_read(
        &bin,
        &["env".into(), env.clone(), "--status".into()],
        LOCAL_CLI_TIMEOUT,
    )
    .map_err(|_| "Couldn’t check Coinbase. Open Coinbase to reconnect.")?;
    if code == 127 && err.contains("node") {
        return Err("Coinbase needs Node.js. Check the CLI installation.".into());
    }
    let (login, identity) = match parse_env_status_output(code, &out, &err) {
        CoinbaseAuthState::DeviceLoginActive { account, .. } if code == 0 => {
            ("Device login", account)
        }
        CoinbaseAuthState::CdpKeyActive { key_id_masked } if code == 0 => {
            ("API connection", Some(key_id_masked))
        }
        _ => return Err("Connect your Coinbase account with View access, then refresh.".into()),
    };
    Ok(Connection {
        env,
        login,
        identity,
    })
}

pub enum Read<'a> {
    Controls,
    Events,
    Search(&'a str),
    Event(&'a str),
    Products(&'a str),
    Contract(&'a str),
    Ticker(&'a str),
}

// Never allow an identifier from an outside response to become a CLI option.
pub fn market_id(s: &str) -> bool {
    s.len() <= 180
        && s.starts_with(|c: char| c.is_ascii_alphanumeric())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-._:".contains(&b))
}

fn key(s: &str) -> Result<&str, String> {
    market_id(s)
        .then_some(s)
        .ok_or_else(|| "Unrecognized Coinbase identifier.".into())
}

impl Connection {
    pub fn read(
        &self,
        dir: &Path,
        posture: CoinbasePosture,
        request: Read<'_>,
    ) -> Result<Value, String> {
        if let Some(reason) = posture.block_reason() {
            return Err(reason.into());
        }
        if load_coinbase_journal_read_only(dir)?.active_env != self.env {
            return Err("Coinbase connection changed. Refresh markets.".into());
        }
        let parameter;
        let args = match request {
            Read::Controls => vec!["agent-controls"],
            Read::Events => vec!["markets", "events", "list", "status==open", "pageSize==100"],
            Read::Search(query) => {
                let query = query.trim();
                if query.is_empty()
                    || query.chars().count() > 240
                    || query.chars().any(char::is_control)
                {
                    return Err("Use a short, single-line Coinbase search.".into());
                }
                parameter = format!("query=={query}");
                vec![
                    "markets",
                    "search",
                    &parameter,
                    "types==prediction",
                    "intent==global",
                    "pageSize==10",
                ]
            }
            Read::Event(id) => vec!["markets", "events", "get", key(id)?],
            Read::Products(id) => {
                parameter = format!("event=={}", key(id)?);
                vec!["markets", "products", "list", &parameter, "pageSize==100"]
            }
            Read::Contract(symbol) => vec!["markets", "products", "get", key(symbol)?],
            Read::Ticker(symbol) => vec!["markets", "products", "ticker", "get", key(symbol)?],
        };
        let args: Vec<String> = args
            .into_iter()
            .chain(["-e", self.env.as_str()])
            .map(str::to_owned)
            .collect();
        let bin = locate_coinbase_binary().ok_or("Install the Coinbase CLI to read markets.")?;
        match run_coinbase_read(&bin, &args, NETWORK_CLI_TIMEOUT) {
            Ok((0, output, _)) => extract_json(&output)
                .ok_or_else(|| "Unrecognized Coinbase response.".into()),
            Ok((_, output, error)) if [&error, &output].iter().any(|s|
                s.contains("Device sessions require a generated Agent API operation on the bound Agent API")) =>
                Err("Signed in. This version of the Coinbase CLI can’t read markets with device login.".into()),
            Err((true, _)) => Err("Coinbase didn’t reply in time. Try again.".into()),
            _ => Err("Couldn’t read Coinbase. Check the account and its market access.".into()),
        }
    }
}
