import Foundation

/// Explicit mutually exclusive phase of the Aztec Private + zk.money workspace.
public enum AztecWorkspacePhase: String, Codable, Equatable, Sendable {
    case offline
    case runtimePackInstalling
    case runtimePackNotStaged
    case runtimePackNotInstalled
    case accountNotCreated
    case accountLocked
    case reconciliationRequired
    case hardwareKeyMissing
    case pendingBridgeClaim
    case unfunded
    case proverInactive
    case ready
}

/// Every user- or agent-visible action across `zk.money` and `Aztec Private`.
public enum AztecActionID: String, CaseIterable, Codable, Identifiable, Sendable {
    case zkMoneyLookupHandle = "zkmoney_lookup_handle"
    case zkMoneyInspectLink = "zkmoney_inspect_link"
    case zkMoneyCreateRequest = "zkmoney_create_request"
    case zkMoneyVerifyOxide = "zkmoney_verify_oxide"
    case zkMoneyFundFromEvm = "zkmoney_fund_from_evm"
    case zkMoneyRevolutHandoff = "zkmoney_revolut_handoff"
    case installRuntimePack = "install_runtime_pack"
    case createAccount = "create_account"
    case unlockAccount = "unlock_account"
    case restoreBackup = "restore_backup"
    case reconcileAccount = "reconcile_account"
    case receivePrivate = "receive_private"
    case bridgeDeposit = "bridge_deposit"
    case claimBridgeNotes = "claim_bridge_notes"
    case sendPrivate = "send_private"
    case withdrawToL1 = "withdraw_to_l1"
    case managePermissions = "manage_permissions"
    case exportBackup = "export_backup"

    public var id: Self { self }
}

public enum AztecActionState: String, Codable, Equatable, Sendable {
    case available
    case blocked
    case needsHumanApproval = "needs_human_approval"
}

public struct AztecActionNode: Codable, Equatable, Identifiable, Sendable {
    public let id: AztecActionID
    public let surface: String
    public let title: String
    public let state: AztecActionState
    public let agentCanDrive: Bool
    public let blockers: [String]
    public let unblockHint: String
}

/// Pure, side-effect-free input snapshot for `AztecActionGraph.evaluate(_:)`.
public struct AztecActionGraphInput: Equatable, Sendable {
    public let network: AztecNetwork
    public let online: Bool
    public let offlineSessionEnforced: Bool
    public let packStaged: Bool
    public let packInstalled: Bool
    public let packBusy: Bool
    public let hasLocalHelperBinary: Bool
    public let hasWallet: Bool
    public let accountOpen: Bool
    public let needsReconcile: Bool
    public let p256LocalKeyMissing: Bool
    public let proverActive: Bool
    public let hasVerifiedBridgeTokens: Bool
    public let fundedTokenCount: Int
    public let pendingClaimCount: Int
    public let claimingBridgeCount: Int
    public let activeAuthWitCount: Int
    public let recentTxCount: Int
    public let busy: Bool
    public let proving: Bool
    public let oxideVerified: Bool
    public let pendingHandoffCount: Int
    public let mainnetEnabled: Bool

    public init(
        network: AztecNetwork = .testnet,
        online: Bool = false,
        offlineSessionEnforced: Bool = false,
        packStaged: Bool = false,
        packInstalled: Bool = false,
        packBusy: Bool = false,
        hasLocalHelperBinary: Bool = false,
        hasWallet: Bool = false,
        accountOpen: Bool = false,
        needsReconcile: Bool = false,
        p256LocalKeyMissing: Bool = false,
        proverActive: Bool = false,
        hasVerifiedBridgeTokens: Bool = false,
        fundedTokenCount: Int = 0,
        pendingClaimCount: Int = 0,
        claimingBridgeCount: Int = 0,
        activeAuthWitCount: Int = 0,
        recentTxCount: Int = 0,
        busy: Bool = false,
        proving: Bool = false,
        oxideVerified: Bool = false,
        pendingHandoffCount: Int = 0,
        mainnetEnabled: Bool = AztecNetwork.isMainnetEnabled
    ) {
        self.network = network
        self.online = online
        self.offlineSessionEnforced = offlineSessionEnforced
        self.packStaged = packStaged
        self.packInstalled = packInstalled
        self.packBusy = packBusy
        self.hasLocalHelperBinary = hasLocalHelperBinary
        self.hasWallet = hasWallet
        self.accountOpen = accountOpen
        self.needsReconcile = needsReconcile
        self.p256LocalKeyMissing = p256LocalKeyMissing
        self.proverActive = proverActive
        self.hasVerifiedBridgeTokens = hasVerifiedBridgeTokens
        self.fundedTokenCount = fundedTokenCount
        self.pendingClaimCount = pendingClaimCount
        self.claimingBridgeCount = claimingBridgeCount
        self.activeAuthWitCount = activeAuthWitCount
        self.recentTxCount = recentTxCount
        self.busy = busy
        self.proving = proving
        self.oxideVerified = oxideVerified
        self.pendingHandoffCount = pendingHandoffCount
        self.mainnetEnabled = mainnetEnabled
    }
}

/// Deterministic explicit state machine + human/agent action graph for Aztec + zk.money.
public struct AztecActionGraph: Codable, Equatable, Sendable {
    public let phase: AztecWorkspacePhase
    public let phaseTitle: String
    public let phaseTone: String
    public let recommendedActionId: AztecActionID
    public let recommendedTitle: String
    public let recommendedSummary: String
    public let recommendedCTA: String
    public let requiresHumanInCloak: Bool
    public let nodes: [AztecActionNode]

    public var availableCount: Int {
        nodes.filter { $0.state != .blocked }.count
    }

    public var blockedCount: Int {
        nodes.filter { $0.state == .blocked }.count
    }

    public static func evaluate(_ s: AztecActionGraphInput) -> AztecActionGraph {
        let offlineMsg = s.offlineSessionEnforced
            ? "Disable Strict Offline Session to allow Tor network access."
            : "Switch Security Profile out of Local only to allow Tor network access."
        let phase = resolvePhase(s)
        let (title, tone, recID, recTitle, recSummary, recCTA, needsHuman) = recommendation(
            phase: phase,
            input: s,
            offlineMsg: offlineMsg
        )
        let nodes = buildNodes(s, offlineMsg: offlineMsg)
        return AztecActionGraph(
            phase: phase,
            phaseTitle: title,
            phaseTone: tone,
            recommendedActionId: recID,
            recommendedTitle: recTitle,
            recommendedSummary: recSummary,
            recommendedCTA: recCTA,
            requiresHumanInCloak: needsHuman,
            nodes: nodes
        )
    }

    private static func resolvePhase(_ s: AztecActionGraphInput) -> AztecWorkspacePhase {
        if !s.online && !s.accountOpen { return .offline }
        if s.packBusy { return .runtimePackInstalling }
        if !s.hasLocalHelperBinary {
            return s.packStaged ? .runtimePackNotInstalled : .runtimePackNotStaged
        }
        if !s.accountOpen {
            return s.hasWallet ? .accountLocked : .accountNotCreated
        }
        if !s.online { return .offline }
        if s.needsReconcile || s.claimingBridgeCount > 0 { return .reconciliationRequired }
        if s.p256LocalKeyMissing { return .hardwareKeyMissing }
        if s.pendingClaimCount > 0 { return .pendingBridgeClaim }
        if s.fundedTokenCount == 0 { return .unfunded }
        if !s.proverActive { return .proverInactive }
        return .ready
    }

    private static func recommendation(
        phase: AztecWorkspacePhase,
        input s: AztecActionGraphInput,
        offlineMsg: String
    ) -> (String, String, AztecActionID, String, String, String, Bool) {
        switch phase {
        case .offline:
            return (
                "Offline", "off", .zkMoneyInspectLink,
                "Offline mode active",
                "\(offlineMsg) Local zk.money link inspection and request QR generation still work offline.",
                "Inspect Link Offline", false
            )
        case .runtimePackInstalling:
            return (
                "Installing Runtime", "working", .zkMoneyVerifyOxide,
                "Downloading Aztec proving runtime over Tor",
                "Local Aztec accounts unlock as soon as verification finishes. zk.money tools work right now.",
                "Verify Oxide Enclave", false
            )
        case .runtimePackNotStaged:
            return (
                "zk.money Ready · Pack Pending", "working", .zkMoneyVerifyOxide,
                "Use zk.money now; proving pack not yet staged",
                "Handle lookup, paylink inspection, Oxide verification, and EVM funding quotes work now. Local accounts wait for the signed runtime pack.",
                s.oxideVerified ? "Fund from EVM Wallet" : "Verify Oxide Enclave", false
            )
        case .runtimePackNotInstalled:
            return (
                "Install Runtime Pack", "attention", .installRuntimePack,
                "Install the Aztec proving runtime pack over Tor",
                "Downloads the verified helper and Apple Silicon ZK prover to unlock local Aztec accounts.",
                "Install Runtime Pack", true
            )
        case .accountNotCreated:
            return (
                "Account Not Created", "attention", .createAccount,
                "Create or restore your local Aztec account",
                "Keys stay on this Mac with Touch ID protection. Choose Schnorr for portable encrypted backups.",
                "Create Aztec Account", true
            )
        case .accountLocked:
            return (
                "Account Locked", "attention", .unlockAccount,
                "Unlock your local Aztec account with Touch ID",
                "Unlocks balances, receiving links, permissions, and private transfers on \(s.network.rawValue).",
                "Unlock Account", true
            )
        case .reconciliationRequired:
            return (
                "Reconciliation Required", "attention", .reconcileAccount,
                "Reconcile pending transactions and bridge claims",
                "Sending and bridging pause until Cloak confirms pending operations and L1 bridge state.",
                "Reconcile Now", true
            )
        case .hardwareKeyMissing:
            return (
                "Read-Only (Key Missing)", "attention", .exportBackup,
                "Hardware P-256 key missing on this Mac",
                "This restored account can view balances and sync, but signing requires the original Mac.",
                "Export Backup", true
            )
        case .pendingBridgeClaim:
            let claimLabel = AztecDisplayFormatter.pluralized(
                s.pendingClaimCount, singular: "pending bridge deposit", plural: "pending bridge deposits"
            )
            return (
                "Bridge Claim Ready", "working", .claimBridgeNotes,
                "Claim \(claimLabel)",
                "Finish claiming L1 bridge notes into your private Aztec balance before spending them.",
                "Review Pending Claim", true
            )
        case .unfunded:
            if s.hasVerifiedBridgeTokens {
                return (
                    "Account Unfunded", "working", .bridgeDeposit,
                    "Fund your private account (0 spendable balance)",
                    "Receive a private payment link or bridge tokens from Ethereum before sending.",
                    "Bridge from Ethereum", true
                )
            }
            return (
                "Account Unfunded", "working", .receivePrivate,
                "Fund your private account (0 spendable balance)",
                "Share a single-use Receive link, switch to Local Sandbox for bridge tests, or use zk.money EVM funding.",
                "Receive Funds", true
            )
        case .proverInactive:
            return (
                "Prover Inactive", "attention", .receivePrivate,
                "Local ZK prover is not active yet",
                "You can sync, receive, and export backups, but private sends and bridge claims need the local prover.",
                "Receive Funds", true
            )
        case .ready:
            return (
                "Ready", "ready", .sendPrivate,
                "Account funded and ready for private transfers",
                "Send confidential notes over Tor with Touch ID review, manage permissions, or inspect zk.money links.",
                "Send Private Transfer", true
            )
        }
    }

    private static func buildNodes(_ s: AztecActionGraphInput, offlineMsg: String) -> [AztecActionNode] {
        let packBlocker = s.packBusy
            ? "Wait for the Aztec proving runtime download to finish."
            : (s.packStaged
                ? "Install the SHA-256-verified Aztec runtime pack over Tor first."
                : "Optional Aztec proving runtime pack is not staged in this build yet.")
        let accountBlocker = s.hasWallet
            ? "Unlock your local Aztec account with Touch ID."
            : "Create or restore a local Aztec account first."
        let needsReconcile = s.needsReconcile || s.claimingBridgeCount > 0

        func node(
            _ id: AztecActionID,
            surface: String = "aztec",
            _ title: String,
            readyState: AztecActionState = .needsHumanApproval,
            agentCanDrive: Bool = false,
            blockers: [String] = [],
            readyHint: String
        ) -> AztecActionNode {
            AztecActionNode(
                id: id,
                surface: surface,
                title: title,
                state: blockers.isEmpty ? readyState : .blocked,
                agentCanDrive: agentCanDrive,
                blockers: blockers,
                unblockHint: blockers.first ?? readyHint
            )
        }

        func openAccountBlockers(_ extra: (inout [String]) -> Void = { _ in }) -> [String] {
            if !s.hasLocalHelperBinary { return [packBlocker] }
            if !s.accountOpen { return [accountBlocker] }
            var b: [String] = []
            extra(&b)
            return b
        }

        var list: [AztecActionNode] = [
            node(
                .zkMoneyInspectLink, surface: "zkmoney", "Inspect zk.money link or paylink",
                readyState: .available, agentCanDrive: true,
                readyHint: "Works offline locally in memory without storing bearer secrets."
            ),
            node(
                .zkMoneyCreateRequest, surface: "zkmoney", "Create zk.money payment request QR",
                readyState: .available,
                readyHint: "Works offline; Mainnet links omit non-Mainnet L2 addresses automatically."
            ),
            node(
                .zkMoneyLookupHandle, surface: "zkmoney", "Look up yourname.zk.money handle",
                readyState: .available, blockers: s.online ? [] : [offlineMsg],
                readyHint: "Checks Ethereum NameRegistry over Tor."
            ),
            node(
                .zkMoneyVerifyOxide, surface: "zkmoney", "Verify Oxide AWS Nitro Enclave PCR0",
                readyState: .available, blockers: s.online ? [] : [offlineMsg],
                readyHint: "Verifies TeeRegistry.PCR0_HASH() and portal capacity over Tor."
            ),
            node(
                .zkMoneyFundFromEvm, surface: "zkmoney", "Quote & fund private DAI via Cloak EVM Wallet",
                readyState: .available, agentCanDrive: true,
                readyHint: "Quotes DAI/USDC/USDT (< $2,500 guidance) and jumps to Cloak EVM Wallet."
            ),
            node(
                .zkMoneyRevolutHandoff, surface: "zkmoney",
                "Revolut zkTLS -> Private Aztec mobile handoff (dev preview)",
                readyState: AztecZkTlsPrivacyGuard.isPreviewStubEnabled
                    ? (s.network == .testnet && !s.online ? .blocked : .needsHumanApproval)
                    : .blocked,
                blockers: AztecZkTlsPrivacyGuard.isPreviewStubEnabled
                    ? (s.network == .testnet && !s.online ? [offlineMsg] : [])
                    : ["Revolut zkTLS handoff stays dev-gated until audited trust anchors and L1/L2 settlement are pinned."],
                readyHint: "Dev preview: creates a minimal-info QR for Regents Mobile; desktop cryptographically verifies "
                    + "configured Nitro/notary/DKIM trust anchors before Touch ID approval."
            ),
        ]

        var installBlockers: [String] = []
        if s.hasLocalHelperBinary { installBlockers.append("Already installed.") }
        else if !s.packStaged { installBlockers.append("Runtime pack is not staged in this build's manifest yet.") }
        else if !s.online { installBlockers.append(offlineMsg) }
        else if s.packBusy { installBlockers.append("Download already in progress.") }
        list.append(node(
            .installRuntimePack, "Install Aztec proving runtime pack",
            blockers: installBlockers,
            readyHint: "Click Install over Tor in Local Proving Runtime."
        ))

        list.append(node(
            .createAccount, "Create local Aztec account",
            blockers: accountEntryBlockers(s, packBlocker: packBlocker, forCreate: true),
            readyHint: "Click Create Aztec Account and approve Touch ID."
        ))
        list.append(node(
            .unlockAccount, "Unlock local Aztec account",
            blockers: accountEntryBlockers(s, packBlocker: packBlocker, forCreate: false),
            readyHint: "Click Unlock Aztec Account and approve Touch ID."
        ))

        var recBlockers = openAccountBlockers()
        if !s.online { recBlockers.append(offlineMsg) }
        if s.busy || s.proving { recBlockers.append("Wait for the current wallet operation to finish.") }
        list.append(node(
            .reconcileAccount, needsReconcile ? "Reconcile account state" : "Sync account balances",
            readyState: .available, blockers: recBlockers,
            readyHint: "Click Sync / Reconcile to verify on-chain state over Tor."
        ))

        list.append(node(
            .receivePrivate, "Receive private payment link",
            readyState: .available,
            blockers: openAccountBlockers { b in
                if needsReconcile { b.append("Finish reconciliation first before generating single-use payment links.") }
            },
            readyHint: "Open Receive to share your Aztec address or single-use URI."
        ))

        list.append(node(
            .bridgeDeposit, "Bridge tokens from Ethereum",
            blockers: openAccountBlockers { b in
                if needsReconcile { b.append("Reconcile pending operations first.") }
                if s.p256LocalKeyMissing { b.append("Hardware P-256 signing key is missing on this Mac.") }
                if !s.hasVerifiedBridgeTokens {
                    b.append("No audited Sepolia bridge portals are pinned yet; switch to Local Sandbox for local bridge testing.")
                }
            },
            readyHint: "Open Bridge to prepare an L1 → Aztec deposit."
        ))

        list.append(node(
            .claimBridgeNotes, "Claim pending L1 → L2 bridge notes",
            blockers: openAccountBlockers { b in
                if s.pendingClaimCount == 0 {
                    b.append("No pending L1 → L2 bridge deposits to claim.")
                } else {
                    if !s.proverActive { b.append("Activate the local Aztec ZK prover runtime to claim private notes.") }
                    if needsReconcile { b.append("Reconcile in-progress claims first.") }
                    if s.p256LocalKeyMissing { b.append("Hardware P-256 signing key is missing on this Mac.") }
                }
            },
            readyHint: "Click Claim on a pending deposit in Assets."
        ))

        list.append(node(
            .sendPrivate, "Send confidential Aztec transfer",
            blockers: openAccountBlockers { b in
                if !s.online { b.append(offlineMsg) }
                if needsReconcile { b.append("Reconcile pending transactions before sending.") }
                if s.p256LocalKeyMissing { b.append("Hardware P-256 signing key is missing on this Mac (read-only).") }
                if s.fundedTokenCount == 0 {
                    b.append("Account has 0 spendable private balance; receive or bridge funds first.")
                }
                if !s.proverActive { b.append("Local Aztec ZK prover runtime is inactive.") }
            },
            readyHint: "Open Send, review Who can see this?, and approve with Touch ID."
        ))

        list.append(node(
            .exportBackup, "Export encrypted .cloakaztec backup",
            blockers: openAccountBlockers(),
            readyHint: "Open Export Encrypted Backup in Assets with a 12+ character passphrase."
        ))

        return list
    }

    private static func accountEntryBlockers(
        _ s: AztecActionGraphInput,
        packBlocker: String,
        forCreate: Bool
    ) -> [String] {
        var blockers: [String] = []
        if !s.hasLocalHelperBinary { blockers.append(packBlocker) }
        if s.accountOpen {
            blockers.append("Account is already unlocked.")
        } else if forCreate && s.hasWallet {
            blockers.append("An Aztec account already exists on \(s.network.rawValue); unlock it instead.")
        } else if !forCreate && !s.hasWallet {
            blockers.append("No Aztec account exists on \(s.network.rawValue) yet; create or restore one first.")
        }
        return blockers
    }

    /// Structured, privacy-preserving JSON payload for local read-only agent MCP (`cloak_aztec_status`).
    /// Never exposes decrypted private balances, private keys, or raw bearer paylink secrets.
    public func toAgentJSON(
        input: AztecActionGraphInput,
        inspectUrl: String? = nil,
        fundingAsset: String? = nil,
        fundingAmountDecimal: String? = nil
    ) -> [String: Any] {
        var out: [String: Any] = [
            "readOnly": true,
            "canSign": false,
            "network": input.network.rawValue,
            "mainnetLocked": !input.mainnetEnabled,
            "online": input.online,
            "offlineSessionEnforced": input.offlineSessionEnforced,
            "phase": phase.rawValue,
            "phaseTitle": phaseTitle,
            "recommendedNextStep": [
                "actionId": recommendedActionId.rawValue,
                "title": recommendedTitle,
                "summary": recommendedSummary,
                "cta": recommendedCTA,
                "requiresHumanInCloak": requiresHumanInCloak,
            ],
            "counts": [
                "fundedTokenCount": input.fundedTokenCount,
                "pendingBridgeClaimCount": input.pendingClaimCount,
                "claimingBridgeCount": input.claimingBridgeCount,
                "activeAuthWitCount": input.activeAuthWitCount,
                "recentTxCount": input.recentTxCount,
                "pendingHandoffCount": input.pendingHandoffCount,
            ],
            "revolutZkTls": [
                "capability": "aztec-zktls",
                "enabled": AztecZkTlsPrivacyGuard.isPreviewStubEnabled
                    && (input.network == .sandbox || input.online),
                "isPreviewStub": true,
                "cryptographicVerifier": AztecZkTlsPrivacyGuard.isCryptographicVerifierEnabled,
                "wireNetwork": AztecZkTlsPrivacyGuard.wireNetwork(for: input.network),
                "isPreviewNetwork": input.network != .mainnet,
                "supportedCurrencies": AztecFiatCurrency.allCases.map(\.rawValue),
                "supportedAssets": AztecTargetAsset.allCases.map(\.rawValue),
                "allowedSchemes": AztecZkTlsScheme.allCases.map(\.rawValue),
                "pendingHandoffCount": input.pendingHandoffCount,
                "qrScheme": "regentsmobile://aztec-handoff",
            ],
            "zkMoney": [
                "ensDomain": ZkMoneyProfile.ensDomain,
                "rollupVersion": ZkMoneyProfile.rollupVersion,
                "earlyLaunchCapUSD": ZkMoneyProfile.earlyLaunchCapUSD,
                "publicTxLimitUSD": ZkMoneyProfile.publicTxLimitUSD,
                "daiPortalAddress": ZkMoneyProfile.daiPortalAddress,
                "teeRegistry": ZkMoneyProfile.teeRegistry,
                "expectedPCR0Hex": ZkMoneyProfile.expectedPCR0Hex,
                "oxideVerifiedThisSession": input.oxideVerified,
            ],
            "actionGraph": nodes.map { node in
                [
                    "id": node.id.rawValue,
                    "surface": node.surface,
                    "title": node.title,
                    "state": node.state.rawValue,
                    "agentCanDrive": node.agentCanDrive,
                    "blockers": node.blockers,
                    "unblockHint": node.unblockHint,
                ] as [String: Any]
            },
        ]
        if let rawURL = inspectUrl?.trimmingCharacters(in: .whitespacesAndNewlines), !rawURL.isEmpty {
            if let inspected = ZkMoneyLinkCodec.inspect(urlString: rawURL) {
                switch inspected {
                case .request(let req):
                    let compat = ZkMoneyLinkCodec.isTargetNetworkCompatible(
                        requestNetworkId: req.networkId,
                        activeNetwork: input.network,
                        mainnetEnabled: input.mainnetEnabled
                    )
                    out["inspectedLink"] = [
                        "kind": "request",
                        "valid": true,
                        "format": req.format,
                        "requesterHandle": "\(req.requesterTag).\(ZkMoneyProfile.ensDomain)",
                        "tokenSymbol": req.tokenSymbol ?? "DAI",
                        "tokenDecimals": req.tokenDecimals,
                        "amountFormatted": AztecAmountFormatter.format(
                            atomic: req.amountAtomic,
                            decimals: req.tokenDecimals,
                            symbol: req.tokenSymbol ?? "DAI"
                        ),
                        "networkId": req.networkId,
                        "compatibleWithActiveWallet": compat,
                        "note": req.sanitizedNote ?? "",
                    ] as [String: Any]
                case .paylink(let pl):
                    out["inspectedLink"] = [
                        "kind": "paylink",
                        "valid": true,
                        "paylinkType": pl.paylinkType,
                        "chainId": pl.chainId,
                        "rollupVersion": pl.rollupVersion,
                        "rollupMatchesV6": pl.rollupMatchesV6,
                        "rawSecretExposed": false,
                    ] as [String: Any]
                }
            } else {
                out["inspectedLink"] = [
                    "valid": false,
                    "error": "Not a valid wallet.zk.money/request# or /paylink# URL.",
                ] as [String: Any]
            }
        }
        if let rawAmt = fundingAmountDecimal?.trimmingCharacters(in: .whitespacesAndNewlines), !rawAmt.isEmpty {
            let asset = ZkMoneyFundingAsset(rawValue: (fundingAsset ?? "DAI").uppercased()) ?? .dai
            if let quote = ZkMoneyFundingQuote.evaluate(asset: asset, amountDecimal: rawAmt) {
                out["fundingQuote"] = [
                    "valid": true,
                    "asset": quote.asset.rawValue,
                    "amountAtomic": quote.amountAtomic,
                    "withinEarlyLaunchCap": quote.withinEarlyLaunchCap,
                    "withinPolicyLimit": quote.withinPolicyLimit,
                    "swapsToDai": quote.asset.swapsToDai,
                    "disclosure": quote.disclosure,
                ] as [String: Any]
            } else {
                out["fundingQuote"] = [
                    "valid": false,
                    "error": "Enter a positive decimal amount for \(asset.rawValue).",
                ] as [String: Any]
            }
        }
        return out
    }
}

/// Pure inline blocker checklists explaining why modal sheet CTAs are disabled.
public enum AztecSheetBlockers {
    public static func send(
        online: Bool,
        hasInspected: Bool,
        inspectedValid: Bool,
        inspectedKind: String?,
        expired: Bool,
        networkMismatch: Bool,
        requiresPublicHandshake: Bool,
        allowPublicHandshake: Bool,
        feeRail: String,
        allowPublicFeeJuice: Bool,
        needsBareAmount: Bool,
        bareAmountValid: Bool,
        maxFeeValid: Bool
    ) -> [String] {
        var reasons: [String] = []
        if !online { reasons.append("Switch out of Local only / Offline Session to send over Tor.") }
        if !hasInspected {
            reasons.append("Paste a recipient and click Continue to inspect it first.")
            return reasons
        }
        if !inspectedValid { reasons.append("The pasted payment link or address is invalid.") }
        if inspectedKind == "zkmoney_bearer_claim_link" {
            reasons.append("Bearer paylinks are claimed rather than paid via Send.")
        }
        if expired { reasons.append("This payment request has expired; ask the recipient for a fresh link.") }
        if networkMismatch { reasons.append("Target network does not match your active Aztec wallet network.") }
        if requiresPublicHandshake && !allowPublicHandshake {
            reasons.append("Enable the public first-contact handshake toggle to continue.")
        }
        if feeRail == "native_fee_juice" && !allowPublicFeeJuice {
            reasons.append("Acknowledge Native Fee Juice L2 address visibility to continue.")
        }
        if needsBareAmount && !bareAmountValid {
            reasons.append("Enter a valid positive token amount (and valid 64-hex custom token if selected).")
        }
        if !maxFeeValid { reasons.append("Enter a valid non-negative atomic max fee under Advanced fee options.") }
        return reasons
    }

    public static func bridge(
        hasVerifiedBridgeTokens: Bool,
        isDeposit: Bool,
        amountValid: Bool,
        l1RecipientValid: Bool,
        permissionlessRelayer: Bool,
        pinnedCallerValid: Bool
    ) -> [String] {
        var reasons: [String] = []
        if !hasVerifiedBridgeTokens {
            reasons.append("No audited Sepolia portals pinned yet; switch to Local Sandbox for local bridge testing.")
            return reasons
        }
        if !amountValid { reasons.append("Enter a valid positive amount.") }
        if !isDeposit {
            if !l1RecipientValid { reasons.append("Enter a valid 40-hex Ethereum recipient address (0x…).") }
            if !permissionlessRelayer && !pinnedCallerValid {
                reasons.append("Enter a valid 40-hex pinned L1 caller address or re-enable permissionless relayer.")
            }
        }
        return reasons
    }

    public static func exportBackup(passphrase: String, confirm: String, minLength: Int = 12) -> [String] {
        var reasons: [String] = []
        if passphrase.count < minLength {
            reasons.append("Passphrase needs at least \(minLength) characters (\(passphrase.count)/\(minLength)).")
        } else if passphrase != confirm {
            reasons.append("Confirmation passphrase must match.")
        }
        return reasons
    }

    public static func restoreBackup(
        envelope: String,
        passphrase: String,
        minLength: Int = 12,
        maxEnvelopeBytes: Int = 65_536
    ) -> [String] {
        var reasons: [String] = []
        let cleaned = envelope.components(separatedBy: .whitespacesAndNewlines).joined()
        if cleaned.isEmpty {
            reasons.append("Paste an encrypted .cloakaztec base64 envelope.")
        } else if cleaned.utf8.count > maxEnvelopeBytes {
            reasons.append("Backup envelope exceeds the 64 KiB limit.")
        }
        if passphrase.count < minLength {
            reasons.append("Enter the backup passphrase (\(minLength)+ characters).")
        }
        return reasons
    }
}

/// Pure UI display helpers for locale-safe grouping, pluralization, expiry, and prover names.
public enum AztecDisplayFormatter {
    public static func pluralized(_ count: Int, singular: String, plural: String) -> String {
        let grouped = count.formatted()
        return count == 1 ? "\(grouped) \(singular)" : "\(grouped) \(plural)"
    }

    public static func formatGroupedDecimal(_ formatted: String) -> String {
        let parts = formatted.split(separator: " ", maxSplits: 1, omittingEmptySubsequences: false)
        guard let numericPart = parts.first else { return formatted }
        let decParts = numericPart.split(separator: ".", maxSplits: 1, omittingEmptySubsequences: false)
        guard let whole = decParts.first, !whole.isEmpty, whole.allSatisfy({ $0.isASCII && $0.isNumber }) else {
            return formatted
        }
        var groupedWhole = ""
        let chars = Array(whole)
        for (idx, ch) in chars.enumerated() {
            if idx > 0 && (chars.count - idx) % 3 == 0 { groupedWhole.append(",") }
            groupedWhole.append(ch)
        }
        let number = decParts.count == 2 ? "\(groupedWhole).\(decParts[1])" : groupedWhole
        return parts.count == 2 ? "\(number) \(parts[1])" : number
    }

    public static func formatGrantExpiry(
        _ expiresAtUnix: Int64,
        nowUnix: Int64 = Int64(Date().timeIntervalSince1970)
    ) -> (text: String, isExpired: Bool) {
        guard expiresAtUnix > 0 else { return ("No expiry set", false) }
        let formatted = Date(timeIntervalSince1970: TimeInterval(expiresAtUnix))
            .formatted(date: .abbreviated, time: .shortened)
        if expiresAtUnix <= nowUnix {
            return ("Expired \(formatted)", true)
        }
        return ("Expires \(formatted)", false)
    }

    public static func humanProverEngine(_ raw: String?) -> String {
        let normalized = (raw ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        switch normalized {
        case "", "bb", "native_bb": return "Local ZK prover"
        case "simulated", "mock": return "Simulated prover"
        default: return raw ?? "Local ZK prover"
        }
    }
}
