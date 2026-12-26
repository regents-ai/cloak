//! Integration and security-invariant tests for `cloak_core::pqc_audit`.

use std::fs;
#[cfg(unix)]
use std::path::Path;

use cloak_core::pqc_audit::{
    PQC_AUDIT_SCHEMA_VERSION, PqcAuditMode, PqcStatus, PqcTlsProbeRequest,
    classify_openssl_version, classify_ssh_kex_output, classify_tool_version,
    evaluate_tls_probe_gate, parse_tls_probe_outputs, probe_tls_endpoint, scan_repo,
};
use cloak_core::security_profile::SecurityProfile;
use tempfile::tempdir;

#[test]
fn ssh_kex_classifier_catches_macos_classical_first_and_accepts_mlkem() {
    let apple_default = "\
user sean
kexalgorithms ecdh-sha2-nistp256,mlkem768x25519-sha256,sntrup761x25519-sha512
";
    let f = classify_ssh_kex_output(apple_default).expect("finding");
    assert_eq!(f.technology, "pins");
    assert_eq!(f.status, PqcStatus::UpgradeRecommended);
    assert!(f.evidence.contains("ecdh-sha2-nistp256"));

    let pq_first = "kexalgorithms mlkem768x25519-sha256,sntrup761x25519-sha512,curve25519-sha256\n";
    let f_pq = classify_ssh_kex_output(pq_first).expect("finding");
    assert_eq!(f_pq.technology, "openssh");
    assert_eq!(f_pq.status, PqcStatus::QuantumReady);
    assert!(f_pq.evidence.contains("mlkem768x25519-sha256"));

    let sntrup_first = "kexalgorithms sntrup761x25519-sha512@openssh.com,curve25519-sha256\n";
    let f_sn = classify_ssh_kex_output(sntrup_first).expect("finding");
    assert_eq!(f_sn.status, PqcStatus::QuantumReady);
}

#[test]
fn openssl_and_tool_version_classifiers_enforce_exact_pqc_thresholds() {
    let libressl = classify_openssl_version("/usr/bin/openssl", "LibreSSL 3.3.6");
    assert_eq!(libressl.status, PqcStatus::UpgradeRecommended);

    let ssl_old =
        classify_openssl_version("/opt/homebrew/bin/openssl", "OpenSSL 3.4.1 11 Feb 2025");
    assert_eq!(ssl_old.status, PqcStatus::UpgradeRecommended);

    let ssl_pq = classify_openssl_version("/opt/homebrew/bin/openssl", "OpenSSL 3.5.0 8 Apr 2025");
    assert_eq!(ssl_pq.status, PqcStatus::QuantumReady);

    assert_eq!(
        classify_tool_version("openssh", "OpenSSH_9.9p1")
            .unwrap()
            .status,
        PqcStatus::QuantumReady
    );
    assert_eq!(
        classify_tool_version("openssh", "OpenSSH_9.8p1")
            .unwrap()
            .status,
        PqcStatus::UpgradeRecommended
    );
    assert_eq!(
        classify_tool_version("age", "age: v1.3.0").unwrap().status,
        PqcStatus::QuantumReady
    );
    assert_eq!(
        classify_tool_version("age", "age: v1.2.1").unwrap().status,
        PqcStatus::UpgradeRecommended
    );
    assert_eq!(
        classify_tool_version("sops", "sops 3.12.0").unwrap().status,
        PqcStatus::QuantumReady
    );
    assert_eq!(
        classify_tool_version("sops", "sops 3.9.4").unwrap().status,
        PqcStatus::UpgradeRecommended
    );
    assert_eq!(
        classify_tool_version("tailscale", "tailscale: 1.106.4")
            .unwrap()
            .status,
        PqcStatus::QuantumReady
    );
    assert_eq!(
        classify_tool_version("tailscale", "tailscale: 1.94.2")
            .unwrap()
            .status,
        PqcStatus::UpgradeRecommended
    );
    assert_eq!(
        classify_tool_version("go", "go version go1.24.2 darwin/arm64")
            .unwrap()
            .status,
        PqcStatus::QuantumReady
    );
    assert_eq!(
        classify_tool_version("go", "go version go1.23.6 darwin/arm64")
            .unwrap()
            .status,
        PqcStatus::UpgradeRecommended
    );
    assert_eq!(
        classify_tool_version("nodejs", "node v24.5.0 (OpenSSL 3.5.0)")
            .unwrap()
            .status,
        PqcStatus::QuantumReady
    );
    assert_eq!(
        classify_tool_version("nodejs", "node v22.20.0 (OpenSSL 3.5.0)")
            .unwrap()
            .status,
        PqcStatus::QuantumReady
    );
    assert_eq!(
        classify_tool_version("nodejs", "node v20.18.1 (OpenSSL 3.0.15)")
            .unwrap()
            .status,
        PqcStatus::UpgradeRecommended
    );
    assert_eq!(
        classify_tool_version("python", "3.9.6 LibreSSL 2.8.3")
            .unwrap()
            .status,
        PqcStatus::UpgradeRecommended
    );
    assert_eq!(
        classify_tool_version("python", "3.13.3 OpenSSL 3.5.0")
            .unwrap()
            .status,
        PqcStatus::QuantumReady
    );
    assert_eq!(
        classify_tool_version("docker", "Docker version 29.10.1")
            .unwrap()
            .status,
        PqcStatus::UpgradeRecommended
    );
    assert_eq!(
        classify_tool_version("docker", "Docker version 29.10.2")
            .unwrap()
            .status,
        PqcStatus::QuantumReady
    );
    assert_eq!(
        classify_tool_version("1password", "op: 2.30.0")
            .unwrap()
            .status,
        PqcStatus::ManualCheck
    );
    assert_eq!(
        classify_tool_version("curl-git-https", "curl 8.7.1 OpenSSL/3.0.15")
            .unwrap()
            .status,
        PqcStatus::UpgradeRecommended
    );
    assert_eq!(
        classify_tool_version("curl-git-https", "curl 8.13.0 OpenSSL/3.5.0")
            .unwrap()
            .status,
        PqcStatus::QuantumReady
    );
    assert_eq!(
        classify_tool_version("curl-git-https", "curl 8.7.1 LibreSSL/3.3.6")
            .unwrap()
            .status,
        PqcStatus::UpgradeRecommended
    );
}

#[test]
fn scan_repo_detects_classical_vs_pq_manifests_and_never_leaks_secrets() {
    let dir = tempdir().expect("tempdir");
    let root = dir.path();

    let fake_key_secret = "SUPER_SECRET_KEY_BODY_DO_NOT_LEAK_99887766";
    let fake_age_secret = "AGE-SECRET-KEY-1QQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQ1234";
    let fake_wg_psk = "TOP_SECRET_WIREGUARD_PSK_VALUE_NEVER_PRINT";

    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = \"demo\"\n[dependencies]\nrustls = { version = \"0.23\", features = [\"ring\"] }\n",
    )
    .unwrap();
    fs::write(root.join("go.mod"), "module example.com/demo\n\ngo 1.22\n").unwrap();
    fs::write(
        root.join("Dockerfile"),
        "FROM debian:bookworm-slim\nRUN echo ok\n",
    )
    .unwrap();
    fs::write(
        root.join(".sops.yaml"),
        "creation_rules:\n  - age: age1ql3z7hjy54pw3hyww5ayyfg7zqgvc7w3j2elw8zmrj2kg5sfn9aqmcac8p\n",
    )
    .unwrap();
    fs::write(
        root.join("Package.swift"),
        "// swift-tools-version: 6.2\nlet p = Package(name: \"Demo\", platforms: [.macOS(.v14)])\n",
    )
    .unwrap();
    fs::write(
        root.join("leaked.pem"),
        format!(
            "-----BEGIN OPENSSH PRIVATE KEY-----\n{fake_key_secret}\n-----END OPENSSH PRIVATE KEY-----\n"
        ),
    )
    .unwrap();
    fs::write(
        root.join("secrets.env"),
        format!("IDENTITY={fake_age_secret}\nPresharedKey = {fake_wg_psk}\n"),
    )
    .unwrap();

    let report = scan_repo(root).expect("scan_repo succeeds");
    assert_eq!(report.schema_version, PQC_AUDIT_SCHEMA_VERSION);
    assert_eq!(report.mode, PqcAuditMode::OfflineRepo);
    assert!(report.offline_only);
    assert_eq!(report.summary.bytes_sent, 0);
    assert!(report.summary.files_scanned >= 7);

    let has_upgrade = |tech: &str| {
        report
            .findings
            .iter()
            .any(|f| f.technology == tech && f.status == PqcStatus::UpgradeRecommended)
    };
    assert!(has_upgrade("rust"));
    assert!(has_upgrade("go"));
    assert!(has_upgrade("docker"));
    assert!(has_upgrade("sops"));
    assert!(has_upgrade("swift-apple"));
    assert!(has_upgrade("key-material"));
    assert!(has_upgrade("age"));

    // Zero-secret-leak guarantee across the entire serialized JSON report.
    let serialized = serde_json::to_string(&report).expect("serialize report");
    assert!(!serialized.contains(fake_key_secret));
    assert!(!serialized.contains(fake_age_secret));
    assert!(!serialized.contains(fake_wg_psk));
    assert!(!serialized.contains("age1ql3z7hjy54pw3hyww5ayyfg7zqgvc7w3j2elw8zmrj2kg5sfn9aqmcac8p"));
    assert!(serialized.contains("leaked.pem:1"));
}

#[test]
fn scan_repo_detects_quantum_ready_manifests() {
    let dir = tempdir().expect("tempdir");
    let root = dir.path();

    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = \"pq\"\n[dependencies]\nrustls = { version = \"0.23.48\", features = [\"aws-lc-rs\"] }\n",
    )
    .unwrap();
    fs::write(root.join("go.mod"), "module example.com/pq\n\ngo 1.24.1\n").unwrap();
    fs::write(root.join("Dockerfile"), "FROM debian:trixie-slim\n").unwrap();
    fs::write(
        root.join(".sops.yaml"),
        "creation_rules:\n  - age: age1pq1qpzry9x8gf2tvdw0s3jn54khce6mua7l\n",
    )
    .unwrap();
    fs::write(
        root.join("Package.swift"),
        "let p = Package(name: \"PQ\", platforms: [.macOS(\"26.0\")])\n",
    )
    .unwrap();

    let report = scan_repo(root).expect("scan_repo succeeds");
    assert_eq!(report.summary.upgrade_recommended, 0);
    for tech in ["rust", "go", "docker", "sops", "swift-apple"] {
        assert!(
            report
                .findings
                .iter()
                .any(|f| f.technology == tech && f.status == PqcStatus::QuantumReady),
            "expected QuantumReady finding for {tech}"
        );
    }
}

#[cfg(unix)]
#[test]
fn scan_repo_refuses_symlinks_with_o_nofollow_and_parent_traversal() {
    use std::os::unix::fs::symlink;

    let outside = tempdir().expect("outside");
    let outside_secret = "OUTSIDE_SYMLINK_SECRET_MUST_NEVER_BE_READ";
    let outside_file = outside.path().join("outside.pem");
    fs::write(
        &outside_file,
        format!("-----BEGIN RSA PRIVATE KEY-----\n{outside_secret}\n"),
    )
    .unwrap();

    let dir = tempdir().expect("repo");
    let root = dir.path();
    fs::write(root.join("go.mod"), "module example.com/safe\n\ngo 1.24\n").unwrap();
    symlink(&outside_file, root.join("linked.pem")).expect("file symlink");
    symlink(outside.path(), root.join("linked_dir")).expect("dir symlink");

    // 1. Nested file & directory symlinks are skipped and never read.
    let report = scan_repo(root).expect("scan succeeds while skipping nested symlinks");
    assert!(report.summary.symlinks_skipped >= 2);
    let json = serde_json::to_string(&report).unwrap();
    assert!(!json.contains("linked.pem"));
    assert!(!json.contains("linked_dir"));
    assert!(!json.contains(outside_secret));
    assert!(
        !report
            .findings
            .iter()
            .any(|f| f.technology == "key-material")
    );

    // 2. Passing a symlink as root itself is refused fail-closed.
    let link_root = outside.path().join("root_symlink");
    symlink(root, &link_root).expect("root symlink");
    let err = scan_repo(&link_root).unwrap_err();
    assert_eq!(err.code(), "unsafe_path");

    // 3. Parent traversal is refused fail-closed.
    let traversal = root.join("..").join(root.file_name().unwrap());
    let err_trav = scan_repo(&traversal).unwrap_err();
    assert_eq!(err_trav.code(), "unsafe_path");

    // 4. Empty path is refused fail-closed.
    assert_eq!(scan_repo(Path::new("")).unwrap_err().code(), "unsafe_path");

    // 5. Permission-denied regular file (EACCES) does not inflate symlinks_skipped.
    use std::os::unix::fs::PermissionsExt;
    let perm_dir = tempdir().expect("perm_dir");
    let unreadable = perm_dir.path().join("locked.txt");
    fs::write(&unreadable, "plain text").unwrap();
    fs::set_permissions(&unreadable, fs::Permissions::from_mode(0o000)).unwrap();
    let perm_report = scan_repo(perm_dir.path()).expect("scan handles unreadable regular files");
    let _ = fs::set_permissions(&unreadable, fs::Permissions::from_mode(0o644));
    assert_eq!(perm_report.summary.symlinks_skipped, 0);
}

#[test]
fn live_tls_probe_gate_fails_closed_on_local_only_offline_tor_and_ssrf() {
    let base = |profile, offline, via_tor, proxy: Option<&str>, host: &str| PqcTlsProbeRequest {
        host: host.to_owned(),
        port: Some(443),
        security_profile: profile,
        offline_session_enforced: offline,
        via_tor,
        tor_socks_proxy: proxy.map(str::to_owned),
    };

    // LocalOnly blocks live TLS probes fail-closed.
    let err_local = probe_tls_endpoint(&base(
        SecurityProfile::LocalOnly,
        false,
        false,
        None,
        "example.com",
    ))
    .unwrap_err();
    assert_eq!(err_local.code(), "local_only_profile");

    // Strict Offline Session blocks live TLS probes even under PrivateCloud.
    let err_offline = probe_tls_endpoint(&base(
        SecurityProfile::PrivateCloud,
        true,
        false,
        None,
        "example.com",
    ))
    .unwrap_err();
    assert_eq!(err_offline.code(), "offline_session_active");

    // AnonCloud without Tor socket fails closed.
    let err_anon = evaluate_tls_probe_gate(&base(
        SecurityProfile::AnonCloud,
        false,
        false,
        None,
        "example.com",
    ))
    .unwrap_err();
    assert_eq!(err_anon.code(), "tor_not_running");

    // AnonCloud with valid Tor proxy enforces use_tor == true.
    let ok_anon = evaluate_tls_probe_gate(&base(
        SecurityProfile::AnonCloud,
        false,
        true,
        Some("socks5h://127.0.0.1:9050"),
        "example.com",
    ))
    .expect("anon with Tor allowed");
    assert!(ok_anon.use_tor);
    assert_eq!(ok_anon.route_label, "Tor");

    // Non-loopback Tor proxy is rejected fail-closed.
    let err_proxy = evaluate_tls_probe_gate(&base(
        SecurityProfile::PrivateCloud,
        false,
        true,
        Some("http://attacker.example:8080"),
        "example.com",
    ))
    .unwrap_err();
    assert_eq!(err_proxy.code(), "invalid_tor_proxy");

    // SSRF / loopback / IP literal / flag injection targets are all rejected.
    for bad_host in [
        "",
        "localhost",
        "127.0.0.1",
        "169.254.169.254",
        "10.0.0.1",
        "[::1]",
        "printer.local",
        "db.internal",
        "foo.localhost",
        "-connect",
        "https://example.com",
        "example.com/path",
        "example.com;id",
        "0177.0.0.1",
    ] {
        let err = evaluate_tls_probe_gate(&base(
            SecurityProfile::PrivateCloud,
            false,
            false,
            None,
            bad_host,
        ))
        .unwrap_err();
        assert_eq!(
            err.code(),
            "invalid_target",
            "expected invalid_target for host {bad_host:?}"
        );
    }

    // Port 0 rejected.
    let mut port_zero = base(
        SecurityProfile::PrivateCloud,
        false,
        false,
        None,
        "example.com",
    );
    port_zero.port = Some(0);
    assert_eq!(
        evaluate_tls_probe_gate(&port_zero).unwrap_err().code(),
        "invalid_target"
    );
}

#[test]
fn tls_probe_output_parser_distinguishes_hybrid_classical_tls12_and_inconclusive() {
    let pq = parse_tls_probe_outputs(
        "cloudflare.com",
        443,
        "Tor",
        "OpenSSL 3.5.0",
        "New, TLSv1.3, Cipher is TLS_AES_256_GCM_SHA384\nNegotiated TLS1.3 group: X25519MLKEM768\n",
        "Negotiated TLS1.3 group: X25519MLKEM768\n",
        "Negotiated TLS1.3 group: X25519MLKEM768\n",
    );
    assert_eq!(pq.status, PqcStatus::QuantumReady);
    assert_eq!(pq.hybrid_pq_supported, Some(true));
    assert_eq!(pq.negotiated_group.as_deref(), Some("X25519MLKEM768"));
    assert_eq!(pq.route_label, "Tor");

    let classical = parse_tls_probe_outputs(
        "legacy.example.com",
        443,
        "Direct HTTPS",
        "OpenSSL 3.5.0",
        "New, TLSv1.3, Cipher is TLS_AES_256_GCM_SHA384\n",
        "alert handshake failure\nNegotiated TLS1.3 group: <NULL>\n",
        "Negotiated TLS1.3 group: X25519\n",
    );
    assert_eq!(classical.status, PqcStatus::UpgradeRecommended);
    assert_eq!(classical.hybrid_pq_supported, Some(false));
    assert_eq!(classical.negotiated_group.as_deref(), Some("X25519"));

    let tls12 = parse_tls_probe_outputs(
        "tls12.example.com",
        443,
        "Direct HTTPS",
        "OpenSSL 3.5.0",
        "New, TLSv1.2, Cipher is ECDHE-RSA-AES128-GCM-SHA256\n",
        "alert protocol version\n",
        "alert protocol version\n",
    );
    assert_eq!(tls12.status, PqcStatus::UpgradeRecommended);
    assert_eq!(tls12.hybrid_pq_supported, Some(false));

    let unreachable = parse_tls_probe_outputs(
        "timeout.example.com",
        443,
        "Direct HTTPS",
        "OpenSSL 3.5.0",
        "",
        "",
        "",
    );
    assert_eq!(unreachable.status, PqcStatus::ManualCheck);
    assert_eq!(unreachable.hybrid_pq_supported, None);
}
