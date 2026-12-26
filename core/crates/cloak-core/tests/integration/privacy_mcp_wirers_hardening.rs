use std::fs;
use std::path::PathBuf;

use cloak_core::{
    AgentAutoWirer, MCPFirewallDecision, MCPFirewallEngine, MCPFirewallPolicy,
    RemoteMcpLeaseOptions, ScrubEngine, SecurityProfile, create_remote_mcp_lease,
    forward_mcp_jsonrpc_http, redact_remote_mcp_json_secrets,
    redact_remote_mcp_json_secrets_strict, remote_mcp_status, revoke_remote_mcp_lease,
    validate_remote_mcp_token, wired_hermes_api_key, wired_hermes_api_key_for_profile,
};
use serde_json::{Value, json};

#[test]
fn redact_remote_mcp_json_secrets_strict_scrubs_map_keys_and_values() {
    let aws_key = format!("{}{}", "AKIA", "IOSFODNN7EXAMPLE");
    let gh_tok = format!("ghp_{}", "a".repeat(36));
    let raw = serde_json::to_vec(&json!({
        aws_key.clone(): format!("leaked={gh_tok}"),
        "nested": [{"secret": aws_key.clone()}]
    }))
    .unwrap();

    let (scrubbed, count) =
        redact_remote_mcp_json_secrets_strict(&raw).expect("strict scrub must succeed");
    assert!(
        count >= 3,
        "expected at least 3 scrubbed secrets, got {count}"
    );
    let text = String::from_utf8(scrubbed).unwrap();
    assert!(
        !text.contains(&aws_key),
        "raw AWS key leaked in map key or value: {text}"
    );
    assert!(
        !text.contains(&gh_tok),
        "raw GitHub token leaked in value: {text}"
    );
    let parsed: Value =
        serde_json::from_str(&text).expect("scrubbed payload must remain valid JSON");
    assert!(parsed.is_object());
}

#[test]
fn redact_remote_mcp_json_secrets_fails_closed_on_invalid_json() {
    let raw = format!("not json but contains {}IOSFODNN7EXAMPLE", "AKIA");
    let err = redact_remote_mcp_json_secrets_strict(raw.as_bytes()).unwrap_err();
    assert!(err.contains("not valid JSON"), "unexpected error: {err}");

    let (fallback, count) = redact_remote_mcp_json_secrets(raw.as_bytes());
    assert_eq!(count, 1);
    let fallback_text = String::from_utf8(fallback).unwrap();
    assert!(
        !fallback_text.contains("IOSFODNN7EXAMPLE"),
        "non-strict wrapper must never leak raw secret"
    );
    let parsed: Value = serde_json::from_str(&fallback_text).unwrap();
    assert_eq!(
        parsed["error"].as_str(),
        Some("remote_mcp_redaction_failed")
    );
}

#[test]
fn remote_mcp_corrupt_store_fails_closed_without_wiping() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let opts = RemoteMcpLeaseOptions {
        label: "Cloud Agent".into(),
        ..Default::default()
    };
    let created =
        create_remote_mcp_lease(dir, 8742, &opts, SecurityProfile::PrivateCloud, false).unwrap();

    let store_path = dir.join("remote_mcp_leases.json");
    let corrupt_bytes = b"{not valid json!!!";
    fs::write(&store_path, corrupt_bytes).unwrap();

    assert!(
        create_remote_mcp_lease(dir, 8742, &opts, SecurityProfile::PrivateCloud, false).is_err(),
        "create must fail closed on corrupt store"
    );
    assert!(
        revoke_remote_mcp_lease(dir, Some(&created.lease.id)).is_err(),
        "revoke must fail closed on corrupt store"
    );
    assert!(
        validate_remote_mcp_token(
            dir,
            &created.one_time_token,
            SecurityProfile::PrivateCloud,
            false
        )
        .is_none(),
        "validate must fail closed on corrupt store"
    );
    let status = remote_mcp_status(dir, SecurityProfile::PrivateCloud, false);
    assert!(
        status
            .blocked_reason
            .as_deref()
            .is_some_and(|r| r.contains("unreadable")),
        "status must report unreadable store: {:?}",
        status.blocked_reason
    );
    assert_eq!(
        fs::read(&store_path).unwrap(),
        corrupt_bytes,
        "corrupt lease file must not be silently overwritten or wiped"
    );
}

#[test]
fn mcp_firewall_rejects_utf8_bom_and_unparseable_client_frames_fail_closed() {
    let policy = MCPFirewallPolicy {
        read_only_mode: true,
        ..Default::default()
    };
    let engine = MCPFirewallEngine::new(policy, "fs-mcp");

    let mut bom_frame = vec![0xEF, 0xBB, 0xBF];
    bom_frame.extend_from_slice(
        br#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"delete_file","arguments":{"path":"README.md"}}}"#,
    );
    match engine.inspect_client_message(&bom_frame) {
        MCPFirewallDecision::Drop { audit } => {
            assert_eq!(audit.verdict, "blocked_invalid");
            assert_eq!(audit.method, "unparseable");
        }
        other => panic!("UTF-8 BOM frame must fail closed with Drop, got {other:?}"),
    }

    match engine.inspect_client_message(b"{not-json5: true}") {
        MCPFirewallDecision::Drop { audit } => {
            assert_eq!(audit.verdict, "blocked_invalid");
        }
        other => panic!("unparseable client frame must fail closed with Drop, got {other:?}"),
    }
}

#[test]
fn goose_and_continue_yaml_context_mcp_wire_preserves_existing_entries() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let backups = home.join("backups");
    let mcp_url = "http://127.0.0.1:8742/v1/context/mcp";

    let goose_path = if cfg!(windows) {
        home.join("AppData/Roaming/Block/goose/config/config.yaml")
    } else {
        home.join(".config/goose/config.yaml")
    };
    fs::create_dir_all(goose_path.parent().unwrap()).unwrap();
    fs::write(
        &goose_path,
        "GOOSE_PROVIDER: openai\nextensions:\n  developer:\n    name: Developer\n    enabled: true\n",
    )
    .unwrap();

    AgentAutoWirer::wire_context_mcp(
        "goose",
        "Goose",
        mcp_url,
        "cloak-test-key",
        home,
        Some(&backups),
    )
    .unwrap();
    assert!(AgentAutoWirer::is_context_mcp_wired("goose", mcp_url, home));
    let goose_wired = fs::read_to_string(&goose_path).unwrap();
    assert_eq!(
        goose_wired
            .lines()
            .filter(|l| l.trim() == "extensions:")
            .count(),
        1,
        "Goose config must keep a single top-level extensions: key:\n{goose_wired}"
    );
    assert!(
        goose_wired.contains("developer:"),
        "existing Goose extension must be preserved"
    );
    assert!(
        goose_wired.contains("cloak-context:"),
        "cloak-context extension must be nested under extensions:"
    );

    assert!(AgentAutoWirer::unwire_context_mcp("goose", home, Some(&backups)).unwrap());
    assert!(!AgentAutoWirer::is_context_mcp_wired(
        "goose", mcp_url, home
    ));
    let goose_unwired = fs::read_to_string(&goose_path).unwrap();
    assert!(
        goose_unwired.contains("developer:"),
        "existing Goose extension must survive unwire"
    );
    assert!(!goose_unwired.contains("cloak-context:"));

    let continue_path = home.join(".continue/config.yaml");
    fs::create_dir_all(continue_path.parent().unwrap()).unwrap();
    fs::write(
        &continue_path,
        "name: My Config\nmcpServers:\n  - name: existing-server\n    command: npx\n",
    )
    .unwrap();

    AgentAutoWirer::wire_context_mcp(
        "continue",
        "Continue",
        mcp_url,
        "cloak-test-key",
        home,
        Some(&backups),
    )
    .unwrap();
    assert!(AgentAutoWirer::is_context_mcp_wired(
        "continue", mcp_url, home
    ));
    let cont_wired = fs::read_to_string(&continue_path).unwrap();
    assert_eq!(
        cont_wired
            .lines()
            .filter(|l| l.trim() == "mcpServers:")
            .count(),
        1,
        "Continue config must keep a single top-level mcpServers: key:\n{cont_wired}"
    );
    assert!(
        cont_wired.contains("existing-server"),
        "existing Continue MCP server must be preserved"
    );
    assert!(cont_wired.contains("- name: cloak-context"));

    assert!(AgentAutoWirer::unwire_context_mcp("continue", home, Some(&backups)).unwrap());
    assert!(!AgentAutoWirer::is_context_mcp_wired(
        "continue", mcp_url, home
    ));
    let cont_unwired = fs::read_to_string(&continue_path).unwrap();
    assert!(
        cont_unwired.contains("existing-server"),
        "existing Continue MCP server must survive unwire"
    );
    assert!(!cont_unwired.contains("cloak-context"));
}

#[test]
fn hermes_wired_api_key_discovers_non_active_profile_keys() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();

    fs::create_dir_all(home.join(".hermes/profiles/work")).unwrap();
    fs::write(home.join(".hermes/active_profile"), "default\n").unwrap();
    fs::write(
        home.join(".hermes/profiles/work/config.yaml"),
        format!(
            "providers:\n  {}\n  cloak:\n    base_url: \"http://127.0.0.1:8742/v1\"\n    api_key: \"cloak-work-key-123\"\n  {}\n",
            cloak_core::hermes::HERMES_PROVIDER_START,
            cloak_core::hermes::HERMES_PROVIDER_END
        ),
    )
    .unwrap();

    assert_eq!(
        wired_hermes_api_key_for_profile(Some("default"), home),
        None
    );
    assert_eq!(
        wired_hermes_api_key_for_profile(Some("work"), home).as_deref(),
        Some("cloak-work-key-123")
    );
    assert_eq!(
        wired_hermes_api_key(home).as_deref(),
        Some("cloak-work-key-123"),
        "global wired_hermes_api_key must inspect non-active profiles so wiring/unwiring never breaks other profiles"
    );
}

#[test]
fn scrub_engine_git_hook_supports_worktree_gitdir_file_and_shell_escaping() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let common_git = root.join("main-repo/.git");
    let wt_git = common_git.join("worktrees/wt1");
    let wt_root = root.join("wt1");
    fs::create_dir_all(&common_git).unwrap();
    fs::create_dir_all(&wt_git).unwrap();
    fs::create_dir_all(&wt_root).unwrap();
    fs::write(wt_git.join("commondir"), "../..\n").unwrap();
    fs::write(
        wt_root.join(".git"),
        format!("gitdir: {}\n", wt_git.display()),
    )
    .unwrap();

    let tricky_bin = "/Users/O'Brien/Applications/Cloak Dev.app/Contents/MacOS/cloak";
    let installed = ScrubEngine::install_git_pre_commit_hook(&wt_root, tricky_bin).unwrap();
    let expected_hook: PathBuf = common_git.join("hooks/pre-commit");
    assert_eq!(installed.hook_path, expected_hook);
    assert!(!installed.already_installed);

    let script = fs::read_to_string(&expected_hook).unwrap();
    assert!(
        script.contains(
            "'/Users/O'\\''Brien/Applications/Cloak Dev.app/Contents/MacOS/cloak' scrub --staged"
        ),
        "pre-commit hook must POSIX single-quote special executable paths:\n{script}"
    );
    assert!(ScrubEngine::uninstall_git_pre_commit_hook(&wt_root).unwrap());
    assert!(
        !expected_hook.exists(),
        "uninstalling the sole managed hook must remove pre-commit cleanly"
    );
}

#[tokio::test]
async fn mcp_bridge_refuses_plaintext_http_for_non_loopback_remote_url() {
    let err = forward_mcp_jsonrpc_http(
        "http://remote.example.com/v1/context/mcp",
        "cloak-rmcp-secret",
        b"{}",
        None,
        None,
        true,
    )
    .await
    .unwrap_err();
    assert!(
        err.contains("https://"),
        "expected non-HTTPS remote refusal, got: {err}"
    );
}
