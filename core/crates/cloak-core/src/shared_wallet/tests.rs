use super::*;
use crate::vault::{VaultEntry, WalletRecoveryVault};
use std::fs;

const WORDS: &str = "test test test test test test test test test test test junk";
const PASS: &str = "test fixture password";

fn change(dir: &Path, op: Change<'_>) -> View {
    let rev = snapshot(dir).unwrap().revision;
    apply(dir, rev, op, || Ok(())).unwrap();
    snapshot(dir).unwrap()
}

#[test]
fn imports_are_independent_and_default_never_reroutes_a_payment() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let v = change(
        dir,
        Change::Import {
            label: "first",
            phrase: WORDS,
        },
    );
    let first = &v.accounts[0];
    assert_eq!(
        first.address.to_lowercase(),
        "0xf39fd6e51aad88f6f4ce6ab8827279cfffb92266"
    );
    assert!(first.default && v.connections.iter().all(|c| c.account_id.is_none()));
    assert!(
        apply(
            dir,
            1,
            Change::Import {
                label: "again",
                phrase: WORDS
            },
            || Ok(())
        )
        .is_err()
    );
    let next = change(dir, Change::NewAddress(first.wallet_id.unwrap()));
    let second = &next.accounts[1];
    assert_eq!(
        second.address.to_lowercase(),
        "0x70997970c51812dc3a010c7d01b50e0d17dc79c8"
    );
    change(dir, Change::Connect("tempo", second.id));
    let store = credentials(dir).unwrap();
    assert!(
        store
            .wallet_private_key_for_kind(WalletKind::Tempo)
            .is_none()
    );
    let other = change(
        dir,
        Change::Import {
            label: "separate",
            phrase: "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
        },
    );
    assert_ne!(first.wallet_id, other.accounts[2].wallet_id);
    change(dir, Change::Default(other.accounts[2].id));
    assert_eq!(
        store.connected_signer(WalletKind::Tempo).unwrap().0,
        second.address
    );
    assert!(store.signer_for_app("openrouter.credits").is_none());
    assert!(store.signer_for_app("antseed.tempo").is_none());
    assert!(store.signer_for_app("unknown").is_none());
    change(dir, Change::Disconnect("tempo"));
    assert!(store.connected_signer(WalletKind::Tempo).is_none());
    let raw = fs::read(dir.join(FILE)).unwrap();
    assert!(!raw.windows(WORDS.len()).any(|s| s == WORDS.as_bytes()));
}

#[test]
fn original_vaults_stay_byte_identical_and_an_archive_cannot_promote_a_duplicate() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let mut store = credentials(dir).unwrap();
    let k = WalletKind::Tempo;
    let first = store.create_wallet(k, "original").unwrap();
    let next = store.create_wallet(k, "next").unwrap();
    let bytes = fs::read(store.path()).unwrap();
    assert_eq!(store.connected_signer(k).unwrap().0, first.address);
    change(dir, Change::Connect("tempo", next.id));
    assert_eq!(store.connected_signer(k).unwrap().0, next.address);
    assert_eq!(
        store.signer_for_app("openrouter.credits").unwrap().0,
        first.address
    );
    change(dir, Change::Archive(next.id));
    assert!(store.connected_signer(k).is_none());
    assert!(tacit_signature(dir, next.id, &next.address).is_err());
    change(dir, Change::Unarchive(next.id));
    assert!(store.connected_signer(k).is_none());
    change(dir, Change::Archive(first.id));
    assert!(store.signer_for_app("openrouter.credits").is_none());
    assert!(store.signer_for_app("antseed.tempo").is_none());
    assert_eq!(
        store.wallet_address_for_kind(k),
        Some(first.address.as_str())
    );
    assert_eq!(fs::read(store.path()).unwrap(), bytes);
    assert_eq!(credentials(dir).unwrap().list_wallets().len(), 2);
}

#[test]
fn wrong_session_stale_revision_unknown_route_and_corruption_fail_closed() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let mut store = credentials(dir).unwrap();
    let a = store.create_wallet(WalletKind::Venice, "original").unwrap();
    let calls = std::cell::Cell::new(0);
    assert!(
        apply(dir, 0, Change::Archive(a.id), || {
            calls.set(calls.get() + 1);
            if calls.get() > 1 {
                Err(STALE.into())
            } else {
                Ok(())
            }
        })
        .is_err()
    );
    assert!(!dir.join(FILE).exists());
    assert!(apply(dir, 0, Change::Connect("arbitrary", a.id), || Ok(())).is_err());
    change(dir, Change::Default(a.id));
    assert!(apply(dir, 0, Change::Archive(a.id), || Ok(())).is_err());
    assert!(tacit_signature(dir, a.id, "another-address").is_err());
    fs::write(dir.join(FILE), b"broken").unwrap();
    assert!(snapshot(dir).is_err());
    assert!(store.connected_signer(WalletKind::Venice).is_none());
    assert!(apply(dir, 1, Change::Default(a.id), || Ok(())).is_err());
    assert_eq!(fs::read(dir.join(FILE)).unwrap(), b"broken");
}

#[test]
fn tacit_v2_eip191_mainnet_matches_upstream_identity_fixture() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let mut store = credentials(dir).unwrap();
    let hex = "01".repeat(32);
    let addr = "0x1a642f0e3c3af545e7acbd38b07251b3990914f1";
    let entry = VaultEntry::new(WalletKind::Venice, addr, format!("0x{hex}"));
    let raw = WalletRecoveryVault::seal(
        &[entry],
        PASS,
        WalletRecoveryVault::MIN_ROUNDS,
        chrono::Utc::now(),
    )
    .unwrap();
    store.import_cloakvault_bytes(&raw, PASS).unwrap();
    let a = &accounts(dir).unwrap()[0];
    assert_eq!(a.address.to_lowercase(), addr);
    let sig = tacit_signature(dir, a.id, &a.address).unwrap();
    assert_eq!(TACIT_V2.len(), 414);
    let expected = concat!(
        "b8c544227d1c04b8f88a1c924b22e12f4d6655d043cc4795c55c2ffeef15540f",
        "48c9256213df2e21bb2a0c0b8a05f786a8aa93828c32a87f1ee218fa6bd4c5621b"
    );
    assert_eq!(hex::encode(sig.as_slice()), expected);
}

#[test]
fn portable_backup_restores_children_without_restoring_permissions() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let path = &tmp.path().join("new.cloakseed");
    let v = change(
        dir,
        Change::Create {
            label: "new",
            path,
            passphrase: PASS,
        },
    );
    let a = &v.accounts[0];
    let root = a.wallet_id.unwrap();
    change(dir, Change::Connect("venice", a.id));
    let two = change(dir, Change::NewAddress(root));
    let saved = fs::read(path).unwrap();
    assert!(
        apply(
            dir,
            two.revision,
            Change::Backup {
                wallet_id: root,
                path,
                passphrase: PASS
            },
            || Ok(())
        )
        .is_err()
    );
    assert_eq!(fs::read(path).unwrap(), saved);
    let path = &tmp.path().join("two.cloakseed");
    change(
        dir,
        Change::Backup {
            wallet_id: root,
            path,
            passphrase: PASS,
        },
    );
    let fresh = tempfile::tempdir().unwrap();
    let dst = fresh.path();
    assert!(
        apply(
            dst,
            0,
            Change::Restore {
                path,
                passphrase: "wrong test password"
            },
            || Ok(())
        )
        .is_err()
    );
    assert!(accounts(dst).unwrap().is_empty());
    let after = change(
        dst,
        Change::Restore {
            path,
            passphrase: PASS,
        },
    );
    assert_eq!(after.accounts.len(), 2);
    for (orig, new) in two.accounts.iter().zip(after.accounts.iter()) {
        assert_eq!(orig.address, new.address);
        assert_ne!(orig.id, new.id);
    }
    assert!(after.connections.iter().all(|c| c.account_id.is_none()));
}

#[test]
fn a_thousand_new_roles_have_no_implicit_payer_and_can_reuse_one_account() {
    let tmp = tempfile::tempdir().unwrap();
    let mut store = credentials(tmp.path()).unwrap();
    let account = store.create_wallet(WalletKind::Tempo, "owner").unwrap();
    let apps: Vec<_> = (0..1000).map(|i| format!("service.{i}")).collect();
    let mut registry = Registry::default();
    let roles = || {
        apps.iter().map(|id| Role {
            app: id,
            label: id,
            legacy: None,
        })
    };
    let empty = registry.project(&store, roles());
    assert!(empty.connections.iter().all(|c| c.account_id.is_none()));
    for app in &apps {
        registry
            .change(tmp.path(), &empty, Change::Connect(app, account.id))
            .unwrap();
    }
    registry
        .change(tmp.path(), &empty, Change::Disconnect(&apps[32]))
        .unwrap();
    let view = registry.project(&store, roles());
    assert_eq!(view.accounts.len(), 1);
    assert_eq!(view.connections.len(), 1000);
    assert_eq!(view.connections[32].account_id, None);
    assert_eq!(
        view.connections
            .iter()
            .filter(|c| c.account_id == Some(account.id))
            .count(),
        999
    );
    assert_eq!(store.list_wallets().len(), 1);
}
#[test]
fn missing_sidecar_does_not_reenable_a_legacy_payer() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let mut store = credentials(dir).unwrap();
    let original = store.create_wallet(WalletKind::Venice, "owner").unwrap();
    let addresses = store.connected_provider_addresses().unwrap();
    assert_eq!(addresses[&WalletKind::Venice], original.address);
    change(dir, Change::Disconnect("venice"));
    fs::remove_file(dir.join(FILE)).unwrap();
    assert!(has_routing_state(dir));
    assert!(store.connected_signer(WalletKind::Venice).is_none());
    assert!(store.connected_provider_addresses().is_err());
    assert!(snapshot(dir).is_err());
}
