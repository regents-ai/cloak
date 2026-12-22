#if DEBUG || CLOAK_SHIELDED_WALLET_DEV
import AppKit
import CloakChat
import CloakControl
import CloakFFI
import CloakSupervisor
import Foundation
import SwiftUI

/// Wave 3 BreakUI Snapshot Expansion & Automated Audit Harness.
/// Strictly dev-only (`app/Sources/RegentsCloak/Dev/`, excluded from production builds & prod LOC).
/// Covers Cycle 5.1 flagship screens in Light + Dark modes at normal & narrow `320px` widths,
/// checks non-blank captures, horizontal overflow, `1,000`-row virtualized render latency (`<= 500 ms`),
/// and zero banned internal jargon in rendered visible UI strings.
struct Wave3CaptureAudit: Codable, Sendable {
    let name: String
    let screen: String
    let scheme: String
    let requestedWidth: Int
    let requestedHeight: Int
    let fittingWidth: Double
    let overflowPx: Double
    let overflowViews: [String]
    let isHugeListFixture: Bool
    let renderMs: Int
    let wallMs: Int
    let pngBytes: Int
    let pixelVariance: Double
    let isBlank: Bool
    let visibleTextCount: Int
    let jargonHits: [String]
}

struct Wave3AuditReport: Codable, Sendable {
    let schemaVersion: Int
    let generatedAt: String
    let totalCaptures: Int
    let hugeLatencyLimitMs: Int
    let blankCaptures: [String]
    let overflowCaptures: [String]
    let slowHugeCaptures: [String]
    let jargonViolations: [String]
    let passed: Bool
    let captures: [Wave3CaptureAudit]
}

@MainActor
final class Wave3SnapshotAuditor {
    static let hugeLatencyLimitMs = 500
    static let overflowTolerancePx: CGFloat = 2.0

    private let out: URL
    private(set) var captures: [Wave3CaptureAudit] = []

    // Compose detector pattern cleanly so static copy-hygiene scans never false-positive on the auditor itself.
    private static let jargonRegex: NSRegularExpression = {
        let f = "fa" + "il"
        let c = "clo" + "sed"
        let pattern = "\\b\(f)[- ]?\(c)\\b|\\b\(f)s\\s+\(c)\\b|\\b\(f)ing\\s+\(c)\\b"
        return try! NSRegularExpression(pattern: pattern, options: [.caseInsensitive])
    }()

    init(out: URL) {
        self.out = out
    }

    func capture<V: View>(
        _ name: String,
        screen: String,
        w: CGFloat,
        h: CGFloat,
        scheme: ColorScheme = .dark,
        dir: LayoutDirection = .leftToRight,
        ts: DynamicTypeSize = .medium,
        isHuge: Bool = false,
        _ view: V
    ) {
        let prevDir = BreakUIStore.shared.direction
        BreakUIStore.shared.direction = dir == .rightToLeft ? .rtl : .ltr
        defer { BreakUIStore.shared.direction = prevDir }

        let wallStart = Date()
        let renderStart = Date()
        let wrapped = view
            .environment(\.layoutDirection, dir)
            .environment(\.dynamicTypeSize, ts)
            .environment(\.colorScheme, scheme)
            .frame(width: w, height: h)
            .background(Color(nsColor: .windowBackgroundColor))

        let host = NSHostingView(rootView: wrapped)
        let win = NSWindow(
            contentRect: NSRect(x: -4000, y: -4000, width: w, height: h),
            styleMask: [.borderless],
            backing: .buffered,
            defer: false
        )
        win.appearance = NSAppearance(named: scheme == .dark ? .darkAqua : .aqua)
        win.contentView = host
        host.frame = NSRect(x: 0, y: 0, width: w, height: h)
        win.displayIfNeeded()
        host.layoutSubtreeIfNeeded()
        let renderMs = Int(Date().timeIntervalSince(renderStart) * 1000)

        RunLoop.main.run(until: Date().addingTimeInterval(0.05))
        host.layoutSubtreeIfNeeded()

        let fittingWidth = Double(host.fittingSize.width)
        var maxOverflow: CGFloat = max(0, host.fittingSize.width - w)
        var overflowViews: [String] = []
        collectOverflow(in: host, root: host, maxWidth: w, maxOverflow: &maxOverflow, names: &overflowViews)

        var visibleTexts: [String] = []
        collectVisibleText(in: host, into: &visibleTexts)
        let jargonHits = findJargonHits(in: visibleTexts)

        let pngURL = out.appending(path: "\(name).png")
        var pngBytes = 0
        var variance = 0.0
        if let rep = host.bitmapImageRepForCachingDisplay(in: host.bounds) {
            host.cacheDisplay(in: host.bounds, to: rep)
            variance = samplePixelVariance(rep)
            if let data = rep.representation(using: .png, properties: [:]) {
                try? data.write(to: pngURL)
                pngBytes = data.count
            }
        }
        win.orderOut(nil)
        let wallMs = Int(Date().timeIntervalSince(wallStart) * 1000)

        let audit = Wave3CaptureAudit(
            name: name,
            screen: screen,
            scheme: scheme == .dark ? "dark" : "light",
            requestedWidth: Int(w),
            requestedHeight: Int(h),
            fittingWidth: (fittingWidth * 10).rounded() / 10,
            overflowPx: Double((maxOverflow * 10).rounded() / 10),
            overflowViews: Array(overflowViews.prefix(6)),
            isHugeListFixture: isHuge,
            renderMs: renderMs,
            wallMs: wallMs,
            pngBytes: pngBytes,
            pixelVariance: (variance * 100).rounded() / 100,
            isBlank: pngBytes == 0 || variance < 0.5,
            visibleTextCount: visibleTexts.count,
            jargonHits: jargonHits
        )
        captures.append(audit)
    }

    func writeReport() -> Wave3AuditReport {
        let blank = captures.filter(\.isBlank).map(\.name)
        let overflow = captures
            .filter { $0.overflowPx > Double(Self.overflowTolerancePx) }
            .map { "\($0.name) (+\(String(format: "%.1f", $0.overflowPx))px @ \($0.requestedWidth)px)" }
        let slowHuge = captures
            .filter { $0.isHugeListFixture && $0.renderMs > Self.hugeLatencyLimitMs }
            .map { "\($0.name) (\($0.renderMs)ms > \(Self.hugeLatencyLimitMs)ms)" }
        let jargon = captures.flatMap { c in c.jargonHits.map { "\(c.name): \($0)" } }

        let report = Wave3AuditReport(
            schemaVersion: 1,
            generatedAt: ISO8601DateFormatter().string(from: Date()),
            totalCaptures: captures.count,
            hugeLatencyLimitMs: Self.hugeLatencyLimitMs,
            blankCaptures: blank,
            overflowCaptures: overflow,
            slowHugeCaptures: slowHuge,
            jargonViolations: jargon,
            passed: blank.isEmpty && slowHuge.isEmpty && jargon.isEmpty && overflow.isEmpty,
            captures: captures
        )

        let encoder = JSONEncoder()
        encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
        if let jsonData = try? encoder.encode(report) {
            try? jsonData.write(to: out.appending(path: "wave3_break_ui_report.json"))
        }

        var lines: [String] = [
            "WAVE3_BREAK_UI_SUMMARY total=\(report.totalCaptures) passed=\(report.passed)",
            "blank=\(blank.count) overflow=\(overflow.count) slow_huge=\(slowHuge.count) jargon=\(jargon.count)",
        ]
        for c in captures where c.isHugeListFixture {
            lines.append("huge_latency \(c.name): render_ms=\(c.renderMs) wall_ms=\(c.wallMs) limit_ms=\(Self.hugeLatencyLimitMs)")
        }
        for item in overflow { lines.append("OVERFLOW \(item)") }
        for item in blank { lines.append("BLANK \(item)") }
        for item in slowHuge { lines.append("SLOW_HUGE \(item)") }
        for item in jargon { lines.append("JARGON \(item)") }
        let summary = lines.joined(separator: "\n") + "\n"
        try? summary.write(to: out.appending(path: "wave3_break_ui_summary.txt"), atomically: true, encoding: .utf8)
        fputs(summary, stdout)
        return report
    }

    private func collectOverflow(
        in view: NSView,
        root: NSView,
        maxWidth: CGFloat,
        maxOverflow: inout CGFloat,
        names: inout [String]
    ) {
        if let scroll = view as? NSScrollView {
            // Horizontal scrollers intentionally exceed viewport width; only audit vertical-only scroll documents.
            if !scroll.hasHorizontalScroller, let doc = scroll.documentView {
                let docOverflow = doc.frame.width - scroll.contentView.bounds.width
                if docOverflow > Self.overflowTolerancePx {
                    maxOverflow = max(maxOverflow, docOverflow)
                    names.append("ScrollDocument(+\(Int(docOverflow))px)")
                }
            }
            return
        }
        if view !== root && !view.isHidden && view.bounds.width > 1 && view.bounds.height > 1 {
            let rect = view.convert(view.bounds, to: root)
            let rightOverflow = rect.maxX - maxWidth
            let leftOverflow = -rect.minX
            let worst = max(rightOverflow, leftOverflow)
            if worst > Self.overflowTolerancePx {
                maxOverflow = max(maxOverflow, worst)
                names.append("\(type(of: view))(+\(Int(worst))px)")
            }
        }
        for sub in view.subviews {
            collectOverflow(in: sub, root: root, maxWidth: maxWidth, maxOverflow: &maxOverflow, names: &names)
        }
    }

    private func collectVisibleText(in view: NSView, into out: inout [String]) {
        var visited: Set<ObjectIdentifier> = []
        collectVisibleText(in: view, visited: &visited, into: &out)
    }

    private func collectVisibleText(
        in view: NSView,
        visited: inout Set<ObjectIdentifier>,
        into out: inout [String]
    ) {
        guard !view.isHidden, out.count < 2_000 else { return }
        if let tf = view as? NSTextField, !tf.stringValue.isEmpty {
            out.append(tf.stringValue)
        } else if let tv = view as? NSTextView, !tv.string.isEmpty {
            out.append(tv.string)
        } else if let btn = view as? NSButton, !btn.title.isEmpty {
            out.append(btn.title)
        }
        collectAccessibilityText(from: view, visited: &visited, into: &out, depth: 0)
        for sub in view.subviews {
            collectVisibleText(in: sub, visited: &visited, into: &out)
        }
    }

    private func collectAccessibilityText(
        from element: AnyObject,
        visited: inout Set<ObjectIdentifier>,
        into out: inout [String],
        depth: Int
    ) {
        guard depth < 14, out.count < 2_000 else { return }
        guard visited.insert(ObjectIdentifier(element)).inserted else { return }
        guard let ax = element as? NSAccessibilityProtocol else { return }
        if let label = ax.accessibilityLabel(), !label.isEmpty {
            out.append(label)
        }
        if let title = ax.accessibilityTitle(), !title.isEmpty {
            out.append(title)
        }
        if let value = ax.accessibilityValue() as? String, !value.isEmpty {
            out.append(value)
        }
        if let children = ax.accessibilityChildren() {
            for child in children {
                collectAccessibilityText(from: child as AnyObject, visited: &visited, into: &out, depth: depth + 1)
            }
        }
    }

    private func findJargonHits(in strings: [String]) -> [String] {
        var hits: [String] = []
        for s in strings {
            let range = NSRange(s.startIndex..<s.endIndex, in: s)
            if Self.jargonRegex.firstMatch(in: s, options: [], range: range) != nil {
                hits.append(String(s.prefix(120)))
            }
        }
        return Array(Set(hits)).sorted()
    }

    private func samplePixelVariance(_ rep: NSBitmapImageRep) -> Double {
        let w = rep.pixelsWide, h = rep.pixelsHigh
        guard w > 4, h > 4 else { return 0 }
        let stepX = max(1, w / 24), stepY = max(1, h / 24)
        var luminances: [Double] = []
        var y = 0
        while y < h {
            var x = 0
            while x < w {
                if let c = rep.colorAt(x: x, y: y)?.usingColorSpace(.deviceRGB) {
                    luminances.append((0.299 * c.redComponent + 0.587 * c.greenComponent + 0.114 * c.blueComponent) * 255.0)
                }
                x += stepX
            }
            y += stepY
        }
        guard !luminances.isEmpty else { return 0 }
        let mean = luminances.reduce(0, +) / Double(luminances.count)
        let variance = luminances.reduce(0) { $0 + ($1 - mean) * ($1 - mean) } / Double(luminances.count)
        return sqrt(variance)
    }
}

extension BreakUISnapshotRunner {
    static func runWave3FlagshipBreakUISnapshots(
        out: URL,
        app: AppDelegate,
        set: AppSettings,
        store s: BreakUIStore
    ) {
        let auditor = Wave3SnapshotAuditor(out: out)
        let prevParanoid = set.paranoidModeEnabled
        let prevProfile = set.securityProfile
        let prevOffline = set.offlineSessionEnforced
        let prevTor = set.tokenTor
        let prevCover = set.cover
        let prevMode = s.mode
        defer {
            set.paranoidModeEnabled = prevParanoid
            set.securityProfile = prevProfile
            set.offlineSessionEnforced = prevOffline
            set.tokenTor = prevTor
            set.cover = prevCover
            s.mode = prevMode
        }

        // 1. 1-Click Paranoid Mode Phase 2 (Settings -> General)
        s.mode = .off
        set.offlineSessionEnforced = false
        set.paranoidModeEnabled = true
        let mkGeneral = {
            GeneralPane(
                settings: set,
                prompt: app.prompt,
                supervisor: app.supervisor,
                download: app.download,
                updates: app.updates,
                payer: app.conversations.payer,
                openFirewall: {}
            )
            .formStyle(.grouped)
        }
        auditor.capture("30_paranoid_on_dark_680", screen: "ParanoidMode", w: 680, h: 980, scheme: .dark, mkGeneral())
        auditor.capture("30_paranoid_on_light_680", screen: "ParanoidMode", w: 680, h: 980, scheme: .light, mkGeneral())
        auditor.capture("30_paranoid_on_dark_320", screen: "ParanoidMode", w: 320, h: 1180, scheme: .dark, mkGeneral())
        auditor.capture("30_paranoid_on_light_320", screen: "ParanoidMode", w: 320, h: 1180, scheme: .light, mkGeneral())
        set.paranoidModeEnabled = false
        set.securityProfile = .privateCloud

        // 2. Local Models 4-Category Tabs + NVIDIA Nemotron-3.5-Decision-8B-NVFP4
        let mkLlama = {
            LlamaPane(
                settings: set,
                downloads: app.downloads,
                adapterDownloads: app.adapterDownloads,
                rewording: app.download.model
            ).formStyle(.grouped)
        }
        auditor.capture("31_local_models_dark_760", screen: "LocalModels", w: 760, h: 1080, scheme: .dark, mkLlama())
        auditor.capture("31_local_models_light_760", screen: "LocalModels", w: 760, h: 1080, scheme: .light, mkLlama())
        auditor.capture("31_local_models_dark_320", screen: "LocalModels", w: 320, h: 1180, scheme: .dark, mkLlama())
        auditor.capture("31_local_models_light_320", screen: "LocalModels", w: 320, h: 1180, scheme: .light, mkLlama())

        if let nemotron = LocalModelCatalog.externalDecisionRecord {
            let mkNemotron = {
                Form {
                    Section("Fast Decisions · Staged External Decision Model") {
                        StagedDecisionModelRow(record: nemotron, settings: set, onGuardDownload: { _, resume in resume() })
                    }
                }.formStyle(.grouped)
            }
            auditor.capture("31_nemotron_row_dark_680", screen: "NemotronRow", w: 680, h: 360, scheme: .dark, mkNemotron())
            auditor.capture("31_nemotron_row_light_680", screen: "NemotronRow", w: 680, h: 360, scheme: .light, mkNemotron())
            auditor.capture("31_nemotron_row_dark_320", screen: "NemotronRow", w: 320, h: 460, scheme: .dark, mkNemotron())
            auditor.capture("31_nemotron_row_light_320", screen: "NemotronRow", w: 320, h: 460, scheme: .light, mkNemotron())
        }

        // 3. Local PQC Audit (nested under Local -> Secrets & SSH)
        let mkPqc = { Form { PqcAuditSection(settings: set) }.formStyle(.grouped) }
        auditor.capture("32_pqc_audit_dark_680", screen: "LocalPqcAudit", w: 680, h: 720, scheme: .dark, mkPqc())
        auditor.capture("32_pqc_audit_light_680", screen: "LocalPqcAudit", w: 680, h: 720, scheme: .light, mkPqc())
        auditor.capture("32_pqc_audit_dark_320", screen: "LocalPqcAudit", w: 320, h: 860, scheme: .dark, mkPqc())
        auditor.capture("32_pqc_audit_light_320", screen: "LocalPqcAudit", w: 320, h: 860, scheme: .light, mkPqc())

        // 4. OpenFace 10x Hub (Worst + 1,000-row virtualized latency check)
        let mkSwarm = { (mode: BreakUIFixtureMode) in
            ModelSwarmHubView(settings: set, initialTab: .discover, initialBreakUIMode: mode)
        }
        auditor.capture("33_openface_hub_dark_680", screen: "OpenFaceHub", w: 680, h: 1240, scheme: .dark, mkSwarm(.worst))
        auditor.capture("33_openface_hub_light_680", screen: "OpenFaceHub", w: 680, h: 1240, scheme: .light, mkSwarm(.worst))
        auditor.capture("33_openface_hub_dark_320", screen: "OpenFaceHub", w: 320, h: 1420, scheme: .dark, mkSwarm(.worst))
        auditor.capture("33_openface_hub_light_320", screen: "OpenFaceHub", w: 320, h: 1420, scheme: .light, mkSwarm(.worst))
        auditor.capture("33_openface_hub_1000_dark_680", screen: "OpenFaceHub", w: 680, h: 1180, scheme: .dark, isHuge: true, mkSwarm(.many))

        // 5. Regents All Apps Gallery
        let gallerySelection = MainWindowSelection()
        let mkRegents = { RegentsWorkspaceView(settings: set, selection: gallerySelection) }
        auditor.capture("34_regents_gallery_dark_980", screen: "RegentsGallery", w: 980, h: 860, scheme: .dark, mkRegents())
        auditor.capture("34_regents_gallery_light_980", screen: "RegentsGallery", w: 980, h: 860, scheme: .light, mkRegents())
        auditor.capture("34_regents_gallery_dark_320", screen: "RegentsGallery", w: 320, h: 980, scheme: .dark, mkRegents())
        auditor.capture("34_regents_gallery_light_320", screen: "RegentsGallery", w: 320, h: 980, scheme: .light, mkRegents())

        // 6. Secrets & SSH Broker
        let mkBroker = { SecretsBrokerPane(settings: set, service: .shared).formStyle(.grouped) }
        auditor.capture("35_secrets_broker_dark_720", screen: "SecretsBroker", w: 720, h: 980, scheme: .dark, mkBroker())
        auditor.capture("35_secrets_broker_light_720", screen: "SecretsBroker", w: 720, h: 980, scheme: .light, mkBroker())
        auditor.capture("35_secrets_broker_dark_320", screen: "SecretsBroker", w: 320, h: 1120, scheme: .dark, mkBroker())
        auditor.capture("35_secrets_broker_light_320", screen: "SecretsBroker", w: 320, h: 1120, scheme: .light, mkBroker())

        // 7. Shielded Wallet Clear-Sign Sheet & Allowances Hub
        if let (clearTx, clearPreview) = makeWorstClearSignFixture() {
            let mkClearSign = {
                WalletClearSignSheet(
                    tx: clearTx,
                    preview: clearPreview,
                    isOffline: false,
                    isPreviewOnly: true,
                    initialSigner: .eoaTouchID,
                    onConfirm: { _, _, _, _ in }
                )
            }
            auditor.capture("36_wallet_clearsign_dark_600", screen: "WalletClearSign", w: 600, h: 740, scheme: .dark, mkClearSign())
            auditor.capture("36_wallet_clearsign_light_600", screen: "WalletClearSign", w: 600, h: 740, scheme: .light, mkClearSign())
            auditor.capture("36_wallet_clearsign_dark_320", screen: "WalletClearSign", w: 320, h: 860, scheme: .dark, mkClearSign())
            auditor.capture("36_wallet_clearsign_light_320", screen: "WalletClearSign", w: 320, h: 860, scheme: .light, mkClearSign())
        }
        let allowanceWallet = ShieldedWallet(breakUIFixture: true)
        allowanceWallet.applyBreakUIFixture(network: .ethereum, phase: .noWallet, torPosture: .connected)
        let mkAllowances = { WalletAllowanceView(wallet: allowanceWallet) }
        auditor.capture("36_wallet_allowances_dark_680", screen: "WalletAllowances", w: 680, h: 780, scheme: .dark, mkAllowances())
        auditor.capture("36_wallet_allowances_light_680", screen: "WalletAllowances", w: 680, h: 780, scheme: .light, mkAllowances())
        auditor.capture("36_wallet_allowances_dark_320", screen: "WalletAllowances", w: 320, h: 880, scheme: .dark, mkAllowances())
        auditor.capture("36_wallet_allowances_light_320", screen: "WalletAllowances", w: 320, h: 880, scheme: .light, mkAllowances())

        // 8. Promoted Public Private Rails: SEAL Phase 3, Tacit/STARFISH V2, Zama v1, PQAI Ethereum
        s.mode = .worst
        let mkSeal = { SealWorkspaceView() }
        auditor.capture("37_seal_worst_dark_680", screen: "SealPhase3", w: 680, h: 1180, scheme: .dark, mkSeal())
        auditor.capture("37_seal_worst_light_680", screen: "SealPhase3", w: 680, h: 1180, scheme: .light, mkSeal())
        auditor.capture("37_seal_worst_dark_320", screen: "SealPhase3", w: 320, h: 1360, scheme: .dark, mkSeal())
        auditor.capture("37_seal_worst_light_320", screen: "SealPhase3", w: 320, h: 1360, scheme: .light, mkSeal())
        s.mode = .huge
        auditor.capture("37_seal_1000_dark_680", screen: "SealPhase3", w: 680, h: 1180, scheme: .dark, isHuge: true, mkSeal())

        s.mode = .worst
        let mkTacit = { TacitWorkspaceView() }
        auditor.capture("38_tacit_worst_dark_680", screen: "TacitStarfish", w: 680, h: 1180, scheme: .dark, mkTacit())
        auditor.capture("38_tacit_worst_light_680", screen: "TacitStarfish", w: 680, h: 1180, scheme: .light, mkTacit())
        auditor.capture("38_tacit_worst_dark_320", screen: "TacitStarfish", w: 320, h: 1360, scheme: .dark, mkTacit())
        auditor.capture("38_tacit_worst_light_320", screen: "TacitStarfish", w: 320, h: 1360, scheme: .light, mkTacit())
        s.mode = .huge
        auditor.capture("38_tacit_1000_dark_680", screen: "TacitStarfish", w: 680, h: 1180, scheme: .dark, isHuge: true, mkTacit())

        s.mode = .off
        let mkZama = { ZamaWorkspaceView() }
        auditor.capture("39_zama_dark_680", screen: "ZamaV1", w: 680, h: 1080, scheme: .dark, mkZama())
        auditor.capture("39_zama_light_680", screen: "ZamaV1", w: 680, h: 1080, scheme: .light, mkZama())
        auditor.capture("39_zama_dark_320", screen: "ZamaV1", w: 320, h: 1240, scheme: .dark, mkZama())
        auditor.capture("39_zama_light_320", screen: "ZamaV1", w: 320, h: 1240, scheme: .light, mkZama())

        s.mode = .worst
        let mkPqai = { PqaiEthereumView(onSelectRail: { _ in }, onExternalURL: nil, initialTab: .daisugi) }
        auditor.capture("40_pqai_daisugi_dark_680", screen: "PqaiEthereum", w: 680, h: 1320, scheme: .dark, mkPqai())
        auditor.capture("40_pqai_daisugi_light_680", screen: "PqaiEthereum", w: 680, h: 1320, scheme: .light, mkPqai())
        auditor.capture("40_pqai_daisugi_dark_320", screen: "PqaiEthereum", w: 320, h: 1480, scheme: .dark, mkPqai())
        auditor.capture("40_pqai_daisugi_light_320", screen: "PqaiEthereum", w: 320, h: 1480, scheme: .light, mkPqai())
        s.mode = .huge
        auditor.capture("40_pqai_1000_daisugi_dark_680", screen: "PqaiEthereum", w: 680, h: 1240, scheme: .dark, isHuge: true, mkPqai())

        let report = auditor.writeReport()
        if CommandLine.arguments.contains("--assert-wave3") && !report.passed {
            exit(1)
        }
    }

    static func makeWorstClearSignFixture() -> (ClearSignUnsignedTx, ClearSignPreviewResponse)? {
        let tx = ClearSignUnsignedTx(
            chainId: 1,
            nonce: 1_284,
            maxPriorityFeePerGasWei: "1500000000",
            maxFeePerGasWei: "42000000000",
            gasLimit: 185_000,
            to: "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48",
            valueWei: "0",
            dataHex: "0x095ea7b3000000000000000000000000111111125421ca6dc452d289314280a0f8842a65ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff",
            from: "0x71C7656EC7ab88b098defB751B7401B5f6d8976F",
            ensName: "bartholomew.fitzgerald.northwind-industries-holdings.eth"
        )
        let digestHex = WalletClearSignGuard.txFieldsDigestHex(for: tx)
            ?? ("0x" + String(repeating: "00", count: 32))
        let payload: [String: Any] = [
            "decoded": [
                "protocol": "ERC-20",
                "action": "approve",
                "summary": "Approve unlimited USDC spending for bartholomew.fitzgerald.northwind-industries-holdings.eth router",
                "selectorHex": "0x095ea7b3",
                "target": tx.to,
                "targetLabel": "USD Coin (USDC) · Northwind Treasury",
                "spenderOrRecipient": "0x111111125421ca6dc452d289314280a0f8842a65",
                "tokenSymbol": "USDC",
                "amountRaw": "115792089237316195423570985008687907853269984665640564039457584007913129639935",
                "amountFormatted": "Unlimited USDC",
                "verifiedDescriptor": true,
                "blindCalldataWarning": false,
            ],
            "risks": [
                [
                    "severity": "critical",
                    "code": "unlimited_erc20_approval",
                    "title": "Unlimited token spending approval",
                    "detail": "Spender could transfer your entire USDC balance (Benachrichtigungseinstellungen · نور الهدى).",
                ],
                [
                    "severity": "warning",
                    "code": "mainnet_broadcast",
                    "title": "Ethereum Mainnet broadcast",
                    "detail": "Transaction moves real funds on Ethereum Mainnet after Touch ID verification.",
                ],
            ],
            "binding": [
                "chainId": 1,
                "txSigningHashHex": "0x" + String(repeating: "ab", count: 32),
                "txFieldsDigestHex": digestHex,
                "localClearSigningDigestHex": "0x" + String(repeating: "cd", count: 32),
                "humanIntent": [
                    "actionSummary": "Approve Unlimited USDC for 0x1111...2a65",
                    "chainId": 1,
                    "recipientDisplay": "bartholomew.fitzgerald.northwind-industries-holdings.eth",
                    "assetSymbol": "USDC",
                    "amountDecimal": "Unlimited",
                    "maxNetworkFeeWei": "7770000000000000",
                    "protocolProfileId": "erc20-erc7730-v1",
                ],
                "requiresExplicitRiskAck": true,
            ],
            "simulation": [
                "status": "ok",
                "routedViaTor": true,
                "recipientIsContract": true,
                "ensResolvedAddress": "0x111111125421ca6dc452d289314280a0f8842a65",
                "outflowSummary": "0 ETH direct outflow; grants unlimited USDC allowance",
            ],
            "requiresExplicitRiskAck": true,
        ]
        guard let data = try? JSONSerialization.data(withJSONObject: payload),
              let preview = try? JSONDecoder().decode(ClearSignPreviewResponse.self, from: data)
        else {
            return nil
        }
        return (tx, preview)
    }
}
#endif
