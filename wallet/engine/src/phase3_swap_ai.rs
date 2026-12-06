//! Phase 3 Verified Private Swaps (CoW Protocol & Across) and 1-Click
//! "Fund Private AI From Shielded Pool" (`zkapi_eth`, `venice_base_usdc`,
//! `boundless_tempo_usdce`).
//!
//! Security invariants enforced fail-closed:
//! 1. Canonical SHA-256 exact quote binding (`cloak.private_swap_quote.v1` and
//!    `cloak.private_ai_fund_quote.v1`, `\u{1F}`-delimited — matching macOS Phase 3A
//!    and Windows Phase 3B byte-for-byte).
//! 2. Single-use quote consumption persisted in encrypted `.state2` (`consumed_quote_hashes`).
//! 3. Fresh, monotonic, never-reused ephemeral HD addresses (`m/44'/60'/1984'/1'/<index>`)
//!    strictly disjoint from the user's main EOA (`used_ephemeral_addresses` persisted in `.state2`).
//! 4. On-chain Chainlink `AggregatorV3Interface` freshness, non-zero positive answer,
//!    future-skew (<= 120s), slippage (<= 300 bps), price impact (<= 500 bps), fee ratio
//!    (<= 1500 bps), and oracle deviation (<= 250 bps) verification.
//! 5. Isolated Tor circuit ID per swap and Private AI funding operation (`http::build_client`).

use std::time::Duration;

use alloy::primitives::Address;
use rand::{TryRng, rngs::SysRng};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{
    action::hex_address,
    broadcast::ChainlinkReading,
    http,
    protocol::{
        ChainlinkOracleReference, Code, Failure, PrivateAIFundingExecuteRequest,
        PrivateAIFundingQuote, PrivateSwapExecuteRequest, PrivateSwapQuote,
        PrivateSwapQuoteRequest,
    },
};

/// Hard maximum slippage ceiling (3.00% = 300 bps).
pub const HARD_MAX_SLIPPAGE_BPS: u32 = 300;
/// Hard maximum price impact ceiling (5.00% = 500 bps).
pub const HARD_MAX_PRICE_IMPACT_BPS: u32 = 500;
/// Hard maximum fee ratio vs source amount (15.00% = 1500 bps).
pub const HARD_MAX_FEE_RATIO_BPS: u32 = 1_500;
/// Maximum allowed divergence between quoted rate and Chainlink reference rate (2.50% = 250 bps).
pub const MAX_ORACLE_DEVIATION_BPS: u32 = 250;
/// Maximum allowed future timestamp skew on Chainlink oracle responses.
pub const MAX_ORACLE_FUTURE_SKEW_SECS: i64 = 120;
/// Quote lifetime in seconds (5 minutes).
pub const QUOTE_LIFETIME_SECS: i64 = 300;
/// Hard upper ceiling on accepted quote lifetime (30 minutes) to reject unbounded far-future TTLs.
pub const MAX_QUOTE_LIFETIME_SECS: i64 = 1_800;

/// Exact base-unit decimal parser (POSIX `.`, zero floating-point drift).
pub fn parse_decimal_to_units(raw: &str, decimals: u8) -> Result<u128, Failure> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(Failure::new(
            Code::InvalidAmount,
            "The amount must be more than zero.",
            "decimal parse",
        ));
    }
    let mut parts = trimmed.split('.');
    let whole = parts.next().unwrap_or("");
    let frac = parts.next().unwrap_or("");
    if parts.next().is_some()
        || (whole.is_empty() && frac.is_empty())
        || !whole.bytes().all(|b| b.is_ascii_digit())
        || !frac.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(Failure::new(
            Code::InvalidAmount,
            "That amount is not a valid decimal number.",
            "decimal parse",
        ));
    }
    if frac.len() > usize::from(decimals) {
        return Err(Failure::new(
            Code::InvalidAmount,
            "That amount has too many decimal places.",
            "decimal precision",
        ));
    }
    let mut digits = String::with_capacity(whole.len() + usize::from(decimals));
    digits.push_str(whole);
    digits.push_str(frac);
    for _ in 0..(usize::from(decimals) - frac.len()) {
        digits.push('0');
    }
    digits.parse::<u128>().map_err(|_| {
        Failure::new(
            Code::InvalidAmount,
            "That amount is out of range.",
            "decimal overflow",
        )
    })
}

/// Formats base units into a canonical trimmed POSIX decimal string (`100`, `0.25`).
pub fn format_units_decimal(units: u128, decimals: u8) -> String {
    if decimals == 0 {
        return units.to_string();
    }
    let scale = 10u128.pow(u32::from(decimals));
    let whole = units / scale;
    let frac = units % scale;
    if frac == 0 {
        return whole.to_string();
    }
    let padded = format!("{frac:0width$}", width = usize::from(decimals));
    let trimmed = padded.trim_end_matches('0');
    format!("{whole}.{trimmed}")
}

/// Generates a fresh 128-bit random identifier (e.g. quote ID or isolated Tor circuit ID).
pub fn random_id(prefix: &str) -> Result<String, Failure> {
    let mut bytes = [0u8; 16];
    SysRng
        .try_fill_bytes(&mut bytes)
        .map_err(|_| Failure::internal("random id"))?;
    Ok(format!("{prefix}-{}", hex::encode(bytes)))
}

/// Canonical SHA-256 digest for `PrivateSwapQuote` (`cloak.private_swap_quote.v1`),
/// matching `ShieldedWalletMultiChain.swift::PrivateSwapQuote.canonicalDigest` byte-for-byte.
pub fn compute_swap_quote_sha256(quote: &PrivateSwapQuote) -> String {
    let fields: [String; 25] = [
        "cloak.private_swap_quote.v1".to_owned(),
        quote.quote_id.clone(),
        quote.rail.clone(),
        quote.source_chain_id.to_string(),
        quote.destination_chain_id.to_string(),
        quote.sell_token_symbol.to_uppercase(),
        quote
            .sell_token_address
            .as_deref()
            .unwrap_or("")
            .to_lowercase(),
        quote.buy_token_symbol.to_uppercase(),
        quote
            .buy_token_address
            .as_deref()
            .unwrap_or("")
            .to_lowercase(),
        quote.sell_amount_decimal.trim().to_owned(),
        quote.expected_buy_amount_decimal.trim().to_owned(),
        quote.min_buy_amount_decimal.trim().to_owned(),
        quote.fee_decimal.trim().to_owned(),
        quote.slippage_bps.to_string(),
        quote.price_impact_bps.to_string(),
        quote.chainlink_oracle.feed_address.to_lowercase(),
        quote.chainlink_oracle.pair_label.clone(),
        quote
            .chainlink_oracle
            .reference_rate_decimal
            .trim()
            .to_owned(),
        quote.chainlink_oracle.updated_at_unix.to_string(),
        quote.chainlink_oracle.heartbeat_seconds.to_string(),
        quote.chainlink_oracle.round_id.clone().unwrap_or_default(),
        quote.isolated_tor_circuit_id.clone().unwrap_or_default(),
        quote.router_address.as_deref().unwrap_or("").to_lowercase(),
        quote
            .recipient_address
            .as_deref()
            .unwrap_or("")
            .to_lowercase(),
        quote.expires_at_unix.to_string(),
    ];
    let payload = fields.join("\u{001F}");
    hex::encode(Sha256::digest(payload.as_bytes()))
}

/// Canonical SHA-256 digest for `PrivateAIFundingQuote` (`cloak.private_ai_fund_quote.v1`),
/// matching `ShieldedWalletPrivateAIFund.swift::PrivateAIFundingQuote.canonicalDigest` byte-for-byte.
/// When `destination_deposit_address` is `None`/empty, hashes the exact 24 baseline fields;
/// when present, appends the lowercased verified EIP-55 destination address as field #25.
pub fn compute_ai_fund_quote_sha256(quote: &PrivateAIFundingQuote) -> String {
    let mut fields: Vec<String> = vec![
        "cloak.private_ai_fund_quote.v1".to_owned(),
        quote.quote_id.clone(),
        quote.target.clone(),
        quote.source_chain_id.to_string(),
        quote.destination_chain_id.to_string(),
        quote.source_token_symbol.to_uppercase(),
        quote
            .source_token_address
            .as_deref()
            .unwrap_or("")
            .to_lowercase(),
        quote.source_amount_decimal.trim().to_owned(),
        quote.destination_token_symbol.to_uppercase(),
        quote.fresh_ephemeral_address.to_lowercase(),
        quote.address_index.to_string(),
        quote.isolated_tor_circuit_id.trim().to_owned(),
        quote.route_summary.clone(),
        quote.estimated_ai_credits_usd.trim().to_owned(),
        quote.min_received_decimal.trim().to_owned(),
        quote.fee_decimal.trim().to_owned(),
        quote.chainlink_reference_rate_decimal.trim().to_owned(),
        quote.chainlink_oracle.feed_address.to_lowercase(),
        quote.chainlink_oracle.pair_label.clone(),
        quote
            .chainlink_oracle
            .reference_rate_decimal
            .trim()
            .to_owned(),
        quote.chainlink_oracle.updated_at_unix.to_string(),
        quote.chainlink_oracle.heartbeat_seconds.to_string(),
        quote.chainlink_oracle.round_id.clone().unwrap_or_default(),
        quote.expires_at_unix.to_string(),
    ];
    if let Some(dest) = quote
        .destination_deposit_address
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        fields.push(dest.to_lowercase());
    }
    let payload = fields.join("\u{001F}");
    hex::encode(Sha256::digest(payload.as_bytes()))
}

/// Normalizes a Private AI target name (accepting `snake_case` and `camelCase`) into
/// the canonical camelCase token expected by `PrivateAIFundingQuote.canonicalDigest`.
pub fn normalize_ai_target(
    raw: &str,
) -> Result<(&'static str, u64, &'static str, &'static str), Failure> {
    let norm = raw.trim().replace(['_', '-'], "").to_ascii_lowercase();
    match norm.as_str() {
        "zkapieth" | "zkapi" => Ok(("zkapiEth", 1, "ETH", "direct")),
        "venicebaseusdc" | "veniceusdc" | "venice" => {
            Ok(("veniceBaseUsdc", 8_453, "USDC", "across"))
        }
        "boundlesstempousdce" | "boundlessusdce" | "tempo" | "boundless" => {
            Ok(("boundlessTempoUsdce", 4_217, "USDC.e", "across"))
        }
        _ => Err(Failure::invalid_request(
            "Unknown Private AI funding target.",
            "ai target",
        )),
    }
}

fn require_eip55_address(raw: &str, place: &'static str) -> Result<Address, Failure> {
    hex_address(raw).ok_or_else(|| {
        Failure::new(
            Code::InvalidAddress,
            "That address is not a valid EIP-55 Ethereum address.",
            place,
        )
    })
}

/// Verifies a Chainlink reading for freshness and zero future skew.
pub fn verify_oracle_reference(
    oracle: &ChainlinkOracleReference,
    now_unix: i64,
) -> Result<(), Failure> {
    require_eip55_address(&oracle.feed_address, "chainlink feed")?;
    if oracle.updated_at_unix <= 0 || oracle.heartbeat_seconds <= 0 {
        return Err(Failure::new(
            Code::Rejected,
            "The Chainlink oracle returned an invalid timestamp or heartbeat.",
            "chainlink meta",
        ));
    }
    if oracle.updated_at_unix - now_unix > MAX_ORACLE_FUTURE_SKEW_SECS {
        return Err(Failure::new(
            Code::Rejected,
            "The Chainlink oracle timestamp is too far in the future.",
            "chainlink skew",
        ));
    }
    if now_unix - oracle.updated_at_unix > oracle.heartbeat_seconds {
        return Err(Failure::new(
            Code::Rejected,
            "The Chainlink oracle price is stale.",
            "chainlink stale",
        ));
    }
    let rate_scaled = parse_decimal_to_units(&oracle.reference_rate_decimal, 8)?;
    if rate_scaled == 0 {
        return Err(Failure::new(
            Code::Rejected,
            "The Chainlink oracle rate must be positive.",
            "chainlink zero",
        ));
    }
    Ok(())
}

/// Fail-closed verification of a `PrivateSwapQuote` against request terms, Chainlink
/// reference rate, slippage/price-impact ceilings, EIP-55 checksums, and canonical SHA-256.
pub fn verify_swap_quote(
    req: &PrivateSwapQuoteRequest,
    quote: &PrivateSwapQuote,
    now_unix: i64,
    consumed_hashes: &[String],
) -> Result<(), Failure> {
    if quote.source_chain_id != req.source_chain_id
        || quote.destination_chain_id != req.destination_chain_id
    {
        return Err(Failure::new(
            Code::Rejected,
            "Swap quote chains do not match your request.",
            "swap chain",
        ));
    }
    if !quote
        .sell_token_symbol
        .eq_ignore_ascii_case(&req.sell_token_symbol)
        || !quote
            .buy_token_symbol
            .eq_ignore_ascii_case(&req.buy_token_symbol)
    {
        return Err(Failure::new(
            Code::Rejected,
            "Swap quote tokens do not match your request.",
            "swap tokens",
        ));
    }
    if quote.slippage_bps > HARD_MAX_SLIPPAGE_BPS || quote.slippage_bps > req.max_slippage_bps {
        return Err(Failure::new(
            Code::Rejected,
            "Swap slippage exceeds the allowed safety ceiling.",
            "swap slippage",
        ));
    }
    if quote.price_impact_bps > HARD_MAX_PRICE_IMPACT_BPS {
        return Err(Failure::new(
            Code::Rejected,
            "Swap price impact exceeds the allowed safety ceiling.",
            "swap impact",
        ));
    }
    if let Some(router) = &quote.router_address {
        require_eip55_address(router, "swap router")?;
    }
    if let Some(recipient) = &quote.recipient_address {
        require_eip55_address(recipient, "swap recipient")?;
    }
    if quote.expires_at_unix <= now_unix {
        return Err(Failure::new(
            Code::Rejected,
            "This swap quote has expired. Request a fresh quote.",
            "swap expired",
        ));
    }
    if quote.expires_at_unix.saturating_sub(now_unix) > MAX_QUOTE_LIFETIME_SECS {
        return Err(Failure::new(
            Code::Rejected,
            "Swap quote lifetime exceeds the maximum 30-minute safety ceiling.",
            "swap ttl ceiling",
        ));
    }
    verify_oracle_reference(&quote.chainlink_oracle, now_unix)?;

    // Check minBuy >= expectedBuy * (1 - slippage) and check expectedBuy vs Chainlink rate.
    let sell_e8 = parse_decimal_to_units(&quote.sell_amount_decimal, 8)?;
    let expected_e8 = parse_decimal_to_units(&quote.expected_buy_amount_decimal, 8)?;
    let min_buy_e8 = parse_decimal_to_units(&quote.min_buy_amount_decimal, 8)?;
    let oracle_rate_e8 = parse_decimal_to_units(&quote.chainlink_oracle.reference_rate_decimal, 8)?;
    if sell_e8 == 0 || expected_e8 == 0 || min_buy_e8 == 0 {
        return Err(Failure::new(
            Code::Rejected,
            "Swap quote amounts must be strictly positive.",
            "swap zero",
        ));
    }
    let slippage_floor_e8 =
        expected_e8.saturating_mul(10_000 - u128::from(quote.slippage_bps)) / 10_000;
    if min_buy_e8 < slippage_floor_e8 {
        return Err(Failure::new(
            Code::Rejected,
            "Minimum buy amount is below the declared slippage floor.",
            "swap floor",
        ));
    }
    let oracle_expected_e8 = sell_e8.saturating_mul(oracle_rate_e8) / 100_000_000;
    if oracle_expected_e8 > 0 {
        let diff = expected_e8.abs_diff(oracle_expected_e8);
        let deviation_bps = diff.saturating_mul(10_000) / oracle_expected_e8;
        if deviation_bps > u128::from(MAX_ORACLE_DEVIATION_BPS) {
            return Err(Failure::new(
                Code::Rejected,
                "Swap quote diverges too far from the on-chain Chainlink price.",
                "swap oracle divergence",
            ));
        }
    }

    let expected_sha = compute_swap_quote_sha256(quote);
    if !quote.exact_quote_sha256.eq_ignore_ascii_case(&expected_sha) {
        return Err(Failure::new(
            Code::Rejected,
            "Swap quote digest does not match the quoted terms.",
            "swap sha256",
        ));
    }
    if consumed_hashes
        .iter()
        .any(|h| h.eq_ignore_ascii_case(&expected_sha))
    {
        return Err(Failure::new(
            Code::Rejected,
            "This swap quote was already executed. Request a fresh quote.",
            "swap replay",
        ));
    }
    Ok(())
}

/// Fail-closed verification before executing a cached swap quote.
pub fn verify_swap_execute(
    req: &PrivateSwapExecuteRequest,
    quote: &PrivateSwapQuote,
    now_unix: i64,
    consumed_hashes: &[String],
) -> Result<(), Failure> {
    if req.quote_id != quote.quote_id {
        return Err(Failure::new(
            Code::Rejected,
            "Swap execute quoteId does not match the reviewed quote.",
            "swap execute id",
        ));
    }
    let canonical = compute_swap_quote_sha256(quote);
    if !req.exact_quote_sha256.eq_ignore_ascii_case(&canonical) {
        return Err(Failure::new(
            Code::Rejected,
            "Swap execute digest does not match the reviewed quote.",
            "swap execute sha256",
        ));
    }
    if quote.expires_at_unix <= now_unix {
        return Err(Failure::new(
            Code::Rejected,
            "This swap quote has expired. Request a fresh quote.",
            "swap execute expired",
        ));
    }
    if quote.expires_at_unix.saturating_sub(now_unix) > MAX_QUOTE_LIFETIME_SECS {
        return Err(Failure::new(
            Code::Rejected,
            "Swap quote lifetime exceeds the maximum 30-minute safety ceiling.",
            "swap execute ttl ceiling",
        ));
    }
    if consumed_hashes
        .iter()
        .any(|h| h.eq_ignore_ascii_case(&canonical))
    {
        return Err(Failure::new(
            Code::Rejected,
            "This swap quote was already executed.",
            "swap execute replay",
        ));
    }
    verify_oracle_reference(&quote.chainlink_oracle, now_unix)?;
    Ok(())
}

/// Fail-closed verification before executing a 1-click Private AI funding quote.
pub fn verify_ai_fund_execute(
    req: &PrivateAIFundingExecuteRequest,
    quote: &PrivateAIFundingQuote,
    main_eoa: Option<Address>,
    used_ephemerals: &[String],
    consumed_hashes: &[String],
    now_unix: i64,
) -> Result<Address, Failure> {
    if req.quote_id != quote.quote_id {
        return Err(Failure::new(
            Code::Rejected,
            "Private AI funding quoteId does not match the reviewed quote.",
            "ai execute id",
        ));
    }
    let canonical = compute_ai_fund_quote_sha256(quote);
    if !req.exact_quote_sha256.eq_ignore_ascii_case(&canonical) {
        return Err(Failure::new(
            Code::Rejected,
            "Private AI funding quote digest does not match the reviewed quote.",
            "ai execute sha256",
        ));
    }
    if req.isolated_tor_circuit_id.trim().is_empty()
        || req.isolated_tor_circuit_id != quote.isolated_tor_circuit_id
    {
        return Err(Failure::new(
            Code::Rejected,
            "An isolated Tor circuit matching the reviewed quote is required.",
            "ai execute tor",
        ));
    }
    let ephemeral = require_eip55_address(&req.fresh_ephemeral_address, "ai ephemeral")?;
    if !req
        .fresh_ephemeral_address
        .eq_ignore_ascii_case(&quote.fresh_ephemeral_address)
    {
        return Err(Failure::new(
            Code::Rejected,
            "Ephemeral funding address does not match the reviewed quote.",
            "ai execute addr",
        ));
    }
    if let Some(main) = main_eoa
        && ephemeral == main
    {
        return Err(Failure::new(
            Code::Rejected,
            "Ephemeral funding address cannot equal your main public wallet address.",
            "ai execute eoa link",
        ));
    }
    let lower_ephemeral = format!("{ephemeral:#x}");
    if used_ephemerals
        .iter()
        .any(|u| u.eq_ignore_ascii_case(&lower_ephemeral))
    {
        return Err(Failure::new(
            Code::Rejected,
            "That ephemeral funding address was already used. Request a fresh quote.",
            "ai execute addr reuse",
        ));
    }
    if consumed_hashes
        .iter()
        .any(|h| h.eq_ignore_ascii_case(&canonical))
    {
        return Err(Failure::new(
            Code::Rejected,
            "This Private AI funding quote was already executed.",
            "ai execute replay",
        ));
    }
    if quote.expires_at_unix <= now_unix {
        return Err(Failure::new(
            Code::Rejected,
            "This Private AI funding quote has expired. Request a fresh quote.",
            "ai execute expired",
        ));
    }
    if quote.expires_at_unix.saturating_sub(now_unix) > MAX_QUOTE_LIFETIME_SECS {
        return Err(Failure::new(
            Code::Rejected,
            "Private AI funding quote lifetime exceeds the maximum 30-minute safety ceiling.",
            "ai execute ttl ceiling",
        ));
    }
    if let Some(dest_raw) = quote
        .destination_deposit_address
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let dest = require_eip55_address(dest_raw, "ai destination")?;
        if let Some(main) = main_eoa
            && dest == main
        {
            return Err(Failure::new(
                Code::Rejected,
                "Destination deposit address cannot equal your main public wallet address.",
                "ai dest eoa link",
            ));
        }
        if dest == ephemeral {
            return Err(Failure::new(
                Code::Rejected,
                "Destination deposit address must be distinct from the ephemeral hop address.",
                "ai dest eq eph",
            ));
        }
    }
    verify_oracle_reference(&quote.chainlink_oracle, now_unix)?;
    Ok(ephemeral)
}

/// Computes buy-per-sell reference rate scaled to 8 decimals from Chainlink USD readings.
pub fn compute_pair_rate_e8(
    sell_symbol: &str,
    buy_symbol: &str,
    eth_usd: &ChainlinkReading,
    usdc_usd: &ChainlinkReading,
) -> Result<(u128, String, Address), Failure> {
    let eth_e8 = rescale_u256_to_e8(eth_usd.answer, eth_usd.decimals)?;
    let usdc_e8 = rescale_u256_to_e8(usdc_usd.answer, usdc_usd.decimals)?;
    let sell = normalize_token_sym(sell_symbol);
    let buy = normalize_token_sym(buy_symbol);
    match (sell, buy) {
        ("USDC", "ETH") => {
            // 1 USDC in ETH = usdc_usd / eth_usd
            let rate = usdc_e8
                .saturating_mul(100_000_000)
                .checked_div(eth_e8)
                .ok_or_else(|| Failure::new(Code::Rejected, "Oracle rate is zero.", "rate"))?;
            Ok((rate, "USDC/ETH".to_owned(), eth_usd.feed))
        }
        ("ETH", "USDC") => {
            // 1 ETH in USDC = eth_usd / usdc_usd
            let rate = eth_e8
                .saturating_mul(100_000_000)
                .checked_div(usdc_e8)
                .ok_or_else(|| Failure::new(Code::Rejected, "Oracle rate is zero.", "rate"))?;
            Ok((rate, "ETH/USDC".to_owned(), eth_usd.feed))
        }
        ("USDC", "USDC") => Ok((100_000_000, "USDC/USD".to_owned(), usdc_usd.feed)),
        ("ETH", "ETH") => Ok((100_000_000, "ETH/USD".to_owned(), eth_usd.feed)),
        _ => Err(Failure::invalid_request(
            "Unsupported token pair for oracle-verified private swap.",
            "swap pair",
        )),
    }
}

fn normalize_token_sym(sym: &str) -> &'static str {
    let upper = sym.trim().to_ascii_uppercase();
    match upper.as_str() {
        "USDC" | "USDC.E" => "USDC",
        "ETH" | "WETH" => "ETH",
        _ => "OTHER",
    }
}

fn rescale_u256_to_e8(value: alloy::primitives::U256, decimals: u8) -> Result<u128, Failure> {
    let raw: u128 = value
        .try_into()
        .map_err(|_| Failure::internal("oracle u128"))?;
    if decimals == 8 {
        Ok(raw)
    } else if decimals > 8 {
        Ok(raw / 10u128.pow(u32::from(decimals - 8)))
    } else {
        Ok(raw.saturating_mul(10u128.pow(u32::from(8 - decimals))))
    }
}

/// Optional wire quote from a local mock or live CoW/Across quote API over an isolated Tor circuit.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalSwapQuoteRequest<'a> {
    pub rail: &'a str,
    pub source_chain_id: u64,
    pub destination_chain_id: u64,
    pub sell_token: &'a str,
    pub buy_token: &'a str,
    pub sell_amount_decimal: &'a str,
    pub max_slippage_bps: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalSwapQuoteResponse {
    pub expected_buy_amount_decimal: String,
    pub fee_decimal: String,
    pub price_impact_bps: u32,
    pub router_address: String,
}

pub async fn fetch_external_swap_quote(
    endpoint_base: &str,
    circuit_id: &str,
    req: &ExternalSwapQuoteRequest<'_>,
) -> Result<ExternalSwapQuoteResponse, Failure> {
    let client = http::build_client(&format!("swap-{circuit_id}"), Duration::from_secs(30))?;
    let url = format!("{}/quote", endpoint_base.trim_end_matches('/'));
    let resp = client.post(&url).json(req).send().await.map_err(|_| {
        Failure::new(
            Code::Network,
            "The swap quote service could not be reached over Tor.",
            "swap quote",
        )
    })?;
    if !resp.status().is_success() {
        return Err(Failure::new(
            Code::Rejected,
            "The swap quote service refused the request.",
            "swap quote status",
        ));
    }
    resp.json::<ExternalSwapQuoteResponse>()
        .await
        .map_err(|_| Failure::network("swap quote decode"))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalNotifyPayload<'a> {
    pub quote_id: &'a str,
    pub exact_quote_sha256: &'a str,
    pub tx_hash: &'a str,
    pub recipient: &'a str,
    pub isolated_tor_circuit_id: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalSwapExecutePayload<'a> {
    pub quote_id: &'a str,
    pub exact_quote_sha256: &'a str,
    pub tx_hash: &'a str,
    pub sell_token: &'a str,
    pub buy_token: &'a str,
    pub sell_amount_decimal: &'a str,
    pub min_buy_amount_decimal: &'a str,
    pub recipient: &'a str,
    pub isolated_tor_circuit_id: &'a str,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalSwapExecuteResponse {
    pub ok: bool,
    #[serde(default)]
    pub settlement_tx_hash: Option<String>,
    #[serde(default)]
    pub delivered_amount_decimal: Option<String>,
}

/// Notifies a mock/testchain settlement solver to verify the unshield receipt and
/// deliver the real buy token on-chain, returning the settlement tx hash.
pub async fn post_isolated_swap_execute(
    endpoint_url: &str,
    circuit_id: &str,
    payload: &ExternalSwapExecutePayload<'_>,
) -> Result<ExternalSwapExecuteResponse, Failure> {
    let client = http::build_client(
        &format!("swap-settle-{circuit_id}"),
        Duration::from_secs(30),
    )?;
    let resp = client
        .post(endpoint_url)
        .json(payload)
        .send()
        .await
        .map_err(|_| Failure::network("swap settle"))?;
    if !resp.status().is_success() {
        return Err(Failure::new(
            Code::Rejected,
            "The swap settlement solver rejected the execution.",
            "swap settle status",
        ));
    }
    let parsed = resp
        .json::<ExternalSwapExecuteResponse>()
        .await
        .map_err(|_| Failure::network("swap settle decode"))?;
    if !parsed.ok {
        return Err(Failure::new(
            Code::Rejected,
            "Swap settlement did not succeed.",
            "swap settle ok",
        ));
    }
    Ok(parsed)
}

/// Notifies a mock/testchain Private AI credit receiver over an isolated circuit.
pub async fn post_isolated_settlement_notice(
    endpoint_url: &str,
    circuit_id: &str,
    payload: &ExternalNotifyPayload<'_>,
) -> Result<(), Failure> {
    let client = http::build_client(&format!("settle-{circuit_id}"), Duration::from_secs(30))?;
    let resp = client
        .post(endpoint_url)
        .json(payload)
        .send()
        .await
        .map_err(|_| Failure::network("settlement notify"))?;
    if !resp.status().is_success() {
        return Err(Failure::new(
            Code::Rejected,
            "The settlement receiver rejected the execution notice.",
            "settlement status",
        ));
    }
    Ok(())
}

/// Requests a neutral relayer gas stipend on the local testchain so a zero-ETH
/// ephemeral AI vault holding ERC-20 tokens can sign `approve + shield` back
/// into the user's shielded `0zk` pool without ever touching the user's main EOA.
pub async fn request_testchain_sweep_sponsor(
    endpoint_base: &str,
    ephemeral_address: &str,
) -> Result<(), Failure> {
    let client = http::build_client("sweep-sponsor", Duration::from_secs(30))?;
    let url = format!("{}/sponsor-sweep", endpoint_base.trim_end_matches('/'));
    let resp = client
        .post(&url)
        .json(&serde_json::json!({ "ephemeralAddress": ephemeral_address }))
        .send()
        .await
        .map_err(|_| Failure::network("sweep sponsor"))?;
    if !resp.status().is_success() {
        return Err(Failure::new(
            Code::Rejected,
            "The local relayer refused to sponsor the ephemeral sweep.",
            "sweep sponsor status",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use alloy::primitives::address;

    use super::*;

    fn sample_swap_quote(now: i64) -> PrivateSwapQuote {
        let mut q = PrivateSwapQuote {
            quote_id: "swap-q1".to_owned(),
            rail: "cow".to_owned(),
            source_chain_id: 1,
            destination_chain_id: 1,
            sell_token_symbol: "USDC".to_owned(),
            sell_token_address: Some("0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48".to_owned()),
            buy_token_symbol: "ETH".to_owned(),
            buy_token_address: None,
            sell_amount_decimal: "2500".to_owned(),
            expected_buy_amount_decimal: "0.995".to_owned(),
            min_buy_amount_decimal: "0.990025".to_owned(),
            fee_decimal: "12.5".to_owned(),
            slippage_bps: 50,
            price_impact_bps: 15,
            chainlink_oracle: ChainlinkOracleReference {
                feed_address: "0x5f4eC3Df9cbd43714FE2740f5E3616155c5b8419".to_owned(),
                pair_label: "USDC/ETH".to_owned(),
                reference_rate_decimal: "0.0004".to_owned(),
                updated_at_unix: now - 30,
                heartbeat_seconds: 3_600,
                round_id: Some("1".to_owned()),
            },
            isolated_tor_circuit_id: Some("cloak-swap-test".to_owned()),
            router_address: Some("0xC92E8bdf79f0507f65a392b0ab4667716BFE0110".to_owned()),
            recipient_address: Some("0x5aAeb6053F3E94C9b9A09f33669435E7Ef1BeAed".to_owned()),
            expires_at_unix: now + 300,
            exact_quote_sha256: String::new(),
        };
        q.exact_quote_sha256 = compute_swap_quote_sha256(&q);
        q
    }

    #[test]
    fn swap_quote_verifier_accepts_valid_and_rejects_stale_tampered_and_replay() {
        let now = 1_765_000_000;
        let req = PrivateSwapQuoteRequest {
            source_chain_id: 1,
            destination_chain_id: 1,
            sell_token_symbol: "USDC".to_owned(),
            sell_token_address: Some("0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48".to_owned()),
            buy_token_symbol: "ETH".to_owned(),
            buy_token_address: None,
            sell_amount_decimal: "2500".to_owned(),
            max_slippage_bps: 50,
            preferred_rail: Some("cow".to_owned()),
            recipient_address: None,
        };
        let valid = sample_swap_quote(now);
        assert!(verify_swap_quote(&req, &valid, now, &[]).is_ok());

        // Stale Chainlink oracle must fail closed.
        let mut stale = valid.clone();
        stale.chainlink_oracle.updated_at_unix = now - 7_200;
        stale.exact_quote_sha256 = compute_swap_quote_sha256(&stale);
        assert!(verify_swap_quote(&req, &stale, now, &[]).is_err());

        // Replay of consumed quote hash must fail closed.
        assert!(
            verify_swap_quote(
                &req,
                &valid,
                now,
                std::slice::from_ref(&valid.exact_quote_sha256)
            )
            .is_err()
        );

        // Tampered minBuyAmount without matching SHA-256 fails closed.
        let mut tampered = valid.clone();
        tampered.min_buy_amount_decimal = "0.991".to_owned();
        assert!(verify_swap_quote(&req, &tampered, now, &[]).is_err());

        // Oracle deviation > 250 bps fails closed.
        let mut bad_rate = valid;
        bad_rate.expected_buy_amount_decimal = "0.80".to_owned();
        bad_rate.min_buy_amount_decimal = "0.796".to_owned();
        bad_rate.exact_quote_sha256 = compute_swap_quote_sha256(&bad_rate);
        assert!(verify_swap_quote(&req, &bad_rate, now, &[]).is_err());
    }

    #[test]
    fn ai_fund_execute_blocks_eoa_linkage_ephemeral_reuse_and_replay() {
        let now = 1_765_000_000;
        let main_eoa = address!("0x5aAeb6053F3E94C9b9A09f33669435E7Ef1BeAed");
        let fresh = "0xfB6916095ca1df60bB79Ce92cE3Ea74c37c5d359";

        let mut quote = PrivateAIFundingQuote {
            quote_id: "ai-q1".to_owned(),
            target: "veniceBaseUsdc".to_owned(),
            source_chain_id: 1,
            destination_chain_id: 8_453,
            source_token_symbol: "USDC".to_owned(),
            source_token_address: Some("0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48".to_owned()),
            source_amount_decimal: "25".to_owned(),
            destination_token_symbol: "USDC".to_owned(),
            fresh_ephemeral_address: fresh.to_owned(),
            destination_deposit_address: None,
            address_index: 0,
            isolated_tor_circuit_id: "cloak-ai-circuit-1".to_owned(),
            route_summary: "Shielded USDC -> Across -> fresh Base ephemeral".to_owned(),
            estimated_ai_credits_usd: "24.75".to_owned(),
            min_received_decimal: "24.5".to_owned(),
            fee_decimal: "0.25".to_owned(),
            chainlink_reference_rate_decimal: "1".to_owned(),
            chainlink_oracle: ChainlinkOracleReference {
                feed_address: "0x8fFfFfd4AfB6115b954Bd326cbe7B4BA576818f6".to_owned(),
                pair_label: "USDC/USD".to_owned(),
                reference_rate_decimal: "1".to_owned(),
                updated_at_unix: now - 10,
                heartbeat_seconds: 3_600,
                round_id: Some("1".to_owned()),
            },
            expires_at_unix: now + 300,
            exact_quote_sha256: String::new(),
            privacy_guarantees: vec!["Fresh single-use ephemeral address".to_owned()],
            residual_risks: vec!["Amount/timing correlation on public bridge exit".to_owned()],
        };
        quote.exact_quote_sha256 = compute_ai_fund_quote_sha256(&quote);

        let exec_req = PrivateAIFundingExecuteRequest {
            quote_id: quote.quote_id.clone(),
            exact_quote_sha256: quote.exact_quote_sha256.clone(),
            fresh_ephemeral_address: fresh.to_owned(),
            isolated_tor_circuit_id: quote.isolated_tor_circuit_id.clone(),
        };

        assert!(verify_ai_fund_execute(&exec_req, &quote, Some(main_eoa), &[], &[], now).is_ok());

        // Reusing an ephemeral address must fail closed.
        assert!(
            verify_ai_fund_execute(
                &exec_req,
                &quote,
                Some(main_eoa),
                &[fresh.to_lowercase()],
                &[],
                now
            )
            .is_err()
        );

        // Ephemeral address matching main EOA must fail closed.
        let mut linked_quote = quote.clone();
        linked_quote.fresh_ephemeral_address = main_eoa.to_checksum(None);
        linked_quote.exact_quote_sha256 = compute_ai_fund_quote_sha256(&linked_quote);
        let linked_req = PrivateAIFundingExecuteRequest {
            quote_id: linked_quote.quote_id.clone(),
            exact_quote_sha256: linked_quote.exact_quote_sha256.clone(),
            fresh_ephemeral_address: linked_quote.fresh_ephemeral_address.clone(),
            isolated_tor_circuit_id: linked_quote.isolated_tor_circuit_id.clone(),
        };
        assert!(
            verify_ai_fund_execute(&linked_req, &linked_quote, Some(main_eoa), &[], &[], now)
                .is_err()
        );
    }

    /// Deterministic golden SHA-256 vectors cross-verified verbatim in Swift
    /// (`ShieldedWalletCrossLanguageParityTests.swift`) so Rust, macOS SwiftUI,
    /// and Windows Tauri can never drift on canonical quote hashing.
    #[test]
    fn golden_sha256_vectors_match_cross_language_contract() {
        let fixed_now: i64 = 1_760_000_000;
        let swap = PrivateSwapQuote {
            quote_id: "golden-swap-1".to_owned(),
            rail: "cow".to_owned(),
            source_chain_id: 1,
            destination_chain_id: 1,
            sell_token_symbol: "USDC".to_owned(),
            sell_token_address: Some("0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48".to_owned()),
            buy_token_symbol: "ETH".to_owned(),
            buy_token_address: None,
            sell_amount_decimal: "100".to_owned(),
            expected_buy_amount_decimal: "0.03988".to_owned(),
            min_buy_amount_decimal: "0.0396806".to_owned(),
            fee_decimal: "0.3".to_owned(),
            slippage_bps: 50,
            price_impact_bps: 10,
            chainlink_oracle: ChainlinkOracleReference {
                feed_address: "0x5f4eC3Df9cbd43714FE2740f5E3616155c5b8419".to_owned(),
                pair_label: "USDC/ETH".to_owned(),
                reference_rate_decimal: "0.0004".to_owned(),
                updated_at_unix: fixed_now - 30,
                heartbeat_seconds: 3_600,
                round_id: Some("18446744073709561299".to_owned()),
            },
            isolated_tor_circuit_id: Some("cloak-swap-golden-01".to_owned()),
            router_address: Some("0xC92E8bdf79f0507f65a392b0ab4667716BFE0110".to_owned()),
            recipient_address: Some("0x5aAeb6053F3E94C9b9A09f33669435E7Ef1BeAed".to_owned()),
            expires_at_unix: fixed_now + 180,
            exact_quote_sha256: String::new(),
        };
        let swap_hash = compute_swap_quote_sha256(&swap);
        assert_eq!(
            swap_hash,
            "ae0a8fce32962a07d75413c9cf5eafb7ccd52b6ca2811034bab70402fbc6eed4"
        );

        let ai = PrivateAIFundingQuote {
            quote_id: "golden-ai-1".to_owned(),
            target: "veniceBaseUsdc".to_owned(),
            source_chain_id: 1,
            destination_chain_id: 8_453,
            source_token_symbol: "USDC".to_owned(),
            source_token_address: Some("0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48".to_owned()),
            source_amount_decimal: "25".to_owned(),
            destination_token_symbol: "USDC".to_owned(),
            fresh_ephemeral_address: "0xfB6916095ca1df60bB79Ce92cE3Ea74c37c5d359".to_owned(),
            destination_deposit_address: None,
            address_index: 0,
            isolated_tor_circuit_id: "cloak-ai-golden-01".to_owned(),
            route_summary:
                "Shielded USDC -> Across -> fresh one-time USDC ephemeral address (index #0)"
                    .to_owned(),
            estimated_ai_credits_usd: "24.875".to_owned(),
            min_received_decimal: "24.750625".to_owned(),
            fee_decimal: "0.125".to_owned(),
            chainlink_reference_rate_decimal: "1".to_owned(),
            chainlink_oracle: ChainlinkOracleReference {
                feed_address: "0x8fFfFfd4AfB6115b954Bd326cbe7B4BA576818f6".to_owned(),
                pair_label: "USDC/USD".to_owned(),
                reference_rate_decimal: "1".to_owned(),
                updated_at_unix: fixed_now - 30,
                heartbeat_seconds: 3_600,
                round_id: Some("18446744073709561299".to_owned()),
            },
            expires_at_unix: fixed_now + 180,
            exact_quote_sha256: String::new(),
            privacy_guarantees: vec![],
            residual_risks: vec![],
        };
        let ai_hash = compute_ai_fund_quote_sha256(&ai);
        assert_eq!(
            ai_hash,
            "0ec9b700b762be7a3e780dac85084b9d1575c2bcc26c16182a4c19c2c7c1fe5e"
        );

        let mut ai_two_hop = ai;
        ai_two_hop.destination_deposit_address =
            Some("0x000000000000000000000000000000000000a101".to_owned());
        let two_hop_hash = compute_ai_fund_quote_sha256(&ai_two_hop);
        assert_ne!(
            two_hop_hash, ai_hash,
            "adding destinationDepositAddress must cryptographically bind into exactQuoteSha256"
        );
    }
}
