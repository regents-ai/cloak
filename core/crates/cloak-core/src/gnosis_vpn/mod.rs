//! Shared cross-platform Gnosis VPN (HOPR incentivized mixnet) rail for `Private → Gnosis VPN`.
//!
//! Privilege & trust boundary:
//! - Strictly separates Cloak's app-scoped Tor proxy from Gnosis VPN's machine-wide WireGuard +
//!   HOPR tunnel (`gnosis_vpn-root` privileged daemon + per-user `gnosis_vpn-worker` +
//!   `gnosis_vpn-ctl` CLI).
//! - Verifies SHA-256 pins before executing `gnosis_vpn-ctl`, handles single-worker ownership
//!   conflicts (`InUseByOtherUser` / `NOPERM`), enforces `ApprovalBindingV3` + live
//!   `PolicyEpochStore` revalidation on tunnel transitions, and tears down unconditionally when
//!   switching to `Local only` or `Offline Session`.

pub mod mcp;
pub mod policy;
pub mod protocol;
pub mod verify;

pub use mcp::{
    GNOSIS_VPN_MCP_PROPOSE_TOOLS, GNOSIS_VPN_MCP_READ_TOOLS, dispatch_gnosis_vpn_mcp_tool,
    dispatch_gnosis_vpn_mcp_tool_with_runner, gnosis_vpn_mcp_tool_definitions,
};
pub use policy::{
    GNOSIS_VPN_MAX_EVENTS, GNOSIS_VPN_MAX_PROPOSALS, GnosisVpnActionKind, GnosisVpnActionOutcome,
    GnosisVpnActionRequest, GnosisVpnApprovalPrepareRequest, GnosisVpnApprovalReview,
    GnosisVpnAuditEvent, GnosisVpnError, GnosisVpnJournal, GnosisVpnPendingApproval,
    GnosisVpnPinRequest, GnosisVpnPostureDecision, GnosisVpnPostureInput, GnosisVpnProposal,
    GnosisVpnProposalCreateRequest, GnosisVpnProposalStatus, GnosisVpnRuntimeEnv,
    GnosisVpnTeardownOutcome, GnosisVpnWorkspaceSnapshot, TorVsMixnetRow,
    collect_gnosis_vpn_pending_proposals, create_agent_proposal, default_gnosis_vpn_journal_path,
    evaluate_gnosis_vpn_posture, execute_gnosis_vpn_action_with_runner, inspect_gnosis_vpn_status,
    inspect_gnosis_vpn_status_with_runner, load_gnosis_vpn_journal_read_only, pin_verified_binary,
    pin_verified_binary_in_dirs, prepare_gnosis_vpn_approval,
    teardown_gnosis_vpn_for_posture_with_runner, tor_vs_mixnet_comparison, unpin_binary,
    update_gnosis_vpn_proposal_status, validate_destination_id, validate_keep_alive,
};
pub use protocol::{
    CtlExecOutput, DEFAULT_KEEP_ALIVE, EX_NOPERM, EX_PROTOCOL, EX_TEMPFAIL, EX_UNAVAILABLE,
    EX_USAGE, FixtureCtlRunner, GnosisVpnConnectionPhase, GnosisVpnConnectionSummary,
    GnosisVpnCtlRunner, GnosisVpnDaemonInfo, GnosisVpnDaemonSnapshot, GnosisVpnDestination,
    GnosisVpnFundingReadiness, GnosisVpnFundingSummary, GnosisVpnReachability,
    VerifiedProcessCtlRunner, format_wei_18, is_zero_balance, parse_action_reply,
    parse_funding_from_status_and_balance, parse_info_json, query_daemon_snapshot,
    query_daemon_snapshot_with_options,
};
pub use verify::{
    BinaryPinState, DEFAULT_SOCKET_PATH, GNOSIS_VPN_CHAIN_ID, GNOSIS_VPN_CLIENT_REPO_URL,
    GNOSIS_VPN_GENESIS_URL, GNOSIS_VPN_GPG_FINGERPRINT, GNOSIS_VPN_GPG_KEY_ID,
    GNOSIS_VPN_LATEST_VERSION, GNOSIS_VPN_RELEASES_URL, GnosisVpnBinaryReport, GnosisVpnBinaryRole,
    GnosisVpnBinaryStatus, GnosisVpnInstallGuide, GnosisVpnInstallStep, PinnedBinaryEntry,
    build_install_guide, current_platform_label, inspect_binaries, inspect_single_binary,
    is_safe_binary_path, normalize_sha256_hex, standard_install_dirs,
    validate_pinned_binary_location, validate_socket_path, verify_ctl_for_execution,
};
