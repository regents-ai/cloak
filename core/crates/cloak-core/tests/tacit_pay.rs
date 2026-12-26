use cloak_core::tacit_pay::{check_address, review};
use serde_json::Value;

fn vectors() -> Value {
    serde_json::from_str(include_str!(
        "../../../../reference/fixtures/tacit-pay.v1.json"
    ))
    .unwrap()
}

#[test]
fn pinned_upstream_formats_preserve_every_lane_and_exact_wei() {
    let v = vectors();
    for (i, key) in ["bp", "unified", "explicit", "pq"].iter().enumerate() {
        let address = v[*key].as_str().unwrap();
        let r = review(address, "000.0100", 1).unwrap();
        assert_eq!(r.format.unified, i != 0);
        assert_eq!(r.format.pq_key_hash_present, i == 3);
        assert_eq!(r.amount_eth, "0.01");
        assert_eq!(r.amount_wei, "10000000000000000");
        assert_eq!(r.review_code, v["codesAtPointZeroOneEth"][i]);
        assert_eq!(review(&address.to_uppercase(), "0.01", 1).unwrap(), r);
        assert!(r.inbox_text().contains(&r.review_code));
        assert!(!r.inbox_text().contains(address));
        assert!(!serde_json::to_string(&r).unwrap().contains(address));
        assert_eq!(r.notice().contains("PQ"), i == 3);
    }
}

#[test]
fn amount_and_network_are_never_inferred_or_rounded() {
    let v = vectors();
    let a = v["bp"].as_str().unwrap();
    let r = review(a, "0.000000000000000001", 1).unwrap();
    assert_eq!(r.amount_wei, "1");
    assert_eq!(r.review_code, "a1d8-1133-e9f7-2005-4487");
    assert_eq!(review(a, "1.010", 1).unwrap().amount_eth, "1.01");
    for amount in [
        "",
        "0",
        "0.000",
        "+1",
        "-1",
        " 1",
        "1.",
        "1.2.3",
        "1,234",
        "1e-3",
        "1.0000000000000000001",
        "1\n",
        "9999999999999999999999",
    ] {
        assert!(review(a, amount, 1).is_err(), "{amount:?}");
    }
    for id in [0, 8453, 11155111] {
        assert!(review(a, "1", id).is_err());
    }
}

#[test]
fn valid_checksum_is_insufficient_and_no_other_lane_is_substituted() {
    let v = vectors();
    for key in [
        "invalidPoint",
        "badPadding",
        "unknownFlags",
        "duplicateOwner",
        "futureVersion",
        "shortPool",
        "wrongNetwork",
        "noPool",
    ] {
        assert!(check_address(v[key].as_str().unwrap()).is_err(), "{key}");
    }
    let a = v["unified"].as_str().unwrap();
    assert!(check_address(&a.replacen('t', "T", 1)).is_err());
    for n in 0..a.len() {
        assert!(check_address(&a[..n]).is_err());
        let mut mutated = a.as_bytes().to_vec();
        mutated[n] = if mutated[n] == b'q' { b'p' } else { b'q' };
        assert!(check_address(std::str::from_utf8(&mutated).unwrap()).is_err());
    }
}

#[test]
fn links_and_untrusted_input_are_never_echoed() {
    for text in [
        "#gift=example-sensitive-input",
        "https://tacit.finance/pay/eth/#pay=example",
        "tacit1\u{202e}example",
        "someone.wei",
        "0x1234",
        &"q".repeat(100_000),
    ] {
        let error = check_address(text).unwrap_err();
        assert!(!error.contains(text));
    }
}
