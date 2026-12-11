import AppKit
import CloakChat
import SwiftUI

enum NearGatewayTab: String, CaseIterable, Identifiable {
    case chat, traces, insights
    var id: Self { self }
    var title: String { switch self { case .chat: "Chat"; case .traces: "Traces"; case .insights: "Insights" } }
}

struct NearGatewayTabBar: View {
    @Binding var selection: NearGatewayTab; let chat: Chat; let showNearSettings: () -> Void
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    private var answeredNearChats: [Conversation] { chat.conversations.filter { $0.isNear && !chat.unsaved.contains($0.id) && !NearTraceExporter.eligibleTurns(in: $0).isEmpty } }
    private var tracesBadgeCount: Int { let c = chat.nearMode.traces.exportedCount; return c > 0 ? c : answeredNearChats.count }
    private var verificationColor: Color? {
        let mode = chat.nearMode
        if let stop = mode.checkStop { return (stop.kind == .refused || stop.kind == .pin || stop.kind == .reply) ? .orange : .secondary }
        if let proof = mode.proof {
            let age = Date.now.timeIntervalSince(proof.passedAt)
            let limit = chat.settings.proofFreshness == .everyMessage ? 300.0 : Double(chat.settings.proofFreshness.rawValue)
            return age < limit ? .green : .secondary
        }
        return nil
    }
    var body: some View {
        HStack(spacing: 4) {
            ForEach(NearGatewayTab.allCases) { tab in
                NearGatewayTabItem(tab: tab, selected: selection == tab, dotColor: tab == .chat ? verificationColor : nil,
                    badgeCount: tab == .traces ? tracesBadgeCount : 0, badgeHighlighted: tab == .traces && chat.nearMode.traces.exportedCount > 0) {
                    withAnimation(reduceMotion ? nil : Motion.quick) { selection = tab }
                }
            }
            Spacer(minLength: 8)
            if chat.nearMode.hasKey == false {
                Button(action: showNearSettings) { Label("Add NEAR Key", systemImage: "key").font(.caption.weight(.medium)) }.buttonStyle(.cloakPush).controlSize(.small)
            }
        }.padding(.horizontal, 16).padding(.top, 4).background(Color(nsColor: .windowBackgroundColor)).onAppear { chat.nearMode.traces.refreshAsync() }
    }
}

private struct NearGatewayTabItem: View {
    let tab: NearGatewayTab; let selected: Bool; let dotColor: Color?; let badgeCount: Int; let badgeHighlighted: Bool; let action: () -> Void
    @State private var hovering = false
    var body: some View {
        Button(action: action) {
            VStack(spacing: 6) {
                HStack(spacing: 6) {
                    Text(tab.title).font(.callout.weight(selected ? .semibold : .regular)).foregroundStyle(selected ? .primary : .secondary)
                    if let dotColor { Circle().fill(dotColor).frame(width: 7, height: 7).accessibilityHidden(true) }
                    if badgeCount > 0 {
                        Text(badgeCount.formatted()).font(.caption2.weight(.semibold)).monospacedDigit().foregroundStyle(badgeHighlighted ? Color.accentColor : .secondary)
                            .padding(.horizontal, 6).padding(.vertical, 1).background(badgeHighlighted ? Color.accentColor.opacity(0.16) : Color.primary.opacity(0.08), in: Capsule())
                    }
                }.padding(.horizontal, 12).padding(.top, 6)
                Rectangle().fill(selected ? Color.accentColor : .clear).frame(height: 2).clipShape(Capsule())
            }
            .background(hovering && !selected ? Color.primary.opacity(0.04) : .clear, in: RoundedRectangle(cornerRadius: 6, style: .continuous)).contentShape(Rectangle())
        }.buttonStyle(.plain).onHover { hovering = $0 }.accessibilityAddTraits(selected ? .isSelected : [])
    }
}

struct NearGatewayTracesView: View {
    @Bindable var chat: Chat; let showNearSettings: () -> Void; let openChat: (UUID?) -> Void
    @State private var confirmingDisable = false
    @State private var displayLimit = 50
    private var traces: NearTraces { chat.nearMode.traces }
    private var nearCandidates: [Conversation] {
        chat.conversations.filter { $0.isNear && !$0.isAgent && !chat.unsaved.contains($0.id) && $0.turns.contains { $0.answer != nil } }
    }
    private var nearChats: [Conversation] {
        nearCandidates.filter { conv in
            if let est = traces.estimates[conv.id] { return est.eligibleTurns > 0 }
            return true
        }
    }
    private var notExportedChats: [Conversation] { nearChats.filter { !traces.isExported($0.id) } }
    private var pendingExportChats: [Conversation] { nearChats.filter { !traces.isExported($0.id) || traces.hasNewTurns(for: $0) } }
    private var notExportedBytes: Int { notExportedChats.reduce(0) { $0 + (traces.estimatedBytes(for: $1.id) ?? 0) } }
    private var estimatesSignature: Int {
        var hasher = Hasher()
        for conv in nearCandidates {
            hasher.combine(conv.id)
            hasher.combine(conv.turns.count)
            hasher.combine(conv.turns.last?.answer?.utf8.count ?? -1)
            hasher.combine(conv.nearModel)
        }
        return hasher.finalize()
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 18) {
                SectionGroup("Traces") {
                    HStack(alignment: .center, spacing: 12) {
                        VStack(alignment: .leading, spacing: 2) {
                            Text("Share traces").font(.callout.weight(.medium))
                            Text("Opt-in per chat · never automatic").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        }
                        Spacer(minLength: 8)
                        Toggle("Share traces", isOn: Binding(
                            get: { chat.settings.nearShareTraces },
                            set: { on in if on { traces.setEnabled(true) } else if traces.exportedCount > 0 { confirmingDisable = true } else { traces.setEnabled(false) } }
                        ))
                        .labelsHidden()
                        .toggleStyle(.switch)
                        .controlSize(.small)
                        .fixedSize()
                    }
                    MetricHairlineStrip(items: [
                        MetricStripItem("Exported", value: traces.exportedCount.formatted(), detail: traces.exportedBytes > 0 ? CloakByteFormat.string(traces.exportedBytes) : "Waiting for Gateway"),
                        MetricStripItem("Not exported", value: notExportedChats.count.formatted(), detail: notExportedBytes > 0 ? CloakByteFormat.string(notExportedBytes) : "Ready to export"),
                        MetricStripItem("Share traces", value: chat.settings.nearShareTraces ? "On" : "Off", detail: "Opt-in per chat"),
                    ])
                }
                handoffSection
                if let err = traces.errorMessage { InlineNoticeBanner(err, tone: .attention) }
                chatsSection
                Divider()
                VStack(alignment: .leading, spacing: 6) {
                    HStack(spacing: 6) {
                        Image(systemName: "checkmark.shield").foregroundStyle(.secondary).accessibilityHidden(true)
                        Text("Privacy").font(.subheadline.weight(.semibold))
                        InfoButton("Privacy", note: "NEAR AI chats stay end-to-end encrypted (\(Near.encryptionLabel)). Exported files use Letta Trajectory v1 (source \"cloak\", naming the chat's NEAR TEE model), hold only answered turns, and stay out of Time Machine and Spotlight. Trace Commons v1.0.19 also takes traces from Codex, Claude Code, OpenCode, Cline, Gemini CLI and Antigravity.")
                    }
                    Text("Cloak never uploads traces itself. \(Chat.Kind.llama.name), \(Chat.Kind.token.name), \(Chat.Kind.v.name) and \(Chat.Kind.agentName) chats are never exported.").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    Text("[Trace Commons on GitHub](https://github.com/TraceCommons/trace-commons)").font(.caption).foregroundStyle(.secondary)
                }
            }.padding(20).frame(maxWidth: 760, alignment: .leading).frame(maxWidth: .infinity, alignment: .center)
        }
        .background(Color(nsColor: .windowBackgroundColor))
        .onAppear { traces.refreshAsync() }
        .task(id: estimatesSignature) { traces.refreshEstimates(for: nearCandidates) }
        .alert("Remove Traces", isPresented: $confirmingDisable) {
            Button("Remove Traces", role: .destructive) { traces.setEnabled(false, deleteFiles: true) }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("Deletes the \(traces.exportedCount.formatted()) \(traces.exportedCount == 1 ? "copy" : "copies") in Cloak's Traces folder. Traces the NEAR AI Gateway app already sent stay with Trace Commons until you withdraw them there.")
        }
    }

    private var handoffSection: some View {
        let installed = traces.installedGatewayAppURL != nil
        return SectionGroup("Traces Folder") {
            InfoButton("Traces Folder", note: "The NEAR AI Gateway app removes secrets from each trace, shows a before and after review, and pays NEAR AI credit for uploads. Cloak itself uploads nothing.")
        } content: {
            Text("Add this folder under **Exported traces** in the NEAR AI Gateway app. You review each trace there before it uploads.").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 8) {
                    handoffLeadingButtons
                    Spacer(minLength: 8)
                    handoffGatewayButton(installed: installed)
                }
                TMFlowLayout(spacing: 8) {
                    handoffLeadingButtons
                    handoffGatewayButton(installed: installed)
                }
            }
        }
    }

    @ViewBuilder private var handoffLeadingButtons: some View {
        Button { traces.revealInFinder() } label: { Label("Show in Finder", systemImage: "folder").fixedSize() }.controlSize(.small).fixedSize()
        CopyActionButton("Copy Path", copiedTitle: "Copied", copy: { traces.copyFolderPath() })
            .controlSize(.small).fixedSize().tip("Paste with ⇧⌘G inside NEAR AI Gateway's folder picker.")
    }

    private func handoffGatewayButton(installed: Bool) -> some View {
        Button { traces.openGatewayAppOrWebsite() } label: {
            Label(installed ? "Open NEAR AI Gateway" : "Get NEAR AI Gateway", systemImage: installed ? "arrow.up.forward.app" : "arrow.up.right.square").fixedSize()
        }.buttonStyle(.cloakProminent).controlSize(.small).fixedSize()
    }

    private var chatsSection: some View {
        SectionGroup("Chats") {
            if traces.isExportingAll {
                HStack(spacing: 6) {
                    ProgressView().controlSize(.mini)
                    if let p = traces.exportProgress {
                        Text("Exporting \(p.done.formatted()) / \(p.total.formatted())…")
                            .font(.caption).foregroundStyle(.secondary).monospacedDigit()
                    } else {
                        Text("Exporting…").font(.caption).foregroundStyle(.secondary)
                    }
                }.fixedSize()
            } else if !pendingExportChats.isEmpty, chat.settings.nearShareTraces {
                Button("Export All (\(pendingExportChats.count.formatted()))") { traces.exportAll(pendingExportChats) }
                    .controlSize(.small).fixedSize()
            }
        } content: {
            if nearChats.isEmpty {
                VStack(alignment: .leading, spacing: 6) {
                    Text("No chats yet").font(.subheadline.weight(.medium))
                    Text("Start a NEAR AI chat to see its token use and export traces.").font(.callout).foregroundStyle(.secondary)
                    Button("Go to Chat") { openChat(nil) }.controlSize(.small).padding(.top, 2)
                }.padding(.vertical, 6)
            } else {
                LazyVStack(spacing: 0) {
                    Divider()
                    ForEach(nearChats.prefix(displayLimit)) { conv in
                        TraceChatRow(
                            conversation: conv,
                            turnCount: traces.eligibleTurnCount(for: conv),
                            estimatedBytes: traces.estimatedBytes(for: conv.id),
                            exported: traces.file(for: conv.id),
                            hasNewTurns: traces.hasNewTurns(for: conv),
                            busy: traces.isExportingAll,
                            onOpen: { openChat(conv.id) },
                            onExport: { traces.export(conv) },
                            onRemove: { traces.remove(conv.id) })
                        Divider()
                    }
                }
                if nearChats.count > displayLimit {
                    let remaining = nearChats.count - displayLimit
                    HStack(spacing: 10) {
                        Text("Showing \(min(displayLimit, nearChats.count).formatted()) of \(nearChats.count.formatted())")
                            .font(.caption).foregroundStyle(.secondary).monospacedDigit()
                        Spacer(minLength: 8)
                        Button("Show \(min(50, remaining).formatted()) more (\(remaining.formatted()) remaining)") {
                            displayLimit += 50
                        }.controlSize(.small).fixedSize()
                    }
                    .padding(.top, 8)
                }
            }
        }
    }
}

private struct TraceChatRow: View {
    let conversation: Conversation; let turnCount: Int; let estimatedBytes: Int?
    let exported: NearTraceExporter.ExportedFile?; let hasNewTurns: Bool; let busy: Bool
    let onOpen: () -> Void; let onExport: () -> Void; let onRemove: () -> Void; @State private var hovering = false

    private var displayTitle: String {
        let trimmed = conversation.title.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? "Untitled chat" : trimmed
    }

    private var metadataText: String {
        var parts = ["\(turnCount.formatted()) \(turnCount == 1 ? "turn" : "turns")"]
        if let t = conversation.tokens {
            let total = t.input + t.output
            parts.append(total == 1 ? "1 token" : "\(formattedTokenCount(total)) tokens")
        }
        if let bytes = exported?.bytes ?? estimatedBytes {
            parts.append(CloakByteFormat.string(bytes))
        }
        return parts.joined(separator: " · ")
    }

    var body: some View {
        ViewThatFits(in: .horizontal) {
            HStack(spacing: 12) {
                rowInfo.frame(minWidth: 160, maxWidth: .infinity, alignment: .leading)
                rowActions
            }
            VStack(alignment: .leading, spacing: 8) {
                rowInfo
                HStack {
                    Spacer(minLength: 0)
                    rowActions
                }
            }
        }
        .padding(.vertical, 9).padding(.horizontal, 6)
        .background(hovering ? Color.primary.opacity(0.035) : .clear)
        .onHover { hovering = $0 }
    }

    private var rowInfo: some View {
        Button(action: onOpen) {
            VStack(alignment: .leading, spacing: 3) {
                HStack(spacing: 6) {
                    Text(displayTitle).font(.callout.weight(.medium)).foregroundStyle(.primary).lineLimit(1).truncationMode(.tail).help(displayTitle)
                    if exported != nil { StatusPill(hasNewTurns ? "Updated" : "Exported", hasNewTurns ? .attention : .ready).fixedSize().layoutPriority(1) }
                }
                Text(metadataText).font(.caption).foregroundStyle(.secondary).monospacedDigit().lineLimit(2).fixedSize(horizontal: false, vertical: true)
            }.frame(maxWidth: .infinity, alignment: .leading).contentShape(Rectangle())
        }.buttonStyle(.plain)
    }

    private var rowActions: some View {
        HStack(spacing: 6) {
            if exported != nil {
                if hasNewTurns { Button("Update", action: onExport).controlSize(.small).fixedSize().disabled(busy) }
                Button("Remove", role: .destructive, action: onRemove).controlSize(.small).fixedSize().disabled(busy)
            } else {
                Button("Export Trace", action: onExport).controlSize(.small).fixedSize().disabled(busy)
            }
        }.fixedSize().layoutPriority(1)
    }
}

struct NearGatewayInsightsView: View {
    @Bindable var chat: Chat; let showNearSettings: () -> Void; let openChat: (UUID?) -> Void; let openTraces: () -> Void
    private var nearChats: [Conversation] { chat.conversations.filter { $0.isNear && !chat.unsaved.contains($0.id) && $0.turns.contains { $0.answer != nil } } }
    private var totalCalls: Int { nearChats.reduce(0) { $0 + $1.turns.filter { $0.answer != nil }.count } }
    private var totalIn: Int { nearChats.compactMap(\.tokens).reduce(0) { $0 + $1.input } }
    private var totalOut: Int { nearChats.compactMap(\.tokens).reduce(0) { $0 + $1.output } }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 18) {
                statusSection
                SectionGroup("Usage") {
                    Text("On this Mac").font(.caption).foregroundStyle(.secondary)
                } content: {
                    MetricHairlineStrip(items: [
                        MetricStripItem("Input tokens", value: formattedTokenCount(totalIn), detail: "Prompt tokens sent"),
                        MetricStripItem("Output tokens", value: formattedTokenCount(totalOut), detail: "Completion tokens"),
                        MetricStripItem("Traces exported", value: chat.nearMode.traces.exportedCount.formatted(), detail: "of \(nearChats.count.formatted()) NEAR \(nearChats.count == 1 ? "chat" : "chats")"),
                    ])
                }
                sessionsSection
                Divider()
                gatewaySection
            }.padding(20).frame(maxWidth: 760, alignment: .leading).frame(maxWidth: .infinity, alignment: .center)
        }.background(Color(nsColor: .windowBackgroundColor)).onAppear { chat.nearMode.traces.refreshAsync() }
    }

    private var statusSection: some View {
        let mode = chat.nearMode
        let checking = mode.checking != nil
        let checkDisabledReason: String? = checking ? "Hardware attestation check is already running." : (mode.route == nil ? "Start Tor to run checks over Tor, or switch NEAR to Direct in Settings." : nil)
        return SectionGroup("Status") {
            HStack(spacing: 8) {
                Button { Task { await mode.check(fresh: true) } } label: {
                    HStack(spacing: 4) {
                        if checking { ProgressView().controlSize(.mini) }
                        Text(checking ? "Checking…" : "Check Now")
                    }
                }
                .controlSize(.small).disabled(mode.route == nil || checking)
                .tip(checkDisabledReason ?? "Runs a fresh Intel TDX + NVIDIA GPU hardware attestation check now.")
                Button("Settings…", action: showNearSettings).controlSize(.small)
            }
        } content: {
            VStack(alignment: .leading, spacing: 6) {
                HStack(spacing: 14) {
                    Text("\(Text("Calls ").foregroundStyle(.secondary))\(Text(totalCalls.formatted()).fontWeight(.semibold))")
                    Text("\(Text("Model ").foregroundStyle(.secondary))\(Text(mode.selectedModel.name).fontWeight(.semibold))")
                    Text("\(Text("Route ").foregroundStyle(.secondary))\(Text(chat.settings.nearTor ? "Tor" : "Direct").fontWeight(.semibold))")
                }.font(.callout).monospacedDigit()
                if checking {
                    HStack(spacing: 6) {
                        StatusPill("Checking", .working)
                        if let p = mode.proof {
                            Text("Last verified \(p.passedAt.formatted(.relative(presentation: .named)))").font(.caption).foregroundStyle(.secondary)
                        }
                    }
                } else if let p = mode.proof {
                    let conn = p.tlsSummary.map { " Connection: \($0) (\(p.isHybridPostQuantumTLS ? "hybrid post-quantum" : "classical ECC"))\(p.tlsCipherSuite.map { " · \($0)" } ?? "")." } ?? ""
                    HStack(spacing: 6) {
                        StatusPill("Verified", .ready)
                        Text("\(p.modelServers == 1 ? "1 server" : "\(p.modelServers) servers"), \(p.gpus == 1 ? "1 GPU" : "\(p.gpus) GPUs") · checked \(p.passedAt.formatted(.relative(presentation: .named)))\(p.isHybridPostQuantumTLS ? " · post-quantum" : "")").font(.caption).foregroundStyle(.secondary)
                        InfoButton("Hardware", note: "Intel TDX and NVIDIA GPU enclaves (TEEs) verified.\(conn)")
                    }
                } else if let stop = mode.checkStop { HStack(spacing: 6) { StatusPill("Stopped", .attention); Text(stop.title).font(.caption).foregroundStyle(.secondary) } }
                else {
                    let freshness = switch chat.settings.proofFreshness {
                    case .everyMessage: "Checked before every message."
                    case .tenMinutes: "Checks hardware unless verified within 10 minutes."
                    case .oneHour: "Checks hardware unless verified within 1 hour."
                    }
                    if mode.route == nil && chat.settings.nearTor {
                        InlineStartTorBanner(message: "Start Tor to check hardware over Tor, or turn off Tor for NEAR in Settings.", settings: chat.settings)
                    } else {
                        HStack(spacing: 6) { StatusPill("Not checked", .off); Text(mode.route == nil ? "Start Tor to check over Tor, or turn off Tor for NEAR in Settings." : freshness).font(.caption).foregroundStyle(.secondary) }
                    }
                }
            }
        }
    }

    private var sessionsSection: some View {
        SectionGroup("Sessions") {
            if nearChats.isEmpty {
                VStack(alignment: .leading, spacing: 6) {
                    Text("No sessions yet").font(.subheadline.weight(.medium))
                    Text("Token counts appear here as you chat with NEAR AI.").font(.callout).foregroundStyle(.secondary)
                    Button("Start Chatting") { openChat(nil) }.controlSize(.small)
                }.padding(.vertical, 6)
            } else {
                VStack(spacing: 0) {
                    Divider()
                    ForEach(nearChats.prefix(12)) { conv in
                        let turns = conv.turns.filter { $0.answer != nil }.count
                        Button { openChat(conv.id) } label: {
                            HStack(spacing: 12) {
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(conv.title).font(.callout.weight(.medium)).foregroundStyle(.primary).lineLimit(1)
                                    Text("\(turns.formatted()) \(turns == 1 ? "call" : "calls") · \(conv.created.formatted(date: .abbreviated, time: .shortened))").font(.caption).foregroundStyle(.secondary).monospacedDigit()
                                }
                                Spacer(minLength: 8)
                                if chat.nearMode.traces.isExported(conv.id) {
                                    Image(systemName: "arrow.up.doc").font(.caption).foregroundStyle(.green).tip("Exported to Cloak's Traces folder").accessibilityLabel("Exported")
                                }
                                if let t = conv.tokens { Text("\(formattedTokenCount(t.input)) in · \(formattedTokenCount(t.output)) out").font(.caption).monospacedDigit().foregroundStyle(.secondary) }
                                Image(systemName: "chevron.right").font(.caption2.weight(.semibold)).foregroundStyle(.tertiary).accessibilityHidden(true)
                            }.padding(.vertical, 9).padding(.horizontal, 6).contentShape(Rectangle())
                        }.buttonStyle(.plain)
                        Divider()
                    }
                }
            }
        }
    }

    private var gatewaySection: some View {
        let installed = chat.nearMode.traces.installedGatewayAppURL != nil
        return SectionGroup("Gateway App") {
            InfoButton("Gateway App", note: "NEAR AI Gateway v1.0.19. NEAR AI Red runs abliterated DeepSeek V4.1 Flash and Qwen 3.8 in NEAR AI's enclaves. Trace capture covers Codex, Claude Code, OpenCode, Cline, Gemini CLI and Antigravity.")
        } content: {
            Text("NEAR's Gateway app adds NEAR AI Red models for security work, trace capture from coding agents, and NEAR AI credit.").font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            HStack(spacing: 8) {
                Button { chat.nearMode.traces.openGatewayAppOrWebsite() } label: { Label(installed ? "Open NEAR AI Gateway" : "Visit gateway.near.ai", systemImage: installed ? "arrow.up.forward.app" : "arrow.up.right.square") }.controlSize(.small)
                Button { NSWorkspace.shared.open(NearTraces.traceCommonsGitHubURL) } label: { Label("Trace Commons GitHub", systemImage: "arrow.up.right.square") }.controlSize(.small)
                Button("Open Traces", action: openTraces).controlSize(.small)
            }
        }
    }
}

private func formattedTokenCount(_ count: Int) -> String {
    if count >= 10_000 {
        return count.formatted(.number.notation(.compactName).precision(.fractionLength(0...1)))
    }
    return count.formatted()
}
