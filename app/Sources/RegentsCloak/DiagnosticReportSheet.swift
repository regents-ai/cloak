import AppKit
import CloakControl
import CloakDoor
import CloakSupervisor
import Darwin
import SwiftUI

/// Inspectable, locally redacted diagnostic report sheet. Nothing leaves this Mac unless copied.
struct DiagnosticReportSheet: View {
    let supervisor: Supervisor
    var negotiatedCryptoSummary: String? = nil
    @Environment(\.dismiss) private var dismiss
    @State private var report: DiagnosticReport.Result?

    private static let githubNewIssueURL = URL(string: "https://github.com/regents-ai/cloak/issues/new")!
    private static let patchbayURL = URL(string: "https://regents.sh/patchbay/cloak")!

    var body: some View {
        VStack(spacing: 0) {
            ViewThatFits(in: .horizontal) {
                HStack(alignment: .top, spacing: 10) {
                    headerIdentity.frame(minWidth: 180, alignment: .leading)
                    Spacer(minLength: 8)
                    headerPills
                }
                VStack(alignment: .leading, spacing: 8) {
                    headerIdentity
                    if report != nil { headerPills }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            .padding(.horizontal, 20).padding(.vertical, 14)

            Divider()

            if let report {
                VStack(alignment: .leading, spacing: 10) {
                    HStack(alignment: .top, spacing: 8) {
                        Image(systemName: "lock.fill").font(.caption).foregroundStyle(.secondary).padding(.top, 2).accessibilityHidden(true)
                        Text("Names, IP addresses, wallet addresses, keys and chats are removed. Check every line before you share it.")
                            .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    }
                    ScrollView {
                        Text(report.text)
                            .font(.system(.subheadline, design: .monospaced)).textSelection(.enabled)
                            .frame(maxWidth: .infinity, alignment: .leading).padding(12)
                    }
                    .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 8))
                    .overlay(RoundedRectangle(cornerRadius: 8).stroke(Color(nsColor: .separatorColor), lineWidth: 1))
                }
                .padding(18)
            } else {
                VStack(spacing: 10) {
                    ProgressView()
                    Text("Collecting local status, recent logs, and any macOS crash report…")
                        .font(.callout).foregroundStyle(.secondary)
                        .multilineTextAlignment(.center).fixedSize(horizontal: false, vertical: true).padding(.horizontal, 24)
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            }

            Divider()

            ViewThatFits(in: .horizontal) {
                HStack(spacing: 10) {
                    linkButtons
                    Spacer(minLength: 8)
                    actionButtons
                }
                VStack(alignment: .leading, spacing: 8) {
                    TMFlowLayout(spacing: 8) { linkButtons }
                    HStack(spacing: 10) {
                        Spacer(minLength: 0)
                        actionButtons
                    }
                }
            }
            .padding(.horizontal, 20).padding(.vertical, 14)
        }
        .frame(minWidth: 340, idealWidth: 680, minHeight: 380, idealHeight: 560)
        .dismissOnSheetRequest()
        .task {
            let status = supervisor.status, hardware = MacHardwareProfile.current, neural = NeuralPIIManager.shared, settings = AppSettings.standard
            let checkSummary = status.check.map { "\($0.passed ? "Passed" : "Failed") (\($0.at.formatted(date: .abbreviated, time: .shortened)))" } ?? "Not run"
            let neuralState: String = switch neural.status {
            case .notDownloaded: "not_downloaded"; case .installed: "installed_unloaded"
            case .downloading: "downloading"; case .loading: "loading"
            case .ready: "ready (\(NeuralPIIManager.buildInfo))"; case .failed(let msg): "failed (\(msg))"
            }
            let sw = ShieldedWallet.shared
            let swPhase: String = switch sw.phase {
            case .closed: "closed"; case .noWallet: "no_wallet"; case .needsTestChain: "needs_test_chain"
            case .opening: "opening"; case .ready: "ready"; case .locked: "locked"; case .failed: "failed"
            }
            let swTor: String = switch sw.torPosture {
            case .offline: "offline"; case .bootstrapping: "bootstrapping"; case .connected: "connected"
            case .directClearnet: "direct_clearnet"; case .failed: "failed"
            }
            let walletBundled = FileManager.default.isExecutableFile(atPath: Bundle.main.bundleURL.appending(path: "Contents/Helpers/cloak-wallet").path)
            let profileEmbedded = FileManager.default.fileExists(atPath: Bundle.main.bundleURL.appending(path: "Contents/embedded.provisionprofile").path)
            let door = AppDelegate.current?.door
            let doorSummary = door.map {
                "status=\($0.isPaused ? "paused" : "running"), port=\(settings.doorPort), apps=\($0.apps.count), grants=\($0.permissionCenter.activeGrants.count)"
            } ?? "not_loaded"
            let packLabel: (RuntimePackManager.PackState) -> String = { st in
                switch st {
                case .bundled: "bundled"; case .installed: "installed"; case .stalePin: "stale_pin"; case .notInstalled: "not_installed"
                case .downloading: "downloading"; case .extracting: "extracting"; case .failed: "failed"
                }
            }
            let vmPack = packLabel(supervisor.runtimePacks.state(for: .linuxVM))
            let vmlxPack = packLabel(supervisor.runtimePacks.state(for: .vmlx))
            let ppv2Pack = packLabel(supervisor.runtimePacks.state(for: .privacyPoolsV2))
            let loadedModel = supervisor.loadedLocalModel?.label ?? "none"
            let rssMB = Self.currentProcessRSSMiB()
            let capabilities = [
                "Chip: \(hardware.summaryBadge) (M5+: \(hardware.isM5OrNewer), Inkling-2-Small ready: \(hardware.canRunInkling2Small))",
                "Security Profile: \(settings.securityProfile.title)",
                "Firewall: secrets=\(settings.doorBlockSecrets), mask=\(settings.doorMaskEntities), neural=\(settings.doorNeuralPII) [\(neuralState), onError=\(settings.doorNeuralPIIFailurePolicy.rawValue)]",
                "Cloak Private Funds: phase=\(swPhase), tor=\(swTor), network=\(sw.network.title), termsSigned=\(settings.anonFundsTermsAccepted), helperBundled=\(walletBundled)",
                "Connected Apps (Cloak Incognito): \(doorSummary)",
                "Memory & Packs: rss=\(rssMB) MiB, loadedModel=\(loadedModel), linux_vm=\(vmPack), vmlx=\(vmlxPack), anon_funds_ppv2=\(ppv2Pack), provisioningProfile=\(profileEmbedded)",
                "Local Model Guidance: \(hardware.localModelGuidance.headline)",
            ].joined(separator: "\n")
            report = await DiagnosticReport.generate(
                release: status.release, build: status.build, phaseTitle: supervisor.phase.title,
                reason: status.reason?.rawValue, rewriterModel: status.model.label, rewriterResting: supervisor.resting,
                lastCheckSummary: checkSummary, statusDetail: status.detail,
                negotiatedCryptoSummary: negotiatedCryptoSummary, capabilitiesSummary: capabilities)
        }
    }

    private var headerIdentity: some View {
        HStack(alignment: .top, spacing: 10) {
            Image(systemName: "doc.text.magnifyingglass").font(.title2).foregroundStyle(.tint).accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                Text("Diagnostic Report").font(.headline).fixedSize(horizontal: false, vertical: true)
                Text("Nothing leaves your Mac unless you copy and share it.").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
        }
    }

    @ViewBuilder private var headerPills: some View {
        if let report {
            HStack(spacing: 6) {
                StatusPill("Redacted", .ready, symbol: "checkmark.shield").fixedSize().layoutPriority(1)
                if report.crash != nil {
                    StatusPill("Crash included", .attention, symbol: "exclamationmark.triangle.fill").fixedSize().layoutPriority(1)
                }
            }
        }
    }

    @ViewBuilder private var linkButtons: some View {
        Button { NSWorkspace.shared.open(Self.githubNewIssueURL) } label: { Label("GitHub Issue", systemImage: "arrow.up.right.square").fixedSize() }.controlSize(.small).fixedSize()
        Button { NSWorkspace.shared.open(Self.patchbayURL) } label: { Label("Patchbay", systemImage: "arrow.up.right.square").fixedSize() }.controlSize(.small).fixedSize()
    }

    @ViewBuilder private var actionButtons: some View {
        if let report {
            CopyActionButton("Copy Report", text: report.text).buttonStyle(.cloakProminent).fixedSize().layoutPriority(1)
        }
        Button("Done") { dismiss() }.keyboardShortcut(.cancelAction).fixedSize().layoutPriority(1)
    }

    private static func currentProcessRSSMiB() -> Int {
        var info = mach_task_basic_info()
        var count = mach_msg_type_number_t(MemoryLayout<mach_task_basic_info>.size) / 4
        let kr = withUnsafeMutablePointer(to: &info) {
            $0.withMemoryRebound(to: integer_t.self, capacity: Int(count)) { task_info(mach_task_self_, task_flavor_t(MACH_TASK_BASIC_INFO), $0, &count) }
        }
        return kr == KERN_SUCCESS ? Int(info.resident_size / (1 << 20)) : 0
    }
}
