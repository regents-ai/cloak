import CloakChat
import CloakControl
import CloakDoor
import CloakSupervisor
import SwiftUI

/// Interactive Table of Contents & Quickstart Gallery embedded in the Welcome Tour ("Beginner Mode").
/// Covers Local Models, Private Cloud AI, Nanocode Harness Chat, Connecting Local Agent Harnesses,
/// P2P Serving, P2P Work, and SkyCloak with live status and 1-click launch actions.
struct BeginnerModeGallery: View {
    enum Chapter: Int, CaseIterable, Identifiable {
        case localModels, privateCloud, nanocode, connectAgents, p2pServing, p2pWork, skycloak

        var id: Int { rawValue }

        struct Meta {
            let title: String
            let subtitle: String
            let symbol: String
            let tint: Color
            let summary: String
            let steps: [(String, String)]
        }

        var meta: Meta {
            switch self {
            case .localModels:
                Meta(
                    title: "Local Models",
                    subtitle: "Download & run private AI at $0",
                    symbol: "laptopcomputer",
                    tint: .green,
                    summary: "Run open-weight AI models directly on Apple Silicon at $0 with no internet or account required.",
                    steps: [
                        ("Choose a model matched to this Mac",
                         "Cloak recommends a size that fits your memory and checks file hashes before loading weights."),
                        ("Download once, run anywhere offline",
                         "Weights stay on disk and unload automatically when idle so your Mac stays fast."),
                        ("Reuse for Chat, Voice, Library & Agents",
                         "Your local model powers Chat, offline folder RAG, Voice Notes, and `cloak-local` subagents."),
                    ]
                )
            case .privateCloud:
                Meta(
                    title: "Private Cloud AI",
                    subtitle: "Cloud Waterfall, Tor & Privacy Mask",
                    symbol: "cloud.fill",
                    tint: .accentColor,
                    summary: "Route to Boundless, NEAR AI TEE, Venice, or Anon Inference over Tor with local secret blocking.",
                    steps: [
                        ("Drag providers into your Cloud Waterfall",
                         "Put preferred providers in Tier 1 (Fill first or Round-robin), backups in Tier 2, plus Local AI ($0) fallback."),
                        ("Keep Over Tor & Private Data Mask enabled",
                         "Cloak blocks API keys and masks sensitive details locally before any cloud prompt leaves this Mac."),
                        ("Control it from the Mac menu bar",
                         "Flip Cloud serving on/off, switch top-3 providers, and set spend caps right from the top bar."),
                    ]
                )
            case .nanocode:
                Meta(
                    title: "Nanocode Chat",
                    subtitle: "Built-in sandboxed coding harness",
                    symbol: "hammer.fill",
                    tint: .purple,
                    summary: "Cloak’s built-in Nanocode harness reads files and stages diffs in an isolated worker before writing to disk.",
                    steps: [
                        ("Pick one folder or try the sample project",
                         "Nanocode only sees the exact folder you choose — never the rest of your home directory."),
                        ("Run on Local AI ($0) or Boundless",
                         "Use your installed local model completely offline or grant a capped 1-hour Boundless session."),
                        ("Inspect every edit before applying",
                         "Review the exact line-by-line diff in Chat and approve or reject each file change explicitly."),
                    ]
                )
            case .connectAgents:
                Meta(
                    title: "Connect Agents",
                    subtitle: "Claude Code, Codex, Pi & more",
                    symbol: "cable.connector",
                    tint: .orange,
                    summary: "Connect Claude Code, Codex / Astra, Pi, Antigravity, T3 Desktop, Cursor, or OpenCode in 1 click.",
                    steps: [
                        ("Click Connect to Cloak",
                         "Cloak backs up each tool’s config first, writes a localhost endpoint, and restores cleanly on Disconnect."),
                        ("Set up 1-Click Subagent Delegation",
                         "Configure Codex (~/.codex/config.toml), Claude Code, and Pi to delegate subtasks to cloak-local ($0)."),
                        ("Verify secrets & watch live receipts",
                         "Run the synthetic secret check and monitor every request, masked field, and USD spend in Live Activity."),
                    ]
                )
            case .p2pServing:
                Meta(
                    title: "P2P Serving",
                    subtitle: "Earn from idle Apple Silicon",
                    symbol: "bolt.horizontal.circle.fill",
                    tint: .teal,
                    summary: "Share spare Apple Silicon GPU capacity privately across decentralized networks with hardware guardrails.",
                    steps: [
                        ("Pick a serving network",
                         "Start with Darkbloom (idle Apple Silicon), Malibu (MLX pool host), Antseed Colony, or Gray.ai."),
                        ("Set battery, thermal & quiet-hours rules",
                         "Cloak pauses serving automatically on battery, high thermals, or while your Mac is actively in use."),
                        ("Monitor live load and payouts",
                         "Watch live serving status from the menu bar icon and pause everything in one click anytime."),
                    ]
                )
            case .p2pWork:
                Meta(
                    title: "P2P Work",
                    subtitle: "Bounties, tasks & science",
                    symbol: "briefcase.fill",
                    tint: .indigo,
                    summary: "Discover verifiable agent bounties, GPU escrow, benchmark challenges, and open science behind approvals.",
                    steps: [
                        ("Browse bounties & tasks",
                         "Explore USDC tasks on Taskmarket & Visa, paid agent work on POIDH, benchmarks on Yukon, and Bio rooms."),
                        ("Approve every write & spend explicitly",
                         "Pending proposals land in Agent Home with exact policy previews and Touch ID confirmation."),
                        ("Use shielded wallets & local receipts",
                         "Keep work funds separated in Private Funds Wallet and review clean local receipts anytime."),
                    ]
                )
            case .skycloak:
                Meta(
                    title: "SkyCloak",
                    subtitle: "Guided desktop automation",
                    symbol: "macwindow.badge.plus",
                    tint: .cyan,
                    summary: "SkyCloak is Cloak’s upcoming guided computer-use controller, arriving in v0.12.0 with live supervision.",
                    steps: [
                        ("Supervised computer-use with hard stops (v0.12.0)",
                         "SkyCloak plans screen actions step-by-step, asks before sensitive clicks or inputs, and halts on demand."),
                        ("Available today: iPhone & Web Companion",
                         "Pair your iPhone or browser now to chat with your Mac’s local models and approve requests remotely."),
                        ("Available today: Agent Home & Context MCP",
                         "Approve tool permissions, folder grants, and proposals from one unified inbox before SkyCloak lands."),
                    ]
                )
            }
        }
    }

    let chat: Chat
    let detectedTools: [DetectedCodingTool]
    let onBackToWelcome: () -> Void
    let onDismiss: () -> Void
    let showConnectedApps: () -> Void
    let showPhonePairing: () -> Void
    let openNanocodeWorkspace: () -> Void
    let showAgentQuickstart: () -> Void

    @State private var selected: Chapter = .localModels
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    private var hasInstalledLocalModel: Bool {
        chat.downloads.contains { !$0.rewords && $0.state == .installed }
    }

    private func liveBadge(for chapter: Chapter) -> (String, Tone) {
        switch chapter {
        case .localModels:
            let rec = chat.recommendedLocalDownload
            if !rec.fits { return ("Cloud fallback", .attention) }
            return hasInstalledLocalModel ? ("Ready offline", .ready) : ("Recommended: \(rec.model.label)", .working)
        case .privateCloud:
            if chat.settings.effectiveSecurityProfile == .localOnly { return ("Local only", .off) }
            let tiers = chat.settings.cloudWaterfallTiers.count
            let routes = chat.settings.cloudWaterfallRoutes.count
            return ("\(routes) providers · \(tiers) \(tiers == 1 ? "tier" : "tiers")", .ready)
        case .nanocode:
            return ("Built-in · Sandboxed", .ready)
        case .connectAgents:
            let count = detectedTools.count
            return count == 0 ? ("127.0.0.1:\(chat.settings.doorPort)", .ready) : ("\(count) detected on this Mac", .ready)
        case .p2pServing:
            return ("Earn while idle", .ready)
        case .p2pWork:
            return ("12 Work Integrations", .ready)
        case .skycloak:
            return ("Coming in v0.12.0 · Preview", .working)
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(alignment: .top, spacing: 12) {
                VStack(alignment: .leading, spacing: 3) {
                    HStack(spacing: 6) {
                        Text("BEGINNER MODE").font(.caption2.weight(.semibold)).foregroundStyle(Color.accentColor)
                        StatusPill("Quickstart Gallery", .ready)
                    }
                    Text("Explore Cloak at Your Own Pace").font(.title3.weight(.semibold))
                    Text("Pick any area below for a 3-step quickstart and direct launch controls.")
                        .font(.caption).foregroundStyle(.secondary)
                }
                Spacer(minLength: 8)
                Button("Exit Beginner Mode", action: onDismiss)
                    .buttonStyle(.bordered)
                    .controlSize(.regular)
                    .accessibilityIdentifier("cloak.beginner.exit")
            }
            .padding(.horizontal, 20).padding(.top, 16).padding(.bottom, 12)
            Divider()
            ViewThatFits(in: .horizontal) {
                HStack(alignment: .top, spacing: 0) {
                    tocSidebar.frame(width: 224)
                    Divider()
                    detailPane.frame(maxWidth: .infinity, maxHeight: .infinity)
                }
                VStack(spacing: 0) {
                    compactStrip
                    Divider()
                    detailPane.frame(maxWidth: .infinity, maxHeight: .infinity)
                }
            }
            .frame(minHeight: 380, maxHeight: 460)
            Divider()
            HStack(spacing: 8) {
                Button("Back to Welcome", action: onBackToWelcome)
                Spacer()
                Text("\(selected.rawValue + 1) of \(Chapter.allCases.count)")
                    .font(.caption.monospacedDigit()).foregroundStyle(.secondary)
                Button {
                    if let prev = Chapter(rawValue: selected.rawValue - 1) { selected = prev }
                } label: { Image(systemName: "chevron.left") }
                    .disabled(selected.rawValue == 0)
                    .accessibilityLabel("Previous topic")
                Button {
                    if let next = Chapter(rawValue: selected.rawValue + 1) { selected = next }
                } label: { Image(systemName: "chevron.right") }
                    .disabled(selected.rawValue >= Chapter.allCases.count - 1)
                    .accessibilityLabel("Next topic")
            }
            .padding(.horizontal, 20).padding(.vertical, 12)
        }
        .animation(reduceMotion ? nil : .easeOut(duration: 0.14), value: selected)
    }

    private var tocSidebar: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 4) {
                Text("TABLE OF CONTENTS")
                    .font(.caption2.weight(.semibold)).foregroundStyle(.secondary)
                    .padding(.horizontal, 8).padding(.bottom, 4)
                ForEach(Chapter.allCases) { chapter in
                    let meta = chapter.meta
                    let isSelected = selected == chapter
                    Button { selected = chapter } label: {
                        HStack(spacing: 9) {
                            Image(systemName: meta.symbol)
                                .font(.system(size: 12, weight: .semibold))
                                .foregroundStyle(isSelected ? Color.white : meta.tint)
                                .frame(width: 24, height: 24)
                                .background(
                                    isSelected ? meta.tint : meta.tint.opacity(0.14),
                                    in: RoundedRectangle(cornerRadius: 6, style: .continuous)
                                )
                            VStack(alignment: .leading, spacing: 1) {
                                Text(meta.title).font(.callout.weight(isSelected ? .semibold : .medium))
                                    .foregroundStyle(.primary).lineLimit(1)
                                Text(meta.subtitle).font(.caption2).foregroundStyle(.secondary).lineLimit(1)
                            }
                            Spacer(minLength: 0)
                        }
                        .padding(.horizontal, 8).padding(.vertical, 7)
                        .background(
                            isSelected ? Color.accentColor.opacity(0.12) : Color.clear,
                            in: RoundedRectangle(cornerRadius: 8, style: .continuous)
                        )
                        .contentShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
                    }
                    .buttonStyle(.plain)
                    .accessibilityIdentifier("cloak.beginner.\(chapter.rawValue)")
                }
            }
            .padding(12)
        }
    }

    private var compactStrip: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 6) {
                ForEach(Chapter.allCases) { chapter in
                    let meta = chapter.meta
                    let isSelected = selected == chapter
                    Button { selected = chapter } label: {
                        Label(meta.title, systemImage: meta.symbol)
                            .font(.caption.weight(isSelected ? .semibold : .medium))
                            .padding(.horizontal, 9).padding(.vertical, 5)
                            .background(
                                isSelected ? meta.tint.opacity(0.18) : Color.primary.opacity(0.05),
                                in: Capsule()
                            )
                            .foregroundStyle(isSelected ? meta.tint : Color.primary)
                    }
                    .buttonStyle(.plain)
                }
            }
            .padding(.horizontal, 16).padding(.vertical, 8)
        }
    }

    private var detailPane: some View {
        let meta = selected.meta
        let badge = liveBadge(for: selected)
        return ScrollView {
            VStack(alignment: .leading, spacing: 14) {
                HStack(alignment: .top, spacing: 12) {
                    Image(systemName: meta.symbol)
                        .font(.title3.weight(.semibold)).foregroundStyle(meta.tint)
                        .frame(width: 38, height: 38)
                        .background(meta.tint.opacity(0.14), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                    VStack(alignment: .leading, spacing: 4) {
                        HStack(spacing: 8) {
                            Text(meta.title).font(.headline)
                            StatusPill(badge.0, badge.1)
                        }
                        Text(meta.summary).font(.callout).foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                chapterExtraWidget(for: selected)
                VStack(alignment: .leading, spacing: 8) {
                    Text("QUICKSTART").font(.caption2.weight(.semibold)).foregroundStyle(.secondary)
                    ForEach(Array(meta.steps.enumerated()), id: \.offset) { idx, item in
                        HStack(alignment: .top, spacing: 10) {
                            Text("\(idx + 1)")
                                .font(.caption2.weight(.bold).monospacedDigit()).foregroundStyle(meta.tint)
                                .frame(width: 20, height: 20)
                                .background(meta.tint.opacity(0.14), in: Circle())
                            VStack(alignment: .leading, spacing: 2) {
                                Text(item.0).font(.callout.weight(.semibold)).fixedSize(horizontal: false, vertical: true)
                                Text(item.1).font(.caption).foregroundStyle(.secondary)
                                    .fixedSize(horizontal: false, vertical: true)
                            }
                            Spacer(minLength: 0)
                        }
                        .padding(10)
                        .background(Color.primary.opacity(0.035), in: RoundedRectangle(cornerRadius: 9, style: .continuous))
                    }
                }
                TMFlowLayout(spacing: 8) { chapterActions(for: selected) }
                    .padding(.top, 2)
            }
            .padding(20)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
    }

    @ViewBuilder
    private func chapterExtraWidget(for chapter: Chapter) -> some View {
        switch chapter {
        case .privateCloud:
            let binding = Binding<SecurityProfile>(
                get: { chat.settings.securityProfile },
                set: { chat.settings.securityProfile = $0 }
            )
            VStack(alignment: .leading, spacing: 6) {
                Text("Allowed connections").font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                Picker("Allowed connections", selection: binding) {
                    ForEach(SecurityProfile.allCases) { Text($0.title).tag($0) }
                }
                .pickerStyle(.segmented).labelsHidden()
                Text(chat.settings.securityProfile.summary).font(.caption).foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .padding(10)
            .background(Color.primary.opacity(0.035), in: RoundedRectangle(cornerRadius: 9, style: .continuous))
        case .connectAgents:
            let names = detectedTools.map(\.name).filter { !$0.isEmpty }
            if !names.isEmpty {
                Text("Detected on this Mac: \(names.prefix(5).joined(separator: " · "))")
                    .font(.caption.weight(.medium)).foregroundStyle(.secondary)
                    .padding(.horizontal, 10).padding(.vertical, 6)
                    .background(Color.orange.opacity(0.10), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
            }
        default:
            EmptyView()
        }
    }

    private func dismissThen(_ action: @escaping () -> Void) -> () -> Void {
        {
            onDismiss()
            action()
        }
    }

    @ViewBuilder
    private func chapterActions(for chapter: Chapter) -> some View {
        switch chapter {
        case .localModels:
            let rec = chat.recommendedLocalDownload
            if rec.fits && !hasInstalledLocalModel && !rec.isUnderWay
                && chat.settings.effectiveSecurityProfile.allowsDirectModelDownloads
            {
                Button(
                    "Download \(rec.model.label)",
                    action: dismissThen {
                        rec.start()
                        AppDelegate.current?.openLocalModels()
                    }
                ).buttonStyle(.cloakProminent)
            } else {
                Button("Open Local Models", action: dismissThen { AppDelegate.current?.openLocalModels() })
                    .buttonStyle(.cloakProminent)
            }
            Button("Start Local Chat", action: dismissThen { chat.selectMode(.llama) })
        case .privateCloud:
            Button("Open Cloud AI & Providers", action: dismissThen { AppDelegate.current?.showCloudAndFunds() })
                .buttonStyle(.cloakProminent)
            Button("Configure Cloud Waterfall", action: dismissThen(showConnectedApps))
        case .nanocode:
            Button("Open Nanocode Workspace", action: openNanocodeWorkspace).buttonStyle(.cloakProminent)
            Button("Open Local Models", action: dismissThen { AppDelegate.current?.openLocalModels() })
        case .connectAgents:
            Button("Open Connected Apps", action: dismissThen(showConnectedApps)).buttonStyle(.cloakProminent)
            Button("Guided Agent Quickstart", action: showAgentQuickstart)
        case .p2pServing:
            Button("Open Darkbloom Serving", action: dismissThen { AppDelegate.current?.showLocalWork(tab: .darkbloom) })
                .buttonStyle(.cloakProminent)
            Button("Malibu Host", action: dismissThen { AppDelegate.current?.showLocalWork(tab: .malibu) })
            Button("Antseed", action: dismissThen { AppDelegate.current?.showLocalWork(tab: .antseed) })
        case .p2pWork:
            Button("Open Work Overview", action: dismissThen { AppDelegate.current?.showLocalWork(tab: .overview) })
                .buttonStyle(.cloakProminent)
            Button("Taskmarket", action: dismissThen { AppDelegate.current?.showLocalWork(tab: .taskmarket) })
            Button("Yukon", action: dismissThen { AppDelegate.current?.showLocalWork(tab: .yukon) })
        case .skycloak:
            Button("Pair iPhone & Web", action: dismissThen(showPhonePairing)).buttonStyle(.cloakProminent)
            Button("Open Agent Home", action: dismissThen {
                guard let app = AppDelegate.current else { return }
                app.mainSelection.connectedAppsTab = .agentHome
                app.showMain(sphere: .connectedApps)
            })
        }
    }
}
