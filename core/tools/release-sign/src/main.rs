//! Offline release tooling. Only macOS can create or use the existing Keychain signing key.
use base64::{Engine as _, engine::general_purpose::STANDARD};
use cloak_core::trust_bundle::{
    require_pinned_mldsa65_public_key, verify_mldsa65_release_signature,
};
use ring::signature::{ED25519, UnparsedPublicKey};
use std::{error::Error, fs};

#[cfg(target_os = "macos")]
mod signing;

type Result<T> = std::result::Result<T, Box<dyn Error>>;

const SPARKLE: &str = "http://www.andymatuschak.org/xml-namespaces/sparkle";

fn sparkle(feed: &str, dmg: &str, url: &str, channel: &str, public: &str) -> Result<()> {
    let xml = fs::read_to_string(feed)?;
    let parsed = roxmltree::Document::parse(&xml)?;
    let expected = match channel {
        "beta" => Some("beta"),
        "stable" => None,
        _ => return Err("Choose beta or stable.".into()),
    };
    let mut enclosures = parsed
        .root_element()
        .children()
        .filter(|n| n.has_tag_name("channel"))
        .flat_map(|n| n.children().filter(|c| c.has_tag_name("item")))
        .flat_map(|n| n.children().filter(|c| c.has_tag_name("enclosure")))
        .filter(|n| n.attribute("url") == Some(url));
    let enclosure = enclosures.next().ok_or("No matching appcast enclosure.")?;
    if !parsed.root_element().has_tag_name("rss") || enclosures.next().is_some() {
        return Err("Expected one matching RSS enclosure.".into());
    }
    let item = enclosure.parent_element().ok_or("Missing appcast item.")?;
    let mut channels = item
        .children()
        .filter(|n| n.has_tag_name((SPARKLE, "channel")));
    if channels.next().map(|n| n.text().unwrap_or("")) != expected || channels.next().is_some() {
        return Err("The appcast channel does not match this build.".into());
    }
    let signature = enclosure
        .attribute((SPARKLE, "edSignature"))
        .ok_or("Missing Sparkle signature.")?;
    UnparsedPublicKey::new(&ED25519, STANDARD.decode(public)?)
        .verify(&fs::read(dmg)?, &STANDARD.decode(signature)?)
        .map_err(|_| "The disk image does not match its Sparkle signature.")?;
    Ok(())
}

fn run(args: &[&str]) -> Result<()> {
    match args {
        ["verify", input, signature, key] => {
            let (_, fingerprint) = require_pinned_mldsa65_public_key(key)?;
            verify_mldsa65_release_signature(&fs::read(input)?, &fs::read_to_string(signature)?, key)?;
            println!("Verified ML-DSA-65 signature for {input} (key SHA-256 {fingerprint}).");
            Ok(())
        }
        ["verify-appcast", feed, dmg, url, channel, public] => sparkle(feed, dmg, url, channel, public),
        #[cfg(target_os = "macos")]
        ["keygen"] => signing::create(),
        #[cfg(target_os = "macos")]
        ["public-key"] => signing::public_key(),
        #[cfg(target_os = "macos")]
        ["sign", input, output] => signing::sign(input, output),
        _ => Err("Usage: cloak-release-sign keygen | public-key | sign FILE SIG | verify FILE SIG KEY | \
                  verify-appcast XML DMG URL CHANNEL KEY".into()),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Err(error) = run(&args.iter().map(String::as_str).collect::<Vec<_>>()) {
        eprintln!("error: {error}");
        std::process::exit(1);
    }
}
