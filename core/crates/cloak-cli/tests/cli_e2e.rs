use std::fs;
use std::io::Write;
use std::process::{Command, Stdio};

#[test]
fn binary_scrub_check_exits_2_without_echoing_secret_and_print_config_emits_json() {
    let bin = env!("CARGO_BIN_EXE_cloak");
    let dir = tempfile::tempdir().unwrap();
    let leaked_file = dir.path().join("leaked.env");
    let aws = "AKIAIOSFODNN7EXAMPLE";
    fs::write(&leaked_file, format!("AWS_ACCESS_KEY_ID={aws}\n")).unwrap();

    let check_out = Command::new(bin)
        .args(["scrub", "--check", "--json", leaked_file.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(check_out.status.code(), Some(2));
    let stdout = String::from_utf8_lossy(&check_out.stdout);
    let stderr = String::from_utf8_lossy(&check_out.stderr);
    assert!(!stdout.contains(aws), "Raw secret leaked to stdout!");
    assert!(!stderr.contains(aws), "Raw secret leaked to stderr!");
    let parsed: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(parsed["clean"], false);
    assert_eq!(parsed["hitCount"], 1);

    // Pipe scrub mode scrubs both secret and entity
    let mut child = Command::new(bin)
        .args(["scrub", "--mask-entities", "--private-term", "SecretCo"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(format!("SecretCo key={aws} mail=dev@acme.org").as_bytes())
        .unwrap();
    let pipe_out = child.wait_with_output().unwrap();
    assert!(pipe_out.status.success());
    let cleaned = String::from_utf8_lossy(&pipe_out.stdout);
    assert!(!cleaned.contains(aws));
    assert!(!cleaned.contains("SecretCo"));
    assert!(!cleaned.contains("dev@acme.org"));
    assert!(cleaned.contains("[REDACTED_SECRET]"));

    // mcp-proxy --print-config outputs valid JSON config
    let cfg_out = Command::new(bin)
        .args([
            "mcp-proxy",
            "--read-only",
            "--print-config",
            "--server-name",
            "fs",
            "--",
            "npx",
            "-y",
            "@modelcontextprotocol/server-filesystem",
            ".",
        ])
        .output()
        .unwrap();
    assert!(cfg_out.status.success());
    let cfg_json: serde_json::Value = serde_json::from_slice(&cfg_out.stdout).unwrap();
    assert_eq!(cfg_json["mcpServers"]["fs"]["args"][0], "mcp-proxy");
    assert_eq!(cfg_json["mcpServers"]["fs"]["args"][1], "--read-only");
}
